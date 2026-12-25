//! Pure local-only per-project recurring schedules, guardrails, and sleep-checkpoint data.
//!
//! No filesystem, process, or Hub imports: all persistence, IOKit power hooks, and thread
//! execution live in `crate::hub::schedule` and `crate::hub::power`.

use crate::clock::{clock_12h, from_local, local_hour, local_parts, year_month_key};
use serde::{Deserialize, Serialize};

/// Default per-run spend ceiling in USD (`$1.50`).
pub const DEFAULT_PER_RUN_CAP_USD: f64 = 1.50;
/// Default monthly per-project scheduled spend ceiling in USD (`$15.00`).
pub const DEFAULT_MONTHLY_CAP_USD: f64 = 15.00;
/// Default consecutive failure count before the circuit breaker auto-pauses a job.
pub const DEFAULT_MAX_FAILURES: u8 = 3;
/// Post-wake network recovery backoff before sending resume nudges on macOS (8 s).
pub const DEFAULT_WAKE_BACKOFF: std::time::Duration = std::time::Duration::from_secs(8);
/// Maximum digest entries retained per project for Coordinator's "While you were away" summary.
pub const MAX_DIGEST_ENTRIES: usize = 20;

const DAYS_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// Human-readable recurring cadence presets (no raw 5-field cron syntax in v1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SchedulePreset {
    Hourly { minute: u8 },
    EveryHours { hours: u8 },
    Daily { hour: u8, minute: u8 },
    Weekdays { hour: u8, minute: u8 },
    /// `weekday`: 0 = Sun, 1 = Mon, ..., 6 = Sat.
    Weekly { weekday: u8, hour: u8, minute: u8 },
}

impl Default for SchedulePreset {
    fn default() -> Self {
        Self::Daily { hour: 2, minute: 0 }
    }
}

impl SchedulePreset {
    /// Curated human-readable presets offered in Overview › Scheduled.
    pub fn catalog() -> Vec<(&'static str, SchedulePreset)> {
        vec![
            ("Nightly at 2:00 AM", Self::Daily { hour: 2, minute: 0 }),
            ("Daily at 9:00 AM", Self::Daily { hour: 9, minute: 0 }),
            ("Weekdays at 9:00 AM", Self::Weekdays { hour: 9, minute: 0 }),
            ("Weekly Mon 8:00 AM", Self::Weekly { weekday: 1, hour: 8, minute: 0 }),
            ("Every 4 hours", Self::EveryHours { hours: 4 }),
            ("Every hour", Self::Hourly { minute: 0 }),
        ]
    }

    pub fn label(&self) -> String {
        match *self {
            Self::Hourly { minute } => {
                if minute == 0 {
                    "Every hour".to_owned()
                } else {
                    format!("Hourly at :{:02}", minute.min(59))
                }
            }
            Self::EveryHours { hours } => {
                let h = hours.clamp(1, 24);
                if h == 1 { "Every hour".to_owned() } else { format!("Every {h} hours") }
            }
            Self::Daily { hour, minute } => {
                let t = clock_12h(i32::from(hour.min(23)), i32::from(minute.min(59)));
                if hour == 2 && minute == 0 { format!("Nightly at {t}") } else { format!("Daily at {t}") }
            }
            Self::Weekdays { hour, minute } => {
                format!("Weekdays at {}", clock_12h(i32::from(hour.min(23)), i32::from(minute.min(59))))
            }
            Self::Weekly { weekday, hour, minute } => {
                let day = DAYS_SHORT[(weekday as usize) % 7];
                format!("Weekly {day} {}", clock_12h(i32::from(hour.min(23)), i32::from(minute.min(59))))
            }
        }
    }

