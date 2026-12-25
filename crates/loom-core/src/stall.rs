//! Pure stall detection, planned-wait parsing, and wait-command heuristics (ported from
//! `ProgramStall`, `MissionPlannedWait`, `MissionRunningCall`, and `MissionWaitCommand`).
//!
//! A stall is the absence of forward progress (not the absence of raw wire events, since API
//! retries keep emitting events while making zero progress). Deliberate long waits — either
//! announced via a ```` ```loom-wait ```` fence or inferred from a running shell command like
//! `sleep 3600`, `for i in $(seq 1 200); do sleep 30; done`, `gh run watch`, or `tail -f` —
//! suppress stall alarms until the wait window plus [`WAIT_GRACE_SECS`] expires.

use loom_engine::AgentEvent;
use serde::{Deserialize, Serialize};

/// Default silence before a working thread counts as stalled (20 minutes).
pub const DEFAULT_STALL_AFTER_SECS: i64 = 20 * 60;
/// Silence from the model, with no tool running, before Loom offers a retry (2 minutes). Thinking
/// output counts as sound, so a long think that streams does not trip it.
pub const MODEL_SILENT_SECS: i64 = 2 * 60;
/// Grace past a planned wait or running command's expected end before flagging overdue (5 min).
pub const WAIT_GRACE_SECS: i64 = 5 * 60;
/// Shortest and longest planned waits accepted (1 min .. 24 h).
pub const MIN_PLANNED_WAIT_SECS: i64 = 60;
pub const MAX_PLANNED_WAIT_SECS: i64 = 24 * 3600;
/// Open-ended wait ceiling (`while ... sleep`, `gh run watch`, `tail -f`, `wait`: 6 h).
pub const OPEN_WAIT_SECS: i64 = 6 * 3600;
/// Default foreground shell command expectation when no timeout or sleep is parsed (2 min).
pub const DEFAULT_FG_TIMEOUT_SECS: i64 = 120;

/// Why a thread is stalled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StallKind {
    NoProgress,
    RetryingApi {
        status: Option<u16>,
        #[serde(default)]
        provider: String,
    },
    AgentNotRunning,
    /// The turn is open, no tool runs, and the model has sent nothing for [`MODEL_SILENT_SECS`].
    ModelSilent,
    PlannedWaitOverran { job: String, until: i64 },
}

/// The one-click recovery action for a stall (or `None` when the user should open the thread).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Nudge {
    StopTurn,
    RestartAgent,
    /// Restart the agent and continue the turn: the model stopped answering.
    RetryTurn,
}

/// One detected stall on a thread, sent to the UI via `UiEvent::Stalls`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stall {
    pub tid: String,
    pub kind: StallKind,
    /// Unix seconds when progress stopped (or when a planned wait expired).
    pub since: i64,
}

impl Stall {
    /// Whether this puts the thread in Needs you. A short silence only offers a retry.
    pub fn needs_you(&self) -> bool {
        !matches!(self.kind, StallKind::ModelSilent)
    }

    pub fn nudge(&self) -> Option<Nudge> {
        match self.kind {
            StallKind::NoProgress | StallKind::RetryingApi { .. } => Some(Nudge::StopTurn),
            StallKind::AgentNotRunning => Some(Nudge::RestartAgent),
            StallKind::ModelSilent => Some(Nudge::RetryTurn),
            StallKind::PlannedWaitOverran { .. } => None,
        }
    }

    /// `"25m"`, `"2h 5m"`, `"3h"`.
    pub fn age_text(&self, now: i64) -> String {
        format_duration((now - self.since).max(0))
    }

