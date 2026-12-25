//! The desktop-notification seam and the Settings "Send test notification" path.
//!
//! Everything that posts goes through a [`Poster`] held in `UiState`. The app uses [`System`]
//! (`rune_notify`); driven tests swap in a [`Recorder`] so the whole path up to the post is
//! exercised without posting for real. On macOS the first real post raises the system's
//! permission prompt, which only the person at the Mac may answer: nothing here asks for
//! permission any other way, and a headless run or a fixture scene never posts.

use crate::state::UiState;
use std::sync::Mutex;

/// One notification, as Loom builds it (the system's own type keeps its fields private).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub body: String,
    /// The project it is about (a click opens it), or "test".
    pub project: String,
}

impl Note {
    fn system(&self) -> rune_notify::Notification {
        rune_notify::Notification::new(self.id.clone(), self.title.clone()).body(self.body.clone()).info("project", self.project.clone())
    }
}

/// Where notifications go.
pub trait Poster: Send + Sync {
    /// Whether this process can post at all (macOS: it runs from the bundled `Loom.app`).
    fn available(&self) -> bool;
    /// Whether a Loom window is frontmost (real notifications are skipped then; the test is not).
    fn app_focused(&self) -> bool;
    /// Post now. False when the system would not take it.
    fn post(&self, n: &Note) -> bool;
    /// Read whether macOS lets Loom notify, without asking or posting. `done` may run on another
    /// thread, now or later.
    fn permission(&self, done: Box<dyn FnOnce(Permission) + Send>);
}

/// Whether macOS lets Loom send notifications, as Settings says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Allowed,
    /// Allowed, but delivered to Notification Center only, without banners or sound.
    Quiet,
    /// macOS has not asked yet: the first notification asks.
    NotAsked,
    Denied,
    /// This process cannot post (not the bundled app).
    Unavailable,
}

impl Permission {
    fn from_system(p: rune_notify::Permission) -> Permission {
        match p {
            rune_notify::Permission::Allowed => Permission::Allowed,
            rune_notify::Permission::Provisional => Permission::Quiet,
            rune_notify::Permission::NotDetermined => Permission::NotAsked,
            rune_notify::Permission::Denied => Permission::Denied,
            rune_notify::Permission::Unavailable | _ => Permission::Unavailable,
        }
    }

    pub fn sentence(self) -> &'static str {
        match self {
            Permission::Allowed => "macOS lets Loom send notifications.",
            Permission::Quiet => "macOS delivers Loom's notifications quietly: to Notification Center only, without banners or sound. To change this, open Notifications in System Settings.",
            Permission::NotAsked => "macOS has not asked yet. Send a test notification, then choose Allow.",
            Permission::Denied => "Notifications from Loom are off. Turn them on for Loom in System Settings.",
            Permission::Unavailable => "This build cannot send notifications. Only the bundled Loom.app can.",
        }
    }

    /// Whether Settings offers to open System Settings' Notifications pane.
    pub fn offers_system_settings(self) -> bool {
        matches!(self, Permission::Denied | Permission::Quiet)
    }
}

/// System Settings > Notifications.
pub const SYSTEM_SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.Notifications-Settings.extension";

/// Open System Settings > Notifications (off the UI thread), and say so. Tests and headless runs
/// say so and open nothing.
pub fn open_system_settings(s: &mut UiState) {
    s.toast("Opening Notifications in System Settings.");
    if !crate::prose::SYSTEM_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(|| {
        let _ = loom_engine::proc::output_locked(std::process::Command::new("/usr/bin/open").arg(SYSTEM_SETTINGS_URL));
    });
}

/// The real system notifications. Never posts from a headless capture.
pub struct System;

impl Poster for System {
    fn available(&self) -> bool {
        rune::tooling::headless_run().is_none() && rune_notify::available()
    }
    fn app_focused(&self) -> bool {
        rune_notify::app_focused()
    }
    fn post(&self, n: &Note) -> bool {
        self.available() && rune_notify::post(&n.system())
    }
    fn permission(&self, done: Box<dyn FnOnce(Permission) + Send>) {
        if self.available() {
            rune_notify::permission(move |p| done(Permission::from_system(p)));
        } else {
            done(Permission::Unavailable);
        }
    }
}