    /// Next fire timestamp strictly after `after_unix` in local calendar time.
    pub fn next_fire_after(&self, after_unix: i64) -> i64 {
        let p = local_parts(after_unix);
        match *self {
            Self::Hourly { minute } => {
                let m = i32::from(minute.min(59));
                let cand = from_local(p.year, i32::from(p.month), i32::from(p.day), i32::from(p.hour), m, 0);
                if cand > after_unix { cand } else { from_local(p.year, i32::from(p.month), i32::from(p.day), i32::from(p.hour) + 1, m, 0) }
            }
            Self::EveryHours { hours } => {
                let step = i64::from(hours.clamp(1, 24)) * 3600;
                let base = from_local(p.year, i32::from(p.month), i32::from(p.day), 0, 0, 0);
                let elapsed = (after_unix - base).max(0);
                let next_k = (elapsed / step) + 1;
                base + next_k * step
            }
            Self::Daily { hour, minute } => {
                let (h, m) = (i32::from(hour.min(23)), i32::from(minute.min(59)));
                let cand = from_local(p.year, i32::from(p.month), i32::from(p.day), h, m, 0);
                if cand > after_unix { cand } else { from_local(p.year, i32::from(p.month), i32::from(p.day) + 1, h, m, 0) }
            }
            Self::Weekdays { hour, minute } => {
                let (h, m) = (i32::from(hour.min(23)), i32::from(minute.min(59)));
                for offset in 0..=7 {
                    let cand = from_local(p.year, i32::from(p.month), i32::from(p.day) + offset, h, m, 0);
                    let wd = local_parts(cand).wday;
                    if cand > after_unix && (1..=5).contains(&wd) {
                        return cand;
                    }
                }
                after_unix + 86_400
            }
            Self::Weekly { weekday, hour, minute } => {
                let target = weekday % 7;
                let (h, m) = (i32::from(hour.min(23)), i32::from(minute.min(59)));
                for offset in 0..=8 {
                    let cand = from_local(p.year, i32::from(p.month), i32::from(p.day) + offset, h, m, 0);
                    if cand > after_unix && local_parts(cand).wday == target {
                        return cand;
                    }
                }
                after_unix + 7 * 86_400
            }
        }
    }

    /// Count how many triggers fell in `[due_at, now]` and return `(missed_count, next_future_fire)`.
    pub fn missed_fires_since(&self, due_at: i64, now: i64) -> (u32, i64) {
        if due_at > now {
            return (0, due_at);
        }
        let mut count = 0u32;
        let mut cur = due_at;
        while cur <= now && count < 1_000 {
            count += 1;
            let next = self.next_fire_after(cur);
            if next <= cur {
                break;
            }
            cur = next;
        }
        let next_future = if cur > now { cur } else { self.next_fire_after(now) };
        (count, next_future)
    }
}

/// Execution workspace default for a scheduled job.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleScope {
    /// Read-only research thread (`repo: None`, never edits repositories).
    #[default]
    Research,
    /// Isolated git worktree branch (never auto-merges).
    Worktree {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
    },
}

impl ScheduleScope {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Research => "Research",
            Self::Worktree { .. } => "Worktree PR",
        }
    }
}

/// What happens when one or more scheduled triggers were missed while the Mac slept or Loom was closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatchUpPolicy {
    /// Coalesce N missed triggers into at most 1 catch-up run on wake/launch.
    #[default]
    Coalesce,
    /// Skip missed triggers and wait for the next future fire.
    SkipMissed,
}

/// Quiet notification hours: jobs still execute locally and log to Coordinator's digest, while OS
/// alerts are suppressed during the quiet window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuietHours {
    Off,
    Window { start_hour: u8, end_hour: u8 },
    AlwaysQuiet,
}

impl Default for QuietHours {
    fn default() -> Self {
        Self::Window { start_hour: 22, end_hour: 8 }
    }
}

impl QuietHours {
    pub fn is_quiet(&self, hour: u8) -> bool {
        let h = hour % 24;
        match *self {
            Self::Off => false,
            Self::AlwaysQuiet => true,
            Self::Window { start_hour, end_hour } => {
                let s = start_hour % 24;
                let e = end_hour % 24;
                if s == e {
                    false
                } else if s < e {
                    h >= s && h < e
                } else {
                    h >= s || h < e
                }
            }
        }
    }

    pub fn is_quiet_at(&self, unix: i64) -> bool {
        self.is_quiet(local_hour(unix))
    }

    pub fn label(&self) -> String {
        match *self {
            Self::Off => "Off".to_owned(),
            Self::AlwaysQuiet => "Always quiet".to_owned(),
            Self::Window { start_hour, end_hour } => {
                let fmt = |h: u8| {
                    let h = i32::from(h % 24);
                    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
                    format!("{h12} {}", if h < 12 { "AM" } else { "PM" })
                };
                format!("{} – {}", fmt(start_hour), fmt(end_hour))
            }
        }
    }
}

/// Per-project safety caps and quiet-hours policy enforced before and during every scheduled run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleGuardrails {
    pub per_run_cap_usd: f64,
    pub monthly_cap_usd: f64,
    pub max_consecutive_failures: u8,
    pub quiet_hours: QuietHours,
}

impl Default for ScheduleGuardrails {
    fn default() -> Self {
        Self {
            per_run_cap_usd: DEFAULT_PER_RUN_CAP_USD,
            monthly_cap_usd: DEFAULT_MONTHLY_CAP_USD,
            max_consecutive_failures: DEFAULT_MAX_FAILURES,
            quiet_hours: QuietHours::default(),
        }
    }
}