    /// Short cause heading beside the age on the card: `"No progress"` or `"Wait ran over"`.
    pub fn label(&self) -> &'static str {
        match self.kind {
            StallKind::PlannedWaitOverran { .. } => "Wait ran over",
            StallKind::ModelSilent => "Model silent",
            StallKind::NoProgress | StallKind::RetryingApi { .. } | StallKind::AgentNotRunning => "No progress",
        }
    }

    /// `"No progress for 25m"` or `"Wait ran over by 8m"`.
    pub fn headline(&self, now: i64) -> String {
        match self.kind {
            StallKind::PlannedWaitOverran { .. } => format!("Wait ran over by {}", self.age_text(now)),
            StallKind::ModelSilent => format!("The model has sent nothing for {}", self.age_text(now)),
            StallKind::NoProgress | StallKind::RetryingApi { .. } | StallKind::AgentNotRunning => format!("No progress for {}", self.age_text(now)),
        }
    }

    /// Plain-language sentence explaining the stall (no redundant repetition of age).
    pub fn sentence(&self) -> String {
        match &self.kind {
            StallKind::NoProgress => "Stop turn ends the turn so the thread can take a message.".into(),
            StallKind::RetryingApi { status: Some(code), .. } => format!("pi cannot reach the API (error {code}) and tries again."),
            StallKind::RetryingApi { status: None, .. } => "pi cannot reach the API and tries again.".into(),
            StallKind::AgentNotRunning => "Its agent is not running. Restart agent starts it again on the same session.".into(),
            StallKind::ModelSilent => "Retry the turn, or switch the model first.".into(),
            StallKind::PlannedWaitOverran { job, until } => format!(
                "It planned to wait for {} until {}.",
                crate::model::clip(job, 60),
                crate::clock::format_clock(*until)
            ),
        }
    }

    /// Single-line summary for Coordinator reports.
    pub fn detail(&self, now: i64) -> String {
        match &self.kind {
            StallKind::NoProgress => self.headline(now),
            StallKind::RetryingApi { .. } | StallKind::AgentNotRunning | StallKind::ModelSilent | StallKind::PlannedWaitOverran { .. } => {
                format!("{}: {}", self.headline(now), self.sentence())
            }
        }
    }
}

pub fn format_duration(secs: i64) -> String {
    let mins = (secs.max(0) / 60).max(1);
    let h = mins / 60;
    let m = mins % 60;
    match (h, m) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// An explicit deliberate wait announced by a thread (` ```loom-wait {"minutes":45,"job":"..."} ``` `).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedWait {
    pub until: i64,
    pub job: String,
}

impl PlannedWait {
    pub fn new(now: i64, minutes: i64, job: &str) -> Self {
        let secs = (minutes.saturating_mul(60)).clamp(MIN_PLANNED_WAIT_SECS, MAX_PLANNED_WAIT_SECS);
        let job = job.trim();
        Self {
            until: now + secs,
            job: if job.is_empty() { "a long job".to_owned() } else { crate::model::clip(job, 120) },
        }
    }
}

/// One in-flight long-running tool call (a foreground shell call or a subagent `Task`/`Agent`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningCall {
    pub id: String,
    pub started_at: i64,
    pub command: String,
    pub timeout_secs: Option<i64>,
    /// True for subagent calls (`Task`/`Agent`) and untimed foreground pi `bash` calls.
    pub open: bool,
}

impl RunningCall {
    /// Earliest unix second at which this running call is expected to finish (before grace).
    pub fn waits_until(&self) -> Option<i64> {
        if self.open {
            return Some(self.started_at + OPEN_WAIT_SECS);
        }
        let heuristic = match wait_command_length(&self.command) {
            Some(WaitLength::Bounded(s)) => Some(s.min(MAX_PLANNED_WAIT_SECS)),
            Some(WaitLength::Open) => Some(OPEN_WAIT_SECS),
            None => None,
        };
        let fg = self.timeout_secs.unwrap_or(DEFAULT_FG_TIMEOUT_SECS).clamp(1, MAX_PLANNED_WAIT_SECS);
        let secs = heuristic.map_or(fg, |h| h.max(fg));
        Some(self.started_at + secs)
    }
}

/// The API is failing and the CLI is trying again. `status` is the HTTP status when the CLI named one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApiRetry {
    pub status: Option<u16>,
}

/// Mutually exclusive thread lifecycle view for stall detection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WatchState {
    #[default]
    Idle,
    WaitingOnUser,
    Failed,
    Running { alive: bool },
}

/// Inputs to [`detect`], sampled from a thread's `Live` + `ThreadMeta` on a watchdog tick.
#[derive(Clone, Debug, Default)]
pub struct StallFacts {
    pub provider: String,
    pub activity: WatchState,
    pub progress_at: i64,
    /// Unix seconds of the last event of any kind, thinking included (0 = unknown).
    pub heard_at: i64,
    /// A tool call is in flight, so silence is the tool's, not the model's.
    pub tool_in_flight: bool,
    pub api_retry: Option<ApiRetry>,
    pub running: Vec<RunningCall>,
    pub planned: Option<PlannedWait>,
}