/// A test double: says it is (or is not) available, records every post, posts nothing.
pub struct Recorder {
    pub available: bool,
    pub focused: bool,
    /// What `permission` reports while available (Unavailable otherwise).
    pub permission: Permission,
    pub posted: Mutex<Vec<Note>>,
}

impl Recorder {
    pub fn new(available: bool) -> Recorder {
        Recorder { available, focused: true, permission: Permission::NotAsked, posted: Mutex::new(Vec::new()) }
    }
    pub fn posted(&self) -> Vec<Note> {
        self.posted.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Poster for Recorder {
    fn available(&self) -> bool {
        self.available
    }
    fn app_focused(&self) -> bool {
        self.focused
    }
    fn post(&self, n: &Note) -> bool {
        if self.available {
            self.posted.lock().unwrap_or_else(|e| e.into_inner()).push(n.clone());
        }
        self.available
    }
    fn permission(&self, done: Box<dyn FnOnce(Permission) + Send>) {
        done(if self.available { self.permission } else { Permission::Unavailable });
    }
}

/// How often Settings reads the permission again while it is on screen, so a change made in
/// System Settings shows without reopening Settings.
pub const PERMISSION_RECHECK: f64 = 5.0;

/// While Loom Settings > General is on screen, read the permission when it opens and every
/// [`PERMISSION_RECHECK`] seconds after; show what the system answered. True when what Settings
/// shows changed. A fixture scene sets `notify_permission` itself and never asks the system.
pub fn permission_tick(s: &mut UiState, clock: f64, tx: &mut rune::Tx) -> bool {
    let mut changed = false;
    let answered = s.permission_answer.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(p) = answered {
        changed = s.notify_permission != Some(p);
        s.notify_permission = Some(p);
    }
    let on_screen = s.screen == crate::state::Screen::LoomSettings && s.loom_tab == crate::state::LoomTab::General;
    if !on_screen || s.harness.fixture {
        s.permission_checked_at = None;
        return changed;
    }
    let due = s.permission_checked_at.map_or(clock, |at| at + PERMISSION_RECHECK);
    if clock >= due {
        s.permission_checked_at = Some(clock);
        let (slot, waker) = (s.permission_answer.clone(), s.waker.clone());
        s.poster.permission(Box::new(move |p| {
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
            let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(w) = w {
                w();
            }
        }));
        tx.wake_at(clock + PERMISSION_RECHECK);
        // An answer given at once (a build that cannot post) shows on this frame.
        if let Some(p) = s.permission_answer.lock().unwrap_or_else(|e| e.into_inner()).take() {
            changed |= s.notify_permission != Some(p);
            s.notify_permission = Some(p);
        }
    } else {
        tx.wake_at(due);
    }
    changed
}

/// The test notification: clearly labelled as a test, and says what real ones are for.
pub const TEST_ID: &str = "loom-test-notification";
pub const TEST_TITLE: &str = "Loom: test notification";
pub const TEST_BODY: &str = "This is only a test. Loom notifies you when the coordinator replies. It also notifies you when a thread needs input, fails, or hits a usage limit.";

/// What the last press of "Send test notification" did, said in place under the button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestResult {
    /// Handed to the system.
    Sent,
    /// This build cannot post (not the bundled app).
    Unavailable,
    /// The system would not take it.
    Refused,
}

impl TestResult {
    pub fn sentence(self) -> &'static str {
        match self {
            TestResult::Sent => "Sent. If macOS asks whether Loom may send notifications, choose Allow. If nothing appears, look for Loom under Notifications in System Settings.",
            TestResult::Unavailable => "Notifications are not available in this build. Only the bundled Loom.app can post them. Open Loom.app and press this again.",
            TestResult::Refused => "macOS did not take the notification. Look for Loom under Notifications in System Settings.",
        }
    }
}

/// Post the test notification now, whatever the window focus, and remember what happened.
pub fn send_test(s: &mut UiState) -> TestResult {
    let result = if s.harness.fixture {
        // A fixture scene has no system to talk to; it says so rather than doing nothing.
        TestResult::Unavailable
    } else if !s.poster.available() {
        TestResult::Unavailable
    } else if s.poster.post(&Note { id: TEST_ID.into(), title: TEST_TITLE.into(), body: TEST_BODY.into(), project: "test".into() }) {
        TestResult::Sent
    } else {
        TestResult::Refused
    };
    s.notify_test = Some(result);
    // The first post may raise the system's prompt: read the permission again soon.
    s.permission_checked_at = None;
    result
}