impl ScheduleGuardrails {
    pub fn clamped(&self) -> Self {
        let run = if self.per_run_cap_usd.is_finite() { self.per_run_cap_usd.clamp(0.10, 100.0) } else { DEFAULT_PER_RUN_CAP_USD };
        let mo = if self.monthly_cap_usd.is_finite() { self.monthly_cap_usd.clamp(0.50, 1000.0) } else { DEFAULT_MONTHLY_CAP_USD };
        Self {
            per_run_cap_usd: (run * 100.0).round() / 100.0,
            monthly_cap_usd: (mo * 100.0).round() / 100.0,
            max_consecutive_failures: self.max_consecutive_failures.clamp(1, 10),
            quiet_hours: self.quiet_hours.clone(),
        }
    }
}

/// Why a scheduled job is paused.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SchedulePauseReason {
    User,
    FailureBreaker { failures: u8, last_error: String },
    MonthlyBudget { spent_usd: f64, cap_usd: f64 },
    RunBudget { spent_usd: f64, cap_usd: f64 },
}

impl SchedulePauseReason {
    pub fn needs_attention(&self) -> bool {
        !matches!(self, Self::User)
    }

    pub fn summary(&self) -> String {
        match self {
            Self::User => "Paused by user".to_owned(),
            Self::FailureBreaker { failures, .. } => format!("Auto-paused after {failures} consecutive failures"),
            Self::MonthlyBudget { spent_usd, cap_usd } => format!("Paused: monthly cap reached (${spent_usd:.2} / ${cap_usd:.2})"),
            Self::RunBudget { spent_usd, cap_usd } => format!("Paused: run cap reached (${spent_usd:.2} / ${cap_usd:.2})"),
        }
    }
}

/// Result of a job's most recent completed or parked run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleOutcome {
    Clean { summary: String, spend_usd: f64, at: i64, thread_id: Option<String> },
    Finding { summary: String, spend_usd: f64, at: i64, thread_id: Option<String> },
    BudgetParked { spent_usd: f64, cap_usd: f64, at: i64, thread_id: Option<String> },
    Failed { error: String, spend_usd: f64, at: i64, thread_id: Option<String> },
}

impl ScheduleOutcome {
    pub fn is_clean(&self) -> bool {
        matches!(self, Self::Clean { .. })
    }

    pub fn short_line(&self) -> String {
        match self {
            Self::Clean { spend_usd, at, .. } => format!("Clean · {} · ${spend_usd:.2}", crate::clock::format_clock(*at)),
            Self::Finding { spend_usd, at, .. } => format!("Finding · {} · ${spend_usd:.2}", crate::clock::format_clock(*at)),
            Self::BudgetParked { spent_usd, cap_usd, .. } => format!("Parked at run cap (${spent_usd:.2}/${cap_usd:.2})"),
            Self::Failed { error, .. } => format!("Failed: {}", crate::model::clip(error, 56)),
        }
    }
}

/// One recurring scheduled job belonging to a project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduledJob {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub preset: SchedulePreset,
    pub scope: ScheduleScope,
    pub catch_up: CatchUpPolicy,
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_reason: Option<SchedulePauseReason>,
    pub consecutive_failures: u8,
    pub next_run_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<ScheduleOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tid: Option<String>,
    #[serde(default)]
    pub pending_manual: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_due_at: Option<i64>,
}

impl Default for ScheduledJob {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            prompt: String::new(),
            preset: SchedulePreset::default(),
            scope: ScheduleScope::Research,
            catch_up: CatchUpPolicy::Coalesce,
            paused: false,
            pause_reason: None,
            consecutive_failures: 0,
            next_run_at: 0,
            last_run_at: None,
            last_outcome: None,
            active_tid: None,
            pending_manual: false,
            queued_due_at: None,
        }
    }
}

/// Input payload for creating or updating a scheduled job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledJobDraft {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub preset: SchedulePreset,
    #[serde(default)]
    pub scope: ScheduleScope,
    #[serde(default)]
    pub catch_up: CatchUpPolicy,
}

/// Severity/bucket for a digest entry shown in Coordinator's "While you were away" summary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleDigestKind {
    Clean,
    Finding,
    Breaker,
    Budget,
}

/// One scheduled run line recorded for Coordinator's quiet "While you were away" digest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScheduleDigestEntry {
    pub job_id: String,
    pub job_name: String,
    pub kind: ScheduleDigestKind,
    pub summary: String,
    pub spend_usd: f64,
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
}