/// True for events that prove forward progress on a turn (`Raw`, `ThinkingDelta`, `ApiRetry`,
/// and `Stderr` are explicitly NOT progress so API retry loops cannot mask stalls).
pub fn is_progress(ev: &AgentEvent) -> bool {
    matches!(
        ev,
        AgentEvent::TurnStarted
            | AgentEvent::TextDelta { .. }
            | AgentEvent::Message { .. }
            | AgentEvent::ToolStarted { .. }
            | AgentEvent::ToolOutput { .. }
            | AgentEvent::ToolFinished { .. }
    )
}

/// Judge whether `tid` is stalled at `now` given `threshold` seconds of silence.
pub fn detect(tid: &str, f: &StallFacts, now: i64, threshold: i64) -> Option<Stall> {
    if f.activity == WatchState::WaitingOnUser {
        return None;
    }
    // 1. Any running tool call whose expected wait window (+ grace) is still ahead suppresses stall.
    if f.running.iter().filter_map(RunningCall::waits_until).any(|until| now < until + WAIT_GRACE_SECS) {
        return None;
    }
    // 2. Planned wait: quiet until `until + grace`, then flagged as overdue if no progress after `until`.
    if let Some(p) = &f.planned {
        if now < p.until + WAIT_GRACE_SECS {
            return None;
        }
        if f.activity != WatchState::Failed && f.progress_at <= p.until {
            return Some(Stall {
                tid: tid.to_owned(),
                kind: StallKind::PlannedWaitOverran { job: p.job.clone(), until: p.until },
                since: p.until,
            });
        }
    }
    // 3. Plain silence check.
    let WatchState::Running { alive } = f.activity else {
        return None;
    };
    if f.progress_at <= 0 {
        return None;
    }
    if now - f.progress_at < threshold {
        let silent = alive && !f.tool_in_flight && f.running.is_empty() && f.planned.is_none() && f.api_retry.is_none()
            && f.heard_at > 0 && now - f.heard_at >= MODEL_SILENT_SECS;
        return silent.then(|| Stall { tid: tid.to_owned(), kind: StallKind::ModelSilent, since: f.heard_at });
    }
    let kind = if !alive {
        StallKind::AgentNotRunning
    } else if let Some(ApiRetry { status }) = f.api_retry {
        StallKind::RetryingApi { status, provider: f.provider.clone() }
    } else {
        StallKind::NoProgress
    };
    Some(Stall { tid: tid.to_owned(), kind, since: f.progress_at })
}

/// Parse and strip a ```` ```loom-wait {"minutes":45,"job":"..."} ```` fence from streamed or final text.
pub fn parse_wait(text: &str, now: i64) -> (Option<PlannedWait>, String) {
    let Some(start) = text.find("```loom-wait") else {
        return (None, text.to_owned());
    };
    let after_head = &text[start + "```loom-wait".len()..];
    let Some(nl) = after_head.find('\n') else {
        return (None, text[..start].trim_end().to_owned());
    };
    let body_start = start + "```loom-wait".len() + nl + 1;
    let rest = &text[body_start..];
    let Some(close_rel) = rest.find("```") else {
        // Half-streamed fence: hide it from live output until complete.
        return (None, text[..start].trim_end().to_owned());
    };
    let json_str = rest[..close_rel].trim();
    let after_close = &rest[close_rel + 3..];
    let wait = serde_json::from_str::<serde_json::Value>(json_str).ok().and_then(|v| {
        let mins = v.get("minutes").and_then(|m| m.as_i64().or_else(|| m.as_f64().map(|f| f.round() as i64)))?;
        let job = v.get("job").and_then(|j| j.as_str()).unwrap_or("");
        Some(PlannedWait::new(now, mins, job))
    });
    let mut cleaned = String::with_capacity(text.len());
    cleaned.push_str(text[..start].trim_end());
    let tail = after_close.trim_start_matches(['\r', '\n']);
    if !cleaned.is_empty() && !tail.is_empty() {
        cleaned.push_str("\n\n");
    }
    cleaned.push_str(tail);
    (wait, cleaned)
}

// ---- Wait-command heuristic (MissionWaitCommand) --------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitLength {
    Bounded(i64),
    Open,
}

fn is_open_wait_cmd(head: &str, rest: &[&str]) -> bool {
    head == "wait"
        || (head == "gh" && rest.len() >= 2 && rest[0] == "run" && rest[1] == "watch")
        || rest.contains(&"--watch")
        || (head == "tail" && rest.iter().any(|&t| t == "-f" || t == "-F" || t == "--follow" || (t.starts_with('-') && !t.starts_with("--") && (t.contains('f') || t.contains('F')))))
        || is_wait_script(head)
}

