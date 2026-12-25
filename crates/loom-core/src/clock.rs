//! Injectable wall and monotonic clock for deterministic Hub timer testing.
//!
//! Production runs use [`SystemClock`]. Unit, integration, and `tear-hub-host` MBT tests inject
//! [`ManualClock`] via [`crate::hub::HubOptions::clock`] so every Hub timer (stall watchdog,
//! stop grace, retry backoff, away catch-up, idle grace, owed-turn gap) advances deterministically
//! without wall-clock sleeps.

use std::ops::{Add, Sub};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Monotonic timestamp produced by a [`Clock`].
///
/// Stored on Hub timers instead of `std::time::Instant` so code cannot accidentally bypass the
/// injected [`Clock`] by calling `Instant::elapsed()`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MonoInstant(Duration);

impl MonoInstant {
    pub const ZERO: MonoInstant = MonoInstant(Duration::ZERO);

    pub const fn from_duration(d: Duration) -> MonoInstant {
        MonoInstant(d)
    }

    pub fn saturating_duration_since(self, earlier: MonoInstant) -> Duration {
        self.0.saturating_sub(earlier.0)
    }
}

impl Add<Duration> for MonoInstant {
    type Output = MonoInstant;

    fn add(self, rhs: Duration) -> MonoInstant {
        MonoInstant(self.0.saturating_add(rhs))
    }
}

impl Sub<Duration> for MonoInstant {
    type Output = MonoInstant;

    fn sub(self, rhs: Duration) -> MonoInstant {
        MonoInstant(self.0.saturating_sub(rhs))
    }
}

/// Minimal wall + monotonic time source for `Hub`.
pub trait Clock: Send + Sync {
    /// Current wall time in Unix seconds.
    fn now_unix(&self) -> i64;
    /// Current monotonic timestamp relative to this clock's epoch.
    fn monotonic(&self) -> MonoInstant;

    /// Monotonic duration elapsed since `earlier` (saturates at zero).
    fn elapsed(&self, earlier: MonoInstant) -> Duration {
        self.monotonic().saturating_duration_since(earlier)
    }
}

/// Real OS clock backed by `SystemTime::now()` and a fixed `Instant` epoch.
#[derive(Debug)]
pub struct SystemClock {
    epoch: Instant,
}

impl SystemClock {
    pub fn new() -> SystemClock {
        SystemClock { epoch: Instant::now() }
    }
}

impl Default for SystemClock {
    fn default() -> SystemClock {
        SystemClock::new()
    }
}

impl Clock for SystemClock {
    fn now_unix(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn monotonic(&self) -> MonoInstant {
        MonoInstant(self.epoch.elapsed())
    }
}

#[derive(Debug)]
struct ManualState {
    unix_secs: i64,
    subsec_nanos: u32,
    mono: Duration,
}

/// Fully deterministic manual clock for unit, integration, and `tear-hub-host` MBT tests.
///
/// [`ManualClock::advance`] moves both monotonic time and Unix wall time atomically, accumulating
/// sub-second remainders into Unix seconds. Wall time can also be set directly (`set_unix`), and
/// monotonic time can be nudged without moving wall time (`advance_mono`).
#[derive(Debug)]
pub struct ManualClock {
    state: Mutex<ManualState>,
}

impl ManualClock {
    pub fn new(unix_secs: i64) -> ManualClock {
        ManualClock {
            state: Mutex::new(ManualState { unix_secs, subsec_nanos: 0, mono: Duration::ZERO }),
        }
    }

    /// Advance both monotonic time and Unix wall time by `delta`.
    pub fn advance(&self, delta: Duration) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.mono = s.mono.saturating_add(delta);
        let total_nanos = u64::from(s.subsec_nanos) + u64::from(delta.subsec_nanos());
        let carry_secs = (total_nanos / 1_000_000_000) as i64;
        s.subsec_nanos = (total_nanos % 1_000_000_000) as u32;
        let delta_secs = i64::try_from(delta.as_secs()).unwrap_or(i64::MAX);
        s.unix_secs = s.unix_secs.saturating_add(delta_secs).saturating_add(carry_secs);
    }

    /// Advance both monotonic time and Unix wall time by `secs` seconds.
    pub fn advance_secs(&self, secs: u64) {
        self.advance(Duration::from_secs(secs));
    }

    /// Advance only monotonic time (useful for sub-second debounces or testing wall-clock skew).
    pub fn advance_mono(&self, delta: Duration) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.mono = s.mono.saturating_add(delta);
    }

    /// Set the Unix wall time without changing monotonic time.
    pub fn set_unix(&self, unix_secs: i64) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.unix_secs = unix_secs;
        s.subsec_nanos = 0;
    }
}

impl Clock for ManualClock {
    fn now_unix(&self) -> i64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).unix_secs
    }

    fn monotonic(&self) -> MonoInstant {
        MonoInstant(self.state.lock().unwrap_or_else(|e| e.into_inner()).mono)
    }
}

fn local(t: i64) -> libc::tm {
    // SAFETY: `localtime_r` writes into the zeroed `tm` we own; `t` is a valid time_t.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let tt = t as libc::time_t;
        libc::localtime_r(&tt, &mut tm);
        tm
    }
}