/// Persisted per-project schedules state (`projects/<slug>/schedules.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectSchedules {
    pub guardrails: ScheduleGuardrails,
    pub jobs: Vec<ScheduledJob>,
    pub month_key: String,
    pub month_spend_usd: f64,
    pub digest: Vec<ScheduleDigestEntry>,
}

impl ProjectSchedules {
    /// Roll over the monthly spend ledger when the local calendar month changes, unpausing jobs
    /// that were paused solely by `MonthlyBudget`.
    pub fn roll_month_if_needed(&mut self, now: i64) -> bool {
        let key = year_month_key(now);
        if self.month_key == key {
            return false;
        }
        self.month_key = key;
        self.month_spend_usd = 0.0;
        for job in &mut self.jobs {
            if matches!(job.pause_reason, Some(SchedulePauseReason::MonthlyBudget { .. })) {
                job.paused = false;
                job.pause_reason = None;
                if job.next_run_at <= now {
                    job.next_run_at = job.preset.next_fire_after(now);
                }
            }
        }
        true
    }

    /// Record spend from `usage::cost_delta` and return `true` if the monthly cap is now reached.
    pub fn record_spend(&mut self, delta_usd: f64, now: i64) -> bool {
        self.roll_month_if_needed(now);
        if delta_usd.is_finite() && delta_usd > 0.0 {
            self.month_spend_usd += delta_usd;
        }
        self.month_spend_usd + 1e-9 >= self.guardrails.monthly_cap_usd
    }

    /// Pause all active jobs with `MonthlyBudget` once the monthly ceiling is reached.
    pub fn enforce_monthly_cap(&mut self) -> usize {
        let cap = self.guardrails.monthly_cap_usd;
        if self.month_spend_usd + 1e-9 < cap {
            return 0;
        }
        let mut paused = 0;
        for job in &mut self.jobs {
            if !job.paused {
                job.paused = true;
                job.pause_reason = Some(SchedulePauseReason::MonthlyBudget { spent_usd: self.month_spend_usd, cap_usd: cap });
                job.queued_due_at = None;
                paused += 1;
            }
        }
        paused
    }

    /// Coalesce missed fires on macOS wake (or app launch) into at most 1 catch-up trigger per job.
    /// Returns the number of jobs that received a coalesced catch-up trigger.
    pub fn apply_wake(&mut self, now: i64) -> usize {
        self.roll_month_if_needed(now);
        let mut coalesced = 0usize;
        for job in &mut self.jobs {
            if job.paused || job.next_run_at <= 0 || job.next_run_at > now {
                continue;
            }
            let (missed, next_future) = job.preset.missed_fires_since(job.next_run_at, now);
            job.next_run_at = next_future;
            if missed == 0 || job.active_tid.is_some() {
                continue;
            }
            if job.catch_up == CatchUpPolicy::Coalesce && job.queued_due_at.is_none() {
                job.queued_due_at = Some(now);
                coalesced += 1;
            }
        }
        coalesced
    }

    /// Advance any due non-paused job's schedule into `queued_due_at` (coalescing multiple missed
    /// fires if the app paused or jumped forward). Returns whether any job changed.
    pub fn collect_due(&mut self, now: i64) -> bool {
        self.roll_month_if_needed(now);
        let mut changed = false;
        for job in &mut self.jobs {
            if job.paused || job.next_run_at <= 0 || job.next_run_at > now {
                continue;
            }
            let (missed, next_future) = job.preset.missed_fires_since(job.next_run_at, now);
            job.next_run_at = next_future;
            changed = true;
            if missed > 0 && job.active_tid.is_none() && (job.catch_up == CatchUpPolicy::Coalesce || missed == 1) && job.queued_due_at.is_none() {
                job.queued_due_at = Some(now);
            }
        }
        changed
    }

    /// Push a digest entry and keep the ring bounded.
    pub fn push_digest(&mut self, entry: ScheduleDigestEntry) {
        self.digest.push(entry);
        if self.digest.len() > MAX_DIGEST_ENTRIES {
            let drop = self.digest.len() - MAX_DIGEST_ENTRIES;
            self.digest.drain(..drop);
        }
    }

    /// Jobs that require human attention in the right rail (breaker or budget cap pause ONLY).
    pub fn attention_jobs(&self) -> Vec<&ScheduledJob> {
        self.jobs.iter().filter(|j| j.paused && j.pause_reason.as_ref().is_some_and(SchedulePauseReason::needs_attention)).collect()
    }
}