fn parse_timeout_secs(rest: &[&str]) -> Option<i64> {
    let mut j = 0;
    while j < rest.len() {
        let tok = rest[j];
        if tok.starts_with('-') {
            j += if matches!(tok, "-s" | "-k" | "--signal" | "--kill-after") { 2 } else { 1 };
        } else {
            return parse_duration_secs(tok);
        }
    }
    None
}

/// Inspect a shell command string to recognize deliberate waits (`sleep`, counted sleep loops,
/// `timeout`, `while ... sleep`, `wait`, `--watch`, `gh run watch`, `tail -f/-F`, or watch/poll
/// scripts). Ignores words inside single/double quotes so commit messages never match.
pub fn wait_command_length(command: &str) -> Option<WaitLength> {
    let stripped = strip_quoted(command);
    let segments = split_commands(&stripped);
    let (mut total_sleep, mut max_sleep, mut total_timeout) = (0i64, 0i64, 0i64);
    let (mut has_while_until, mut loop_count) = (false, None::<i64>);

    for seg in &segments {
        let tokens: Vec<&str> = seg.split_whitespace().collect();
        let i = tokens.iter().position(|t| !matches!(*t, "do" | "then") && !is_env_assign(t));
        let Some(i) = i else { continue };
        let (head, rest) = (tokens[i], &tokens[i + 1..]);

        if matches!(head, "while" | "until") {
            has_while_until = true;
        } else if head == "for" {
            if let Some(c) = parse_for_count(seg) {
                loop_count = Some(loop_count.map_or(c, |prev| prev.max(c)));
            }
        } else if is_open_wait_cmd(head, rest) {
            return Some(WaitLength::Open);
        } else if head == "sleep" {
            if let Some(secs) = rest.first().and_then(|s| parse_duration_secs(s)) {
                total_sleep = total_sleep.saturating_add(secs);
                max_sleep = max_sleep.max(secs);
            }
        } else if matches!(head, "timeout" | "gtimeout")
            && let Some(secs) = parse_timeout_secs(rest)
        {
            total_timeout = total_timeout.saturating_add(secs);
        }
    }

    if max_sleep > 0 && has_while_until {
        return Some(WaitLength::Open);
    }
    if max_sleep > 0
        && let Some(count) = loop_count
    {
        return Some(WaitLength::Bounded(count.saturating_mul(max_sleep)));
    }
    let sum = total_sleep.saturating_add(total_timeout);
    (sum > 0).then_some(WaitLength::Bounded(sum))
}

fn strip_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut quote: Option<char> = None;
    let mut esc = false;
    for c in s.chars() {
        if esc {
            esc = false;
            if quote.is_none() {
                out.push(c);
            }
            continue;
        }
        if c == '\\' && quote != Some('\'') {
            esc = true;
            continue;
        }
        match quote {
            Some(q) if c == q => {
                quote = None;
                out.push(' ');
            }
            Some(_) => {}
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                out.push(' ');
            }
            None => out.push(c),
        }
    }
    out
}