/// Broken-down local calendar date and time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalParts {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    /// Day of week: 0 = Sun, 1 = Mon, ..., 6 = Sat.
    pub wday: u8,
    pub hour: u8,
    pub min: u8,
    pub sec: u8,
}

/// Local calendar date/time parts for a Unix timestamp.
pub fn local_parts(t: i64) -> LocalParts {
    let tm = local(t);
    LocalParts {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1).clamp(1, 12) as u8,
        day: tm.tm_mday.clamp(1, 31) as u8,
        wday: (tm.tm_wday.rem_euclid(7)) as u8,
        hour: tm.tm_hour.clamp(0, 23) as u8,
        min: tm.tm_min.clamp(0, 59) as u8,
        sec: tm.tm_sec.clamp(0, 59) as u8,
    }
}

/// Convert a local calendar date/time (year, 1-based month, day, hour, min, sec) to Unix seconds.
/// Normalizes out-of-range days/months via `libc::mktime` (`tm_isdst = -1`).
pub fn from_local(year: i32, month: i32, day: i32, hour: i32, min: i32, sec: i32) -> i64 {
    // SAFETY: `mktime` mutates only the zeroed local `tm` struct we own.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        tm.tm_year = year - 1900;
        tm.tm_mon = month - 1;
        tm.tm_mday = day;
        tm.tm_hour = hour;
        tm.tm_min = min;
        tm.tm_sec = sec;
        tm.tm_isdst = -1;
        libc::mktime(&mut tm) as i64
    }
}

/// Calendar month key in local time, e.g. `"2026-12"`.
pub fn year_month_key(t: i64) -> String {
    let p = local_parts(t);
    format!("{:04}-{:02}", p.year, p.month)
}

/// Local 24-hour clock hour (`0..=23`) for `t`.
pub fn local_hour(t: i64) -> u8 {
    local_parts(t).hour
}

/// Human-readable local date and time, e.g. `Mon 14 Dec 4:58 PM`.
pub fn format_local(t: i64) -> String {
    let tm = local(t);
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {} {} {}", DAYS[tm.tm_wday as usize % 7], tm.tm_mday, MONTHS[tm.tm_mon as usize % 12], clock_12h(tm.tm_hour, tm.tm_min))
}

/// The local time of day, `4:58 PM`: the conversation's report headers and retry notices.
pub fn format_clock(t: i64) -> String {
    let tm = local(t);
    clock_12h(tm.tm_hour, tm.tm_min)
}

/// A 24-hour `hour` (0..=23) and `min` as 12-hour time: `0, 5` is `12:05 AM`, `13, 50` is `1:50 PM`.
pub fn clock_12h(hour: i32, min: i32) -> String {
    let h = hour.rem_euclid(24);
    let h12 = match h % 12 {
        0 => 12,
        n => n,
    };
    format!("{h12}:{min:02} {}", if h < 12 { "AM" } else { "PM" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_is_twelve_hour() {
        assert_eq!(clock_12h(0, 0), "12:00 AM");
        assert_eq!(clock_12h(0, 5), "12:05 AM");
        assert_eq!(clock_12h(9, 7), "9:07 AM");
        assert_eq!(clock_12h(11, 59), "11:59 AM");
        assert_eq!(clock_12h(12, 0), "12:00 PM");
        assert_eq!(clock_12h(15, 50), "3:50 PM");
        assert_eq!(clock_12h(23, 59), "11:59 PM");
    }

    #[test]
    fn local_formats_use_twelve_hour_time() {
        let t = 1_800_000_000;
        let tm = local(t);
        let want = clock_12h(tm.tm_hour, tm.tm_min);
        assert_eq!(format_clock(t), want);
        assert!(format_local(t).ends_with(&format!(" {want}")), "{}", format_local(t));
        assert!(want.ends_with(" AM") || want.ends_with(" PM"));
    }

    #[test]
    fn manual_clock_advances_wall_and_monotonic_atomically() {
        let c = ManualClock::new(1_800_000_000);
        let t0 = c.monotonic();
        assert_eq!(c.now_unix(), 1_800_000_000);
        assert_eq!(t0, MonoInstant::ZERO);

        c.advance(Duration::from_millis(600));
        assert_eq!(c.now_unix(), 1_800_000_000);
        assert_eq!(c.elapsed(t0), Duration::from_millis(600));

        // Second sub-second step carries cleanly into Unix seconds.
        c.advance(Duration::from_millis(600));
        assert_eq!(c.now_unix(), 1_800_000_001);
        assert_eq!(c.elapsed(t0), Duration::from_millis(1200));

        // Independent wall-clock set leaves monotonic intact.
        c.set_unix(1_900_000_000);
        assert_eq!(c.now_unix(), 1_900_000_000);
        assert_eq!(c.elapsed(t0), Duration::from_millis(1200));

        // Independent monotonic advance leaves wall time intact.
        c.advance_mono(Duration::from_secs(5));
        assert_eq!(c.now_unix(), 1_900_000_000);
        assert_eq!(c.elapsed(t0), Duration::from_millis(6200));
    }

    #[test]
    fn system_clock_is_monotonic_and_positive() {
        let c = SystemClock::new();
        let m1 = c.monotonic();
        let m2 = c.monotonic();
        assert!(m2 >= m1);
        assert!(c.now_unix() > 1_700_000_000);
    }
}