/// Operations grouped under `Command::Schedule { slug, op }`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ScheduleOp {
    Upsert(ScheduledJobDraft),
    Delete { job_id: String },
    SetPaused { job_id: String, paused: bool },
    RunNow { job_id: String },
    UpdateGuardrails(ScheduleGuardrails),
}

/// One live session gracefully interrupted before macOS sleep so it can resume via a single nudge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PausedSleepThread {
    pub slug: String,
    pub tid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    pub native_session_id: String,
    pub provider: String,
    pub progress_at_before_sleep: i64,
    pub turn_started_before_sleep: i64,
    /// Persisted before sending the resume nudge so duplicate wakes can never send >1 nudge.
    pub nudge_sent: bool,
}

/// Atomic sleep checkpoint written on `Command::SystemWillSleep` (`<LOOM_HOME>/run/sleep_checkpoint.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SleepCheckpoint {
    pub slept_at_unix: i64,
    pub paused_threads: Vec<PausedSleepThread>,
}

/// Single app-written nudge sent to a paused `pi` session after macOS wakes (never re-sends prompt).
pub const WAKE_RESUME_NUDGE: &str = "The Mac woke from sleep. Continue where you left off without redoing completed steps.";
/// Exact `ThreadState::Stopped { why }` marker proving a thread is still halted by macOS sleep.
pub const SLEEP_HALT_REASON: &str = "Paused for macOS sleep";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_compute_strictly_future_fires_and_coalesce_missed_triggers() {
        let base = from_local(2026, 12, 23, 1, 30, 0);
        let hourly = SchedulePreset::Hourly { minute: 0 };
        let first = hourly.next_fire_after(base);
        assert_eq!(first, from_local(2026, 12, 23, 2, 0, 0));

        // 8-hour sleep from 02:00 to 10:05 misses 9 hourly triggers -> coalesced to 1 catch-up.
        let wake = from_local(2026, 12, 23, 10, 5, 0);
        let (missed, next) = hourly.missed_fires_since(first, wake);
        assert_eq!(missed, 9);
        assert_eq!(next, from_local(2026, 12, 23, 11, 0, 0));

        let mut sched = ProjectSchedules::default();
        sched.jobs.push(ScheduledJob {
            id: "sched-1".into(),
            name: "Hourly check".into(),
            prompt: "check".into(),
            preset: hourly,
            next_run_at: first,
            ..ScheduledJob::default()
        });
        assert_eq!(sched.apply_wake(wake), 1);
        assert_eq!(sched.jobs[0].queued_due_at, Some(wake));
        assert_eq!(sched.jobs[0].next_run_at, from_local(2026, 12, 23, 11, 0, 0));
        // Duplicate wake at the same timestamp coalesces 0 additional triggers.
        assert_eq!(sched.apply_wake(wake), 0);
    }

    #[test]
    fn quiet_hours_handles_midnight_wrap_and_modes() {
        let def = QuietHours::default(); // 22..8
        assert!(def.is_quiet(22));
        assert!(def.is_quiet(2));
        assert!(def.is_quiet(7));
        assert!(!def.is_quiet(8));
        assert!(!def.is_quiet(14));
        assert!(!def.is_quiet(21));
        assert!(QuietHours::AlwaysQuiet.is_quiet(12));
        assert!(!QuietHours::Off.is_quiet(2));
    }

    #[test]
    fn monthly_budget_pauses_jobs_and_resets_next_month() {
        let dec = from_local(2026, 12, 23, 9, 0, 0);
        let jan = from_local(2027, 1, 1, 9, 0, 0);
        let mut sched = ProjectSchedules::default();
        sched.jobs.push(ScheduledJob {
            id: "sched-a".into(),
            name: "Nightly audit".into(),
            prompt: "audit".into(),
            next_run_at: dec + 3600,
            ..ScheduledJob::default()
        });
        assert!(!sched.record_spend(10.0, dec));
        assert!(sched.record_spend(5.0, dec));
        assert_eq!(sched.enforce_monthly_cap(), 1);
        assert!(sched.jobs[0].paused);
        assert_eq!(sched.attention_jobs().len(), 1);

        // Next month clears spend and unpauses MonthlyBudget-paused jobs.
        assert!(sched.roll_month_if_needed(jan));
        assert_eq!(sched.month_spend_usd, 0.0);
        assert!(!sched.jobs[0].paused);
        assert!(sched.jobs[0].pause_reason.is_none());
        assert_eq!(sched.attention_jobs().len(), 0);
    }
}
