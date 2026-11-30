//! The desktop-notification seam and the Settings "Send test notification" path.
//!
//! Everything that posts goes through a [`Poster`] held in `UiState`. The app uses [`System`]
//! (`rune_notify`); driven tests swap in a [`Recorder`] so the whole path up to the post is
//! exercised without posting for real. On macOS the first real post raises the system's
//! permission prompt, which only the person at the Mac may answer: nothing here asks for
//! permission any other way, and a headless run or a fixture scene never posts.

use crate::state::UiState;
use rune_notify::Notification;
use std::sync::Mutex;

/// Where notifications go.
pub trait Poster: Send + Sync {
    /// Whether this process can post at all (macOS: it runs from the bundled `Loom.app`).
    fn available(&self) -> bool;
    /// Whether a Loom window is frontmost (real notifications are skipped then; the test is not).
    fn app_focused(&self) -> bool;
    /// Post now. False when the system would not take it.
    fn post(&self, n: &Notification) -> bool;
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
    fn post(&self, n: &Notification) -> bool {
        self.available() && rune_notify::post(n)
    }
}

/// A test double: says it is (or is not) available, records every post, posts nothing.
pub struct Recorder {
    pub available: bool,
    pub focused: bool,
    pub posted: Mutex<Vec<Notification>>,
}

impl Recorder {
    pub fn new(available: bool) -> Recorder {
        Recorder { available, focused: true, posted: Mutex::new(Vec::new()) }
    }
    pub fn posted(&self) -> Vec<Notification> {
        self.posted.lock().unwrap().clone()
    }
}

impl Poster for Recorder {
    fn available(&self) -> bool {
        self.available
    }
    fn app_focused(&self) -> bool {
        self.focused
    }
    fn post(&self, n: &Notification) -> bool {
        if self.available {
            self.posted.lock().unwrap().push(n.clone());
        }
        self.available
    }
}

/// The test notification: clearly labelled as a test, and says what real ones are for.
pub const TEST_ID: &str = "loom-test-notification";
pub const TEST_TITLE: &str = "Loom: test notification";
pub const TEST_BODY: &str = "This is only a test. Loom notifies you like this when Claude replies, or when a thread needs your input, hits an error or is parked on a usage limit.";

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
            TestResult::Unavailable => "Notifications are not available in this build. Only the bundled Loom.app can post them; open Loom.app and press this again.",
            TestResult::Refused => "macOS did not take the notification. Look for Loom under Notifications in System Settings.",
        }
    }
}

/// Post the test notification now, whatever the window focus, and remember what happened.
pub fn send_test(s: &mut UiState) -> TestResult {
    let result = if s.fixture {
        // A fixture scene has no system to talk to; it says so rather than doing nothing.
        TestResult::Unavailable
    } else if !s.poster.available() {
        TestResult::Unavailable
    } else if s.poster.post(&Notification::new(TEST_ID, TEST_TITLE).body(TEST_BODY).info("kind", "test")) {
        TestResult::Sent
    } else {
        TestResult::Refused
    };
    s.notify_test = Some(result);
    result
}