fn split_commands(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if matches!(ch, ';' | '&' | '|' | '\n') {
            if !cur.trim().is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

fn is_env_assign(tok: &str) -> bool {
    let Some((k, _)) = tok.split_once('=') else { return false };
    !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !k.starts_with(|c: char| c.is_ascii_digit())
}

fn is_wait_script(head: &str) -> bool {
    let base = head.rsplit('/').next().unwrap_or(head).to_ascii_lowercase();
    let has_ext = base.ends_with(".sh") || base.ends_with(".py") || base.ends_with(".rb") || base.ends_with(".js") || base.ends_with(".ts");
    let has_path = head.contains('/');
    (has_ext || has_path) && (base.contains("watch") || base.contains("wait") || base.contains("poll"))
}

fn parse_duration_secs(tok: &str) -> Option<i64> {
    let tok = tok.trim();
    if tok.is_empty() {
        return None;
    }
    let (num_str, mult) = match tok.as_bytes().last().copied()? {
        b's' | b'S' => (&tok[..tok.len() - 1], 1.0),
        b'm' | b'M' => (&tok[..tok.len() - 1], 60.0),
        b'h' | b'H' => (&tok[..tok.len() - 1], 3600.0),
        b'd' | b'D' => (&tok[..tok.len() - 1], 86_400.0),
        b if b.is_ascii_digit() => (tok, 1.0),
        _ => return None,
    };
    let val: f64 = num_str.parse().ok()?;
    if !val.is_finite() || val <= 0.0 {
        return None;
    }
    Some((val * mult).round() as i64)
}

fn parse_for_count(seg: &str) -> Option<i64> {
    // `for i in $(seq 1 228)` or `for i in $(seq 10)` or `for i in $(seq 1 2 10)`
    if let Some(pos) = seg.find("seq ") {
        let tail = &seg[pos + 4..];
        let end = tail.find([')', '`', ';']).unwrap_or(tail.len());
        let nums: Vec<i64> = tail[..end].split_whitespace().filter_map(|t| t.parse::<i64>().ok()).collect();
        return match nums.as_slice() {
            [n] if *n > 0 => Some(*n),
            [a, b] if b >= a => Some(b - a + 1),
            [a, step, b] if *step > 0 && b >= a => Some((b - a) / step + 1),
            _ => None,
        };
    }
    // `for i in {1..10}`
    if let Some(open) = seg.find('{')
        && let Some(close) = seg[open + 1..].find('}')
    {
        let inner = &seg[open + 1..open + 1 + close];
        if let Some((a, b)) = inner.split_once("..")
            && let (Ok(a), Ok(b)) = (a.trim().parse::<i64>(), b.trim().parse::<i64>())
            && b >= a
        {
            return Some(b - a + 1);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stall_detection_respects_threshold_api_retries_and_planned_waits() {
        let base = StallFacts { activity: WatchState::Running { alive: true }, progress_at: 1_000, ..Default::default() };
        assert_eq!(detect("t-1", &base, 1_000 + 19 * 60, DEFAULT_STALL_AFTER_SECS), None);
        let s = detect("t-1", &base, 1_000 + 20 * 60, DEFAULT_STALL_AFTER_SECS).unwrap();
        assert_eq!(s.kind, StallKind::NoProgress);
        assert_eq!(s.nudge(), Some(Nudge::StopTurn));
        assert_eq!(s.detail(1_000 + 25 * 60), "No progress for 25m");

        // API retry 504 at 25m.
        let quiet = StallFacts { heard_at: 1_000, ..base.clone() };
        let at = |f: &StallFacts, now| detect("t-1", f, now, DEFAULT_STALL_AFTER_SECS).map(|s| s.kind);
        assert_eq!(at(&quiet, 1_000 + MODEL_SILENT_SECS - 1), None);
        assert_eq!(at(&quiet, 1_000 + MODEL_SILENT_SECS), Some(StallKind::ModelSilent));
        assert_eq!(at(&StallFacts { heard_at: 1_100, ..quiet.clone() }, 1_000 + MODEL_SILENT_SECS), None, "thinking output is sound");
        assert_eq!(at(&StallFacts { tool_in_flight: true, ..quiet.clone() }, 1_000 + MODEL_SILENT_SECS), None);
        assert_eq!(at(&quiet, 1_000 + DEFAULT_STALL_AFTER_SECS), Some(StallKind::NoProgress), "the long stall still reports");

        let retry = StallFacts { provider: "pi".into(), api_retry: Some(ApiRetry { status: Some(504) }), ..base.clone() };
        let s = detect("t-1", &retry, 1_000 + 25 * 60, DEFAULT_STALL_AFTER_SECS).unwrap();
        assert_eq!(s.kind, StallKind::RetryingApi { status: Some(504), provider: "pi".into() });
        assert_eq!(s.sentence(), "pi cannot reach the API (error 504) and tries again.");

        // Dead agent -> RestartAgent.
        let dead = StallFacts { activity: WatchState::Running { alive: false }, ..base.clone() };
        let s = detect("t-1", &dead, 1_000 + 25 * 60, DEFAULT_STALL_AFTER_SECS).unwrap();
        assert_eq!(s.kind, StallKind::AgentNotRunning);
        assert_eq!(s.nudge(), Some(Nudge::RestartAgent));

        // Waiting on user or already failed -> never stalled.
        assert_eq!(detect("t-1", &StallFacts { activity: WatchState::WaitingOnUser, ..base.clone() }, 1_000 + 3600, DEFAULT_STALL_AFTER_SECS), None);
        assert_eq!(detect("t-1", &StallFacts { activity: WatchState::Failed, ..base.clone() }, 1_000 + 3600, DEFAULT_STALL_AFTER_SECS), None);

        // Planned wait: quiet until until + 5m, then PlannedWaitOverran ("Wait ran over").
        let planned = StallFacts { planned: Some(PlannedWait::new(1_000, 30, "the eval run")), ..base.clone() };
        assert_eq!(detect("t-1", &planned, 1_000 + 34 * 60, DEFAULT_STALL_AFTER_SECS), None);
        let over = detect("t-1", &planned, 1_000 + 36 * 60, DEFAULT_STALL_AFTER_SECS).unwrap();
        assert!(matches!(over.kind, StallKind::PlannedWaitOverran { .. }));
        assert_eq!(over.label(), "Wait ran over");
        assert_eq!(over.nudge(), None);

        // Running `sleep 7200` suppresses stall until +2h 5m; subagent/open call suppresses until +6h 5m.
        let running = StallFacts {
            running: vec![RunningCall { id: "c1".into(), started_at: 1_000, command: "sleep 7200; cat STATUS".into(), timeout_secs: None, open: false }],
            ..base.clone()
        };
        assert_eq!(detect("t-1", &running, 1_000 + 7200 + 299, DEFAULT_STALL_AFTER_SECS), None);
        assert!(detect("t-1", &running, 1_000 + 7200 + 301, DEFAULT_STALL_AFTER_SECS).is_some());
        let subagent = StallFacts {
            running: vec![RunningCall { id: "a1".into(), started_at: 1_000, command: String::new(), timeout_secs: None, open: true }],
            ..base.clone()
        };
        assert_eq!(detect("t-1", &subagent, 1_000 + 2 * 3600, DEFAULT_STALL_AFTER_SECS), None);
        assert_eq!(format_duration(2 * 3600 + 5 * 60), "2h 5m");
        assert_eq!(format_duration(3 * 3600), "3h");
    }

    #[test]
    fn wait_command_heuristics_match_known_cases() {
        assert_eq!(wait_command_length("sleep 3600; cat x"), Some(WaitLength::Bounded(3600)));
        assert_eq!(wait_command_length("sleep 2m && gh pr checks 12"), Some(WaitLength::Bounded(120)));
        assert_eq!(wait_command_length("for i in $(seq 1 228); do echo $i; sleep 30; done"), Some(WaitLength::Bounded(6840)));
        assert_eq!(wait_command_length("for i in {1..10}; do sleep 60; done"), Some(WaitLength::Bounded(600)));
        assert_eq!(wait_command_length("UDID=1 timeout 900 ./install.sh"), Some(WaitLength::Bounded(900)));
        assert_eq!(wait_command_length("while pgrep foo; do sleep 30; done"), Some(WaitLength::Open));
        assert_eq!(wait_command_length("./scripts/watch.sh resume.log"), Some(WaitLength::Open));
        assert_eq!(wait_command_length("./serve.sh & ./client.sh & wait"), Some(WaitLength::Open));
        assert_eq!(wait_command_length("gh run watch 1954"), Some(WaitLength::Open));
        assert_eq!(wait_command_length("gh pr checks 1954 --watch"), Some(WaitLength::Open));
        assert_eq!(wait_command_length("tail -f build.log"), Some(WaitLength::Open));
        assert_eq!(wait_command_length("N=3 ./run_stage.sh stage1b"), None);
        assert_eq!(wait_command_length("make test | tail"), None);
        assert_eq!(wait_command_length("git commit -m \"Poll the waiter less often\""), None);
    }

    #[test]
    fn parses_and_strips_loom_wait_fences() {
        let src = "Starting the eval run.\n```loom-wait\n{\"minutes\": 45, \"job\": \"the eval run\"}\n```\nWaiting now.";
        let (w, clean) = parse_wait(src, 1_000);
        let w = w.unwrap();
        assert_eq!((w.until, w.job.as_str()), (1_000 + 45 * 60, "the eval run"));
        assert_eq!(clean, "Starting the eval run.\n\nWaiting now.");

        // Clamped to 24 h max, 1 min min.
        let (big, _) = parse_wait("```loom-wait\n{\"minutes\": 3000, \"job\": \"\"}\n```", 100);
        assert_eq!(big.unwrap(), PlannedWait { until: 100 + MAX_PLANNED_WAIT_SECS, job: "a long job".into() });
    }
}
