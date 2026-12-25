//! Transient service-error classification and copy for automatic single retries.
//!
//! Overloaded (529), rate-limited (429, excluding quota/usage-limit stops handled by
//! `UsageLimit`), request timeouts (including 408), 409/425, and 5xx server errors are not the
//! thread's fault. Loom retries once automatically after [`RETRY_DELAY_SECS`] (60 s), plus
//! [`RETRY_STAGGER_SECS`] for each retry already waiting, with plain visible words instead of
//! immediately surfacing a Failed card.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Seconds Loom waits before retrying a thread stopped by a transient service error.
pub const RETRY_DELAY_SECS: i64 = 60;

/// Base exponential backoff pause for a model after repeated provider errors (10 minutes).
pub const MODEL_BACKOFF_BASE_SECS: i64 = 600;

/// Maximum exponential backoff pause for a model after repeated provider errors (2 hours).
pub const MODEL_BACKOFF_MAX_SECS: i64 = 7_200;

/// Prefix for `ThreadState::Queued { why }` when automatic dispatch is paused by model backoff.
pub const MODEL_PAUSED_PREFIX: &str = "Model paused until ";

/// Extra seconds added per retry that is already waiting, so threads stopped by the same outage
/// do not all try again in the same second (and trip the same limit again).
pub const RETRY_STAGGER_SECS: i64 = 10;

/// The most extra delay the stagger adds.
pub const RETRY_STAGGER_MAX_SECS: i64 = 120;

/// When a thread stopped at `now` retries, given how many other retries already wait.
pub fn retry_at(now: i64, waiting: usize) -> i64 {
    let extra = (waiting as i64).saturating_mul(RETRY_STAGGER_SECS).min(RETRY_STAGGER_MAX_SECS);
    now + RETRY_DELAY_SECS + extra
}

/// What kind of transient service cut-off stopped a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Overloaded,
    RateLimited,
    TimedOut,
    Server,
}

fn provider_name(_provider: &str) -> &'static str {
    "pi"
}

impl Kind {
    /// Plain ASD-STE100 sentence explaining why the provider stopped (no HTTP code jargon).
    pub fn cause_for(self, provider: &str) -> String {
        let who = provider_name(provider);
        match self {
            Kind::Overloaded => format!("{who} was busy"),
            Kind::RateLimited => format!("{who} asked Loom to slow down"),
            Kind::TimedOut => format!("{who} did not answer in time"),
            Kind::Server => format!("{who} had a temporary error"),
        }
    }
}

/// Classify a thread turn's error text. Quota/usage-limit messages return `None` because Loom's
/// usage-limit park already handles them (a quota 429 often contains `"429"`, so quota words are
/// checked first, anywhere in the text).
///
/// A status code counts only as [`loom_engine::event::http_statuses`] reads it, so a line number,
/// a port, a byte count or digits inside a UUID never do. The words (`overloaded`, `timeout`, ...)
/// count only outside file paths and URLs, so a folder or a file named after one (`src/rate_limit.rs`,
/// a worktree `t-0060-fix-timeout`) in the stderr of a process that exited is not a service error.
pub fn classify(err: &str) -> Option<Kind> {
    let lower = err.to_ascii_lowercase();
    if lower.trim().is_empty() {
        return None;
    }
    if ["budget", "quota", "usage limit", "usage_limit", "credit balance", "out of extra usage"].iter().any(|w| lower.contains(w)) {
        return None;
    }
    let codes = loom_engine::event::http_statuses(err);
    let status = |code: u16| codes.contains(&code);
    let words = without_paths(&lower);
    let said = |w: &str| words.contains(w);
    if status(529) || said("overloaded") {
        return Some(Kind::Overloaded);
    }
    if status(429) || said("rate limit") || said("rate_limit") || said("too many requests") {
        return Some(Kind::RateLimited);
    }
    if said("timed out") || said("timeout") || status(408) {
        return Some(Kind::TimedOut);
    }
    // 409 and 425 are 4xx codes that mean "try again", not "the request is wrong".
    if [500, 502, 503, 504, 409, 425].into_iter().any(status) || ["internal server error", "bad gateway", "service unavailable", "gateway timeout", "api_error"].iter().any(|w| said(w)) {
        return Some(Kind::Server);
    }
    None
}

/// `text` without its words that are file paths or URLs (a word with a `/` or a `\` and no `{` or
/// `}`, so a compact JSON error body that holds a URL keeps its words), joined by single spaces.
fn without_paths(text: &str) -> String {
    text.split_whitespace().filter(|w| !w.contains(['/', '\\']) || w.contains(['{', '}'])).collect::<Vec<_>>().join(" ")
}

/// Thread header sentence while the automatic retry is pending:
/// `"Claude was busy. Loom tries again at 16:54."`
pub fn scheduled_text(kind: Kind, provider: &str, retry_at: i64) -> String {
    format!("{}. Loom tries again at {}.", kind.cause_for(provider), crate::clock::format_clock(retry_at))
}

/// Shorter transcript line while waiting, so the header sentence is not repeated verbatim.
pub fn transcript_waiting_text(retry_at: i64) -> String {
    format!("Waiting to try again at {}.", crate::clock::format_clock(retry_at))
}

/// Visible transcript line posted when the automatic retry starts.
pub fn retrying_notice(cause: &str) -> String {
    format!("Trying again after {cause}.")
}

/// Prompt delivered to the worker when the automatic retry fires.
pub fn retry_prompt(stopped_at: i64, cause: &str) -> String {
    format!(
        "Your last turn stopped at {} because {cause}. Loom started this turn to carry on. Check what already happened before you repeat a step, then go on from where you stopped. If it stops the same way again, Loom will not try again.",
        crate::clock::format_clock(stopped_at)
    )
}

/// Visible reason when a second transient error stops the thread without another retry.
pub fn no_retry_text(kind: Kind, provider: &str) -> String {
    format!("{}. Loom will not try again.", kind.cause_for(provider))
}

/// Coordinator report when the retry also stopped on a transient error.
pub fn second_failure_report(tid: &str, title: &str, kind: Kind, provider: &str) -> String {
    format!("Thread {tid} \"{title}\" stopped: {}. Loom will not try again.", kind.cause_for(provider))
}

/// Exponential backoff delay for the `failures`-th provider-error pause (`10m → 20m → 40m → 80m → 120m`).
pub fn model_backoff_delay_secs(failures: u32) -> i64 {
    let exp = failures.saturating_sub(1).min(10);
    MODEL_BACKOFF_BASE_SECS.saturating_mul(1_i64 << exp).min(MODEL_BACKOFF_MAX_SECS)
}

/// Thread queue reason while automatic dispatch is paused for a model after provider errors.
pub fn model_paused_reason(paused_until: i64) -> String {
    format!("{MODEL_PAUSED_PREFIX}{} after provider errors", crate::clock::format_clock(paused_until))
}

/// Active or recent provider-error backoff record for one canonical model ID.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelPause {
    pub failures: u32,
    pub paused_until: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_error: String,
    pub updated_at: i64,
}

/// Persisted per-model provider-error backoff state (`LOOM_HOME/model_backoff.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelBackoffState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub models: BTreeMap<String, ModelPause>,
}

impl ModelBackoffState {
    fn key(model: &str) -> String {
        let canon = crate::routing::canonical_model_id(model);
        if canon.is_empty() { model.trim().to_ascii_lowercase() } else { canon }
    }

    /// Record a provider error for `model`, advancing its backoff window (`600s * 2^(failures - 1)`,
    /// capped at `7200s`). Returns the updated [`ModelPause`].
    pub fn record_failure(&mut self, model: &str, now: i64, error: &str) -> Option<ModelPause> {
        let key = Self::key(model);
        if key.is_empty() {
            return None;
        }
        let entry = self.models.entry(key).or_default();
        entry.failures = entry.failures.saturating_add(1);
        let delay = model_backoff_delay_secs(entry.failures);
        entry.paused_until = now.saturating_add(delay);
        entry.last_error = crate::model::clip(error.trim(), 200);
        entry.updated_at = now;
        Some(entry.clone())
    }

    /// Return the active [`ModelPause`] if `model` is currently paused (`now < paused_until`).
    pub fn active_pause(&self, model: &str, now: i64) -> Option<&ModelPause> {
        let key = Self::key(model);
        if key.is_empty() {
            return None;
        }
        self.models.get(&key).filter(|p| now < p.paused_until)
    }

    /// Reset backoff state for `model` (on turn `Completed` or manual override).
    pub fn clear(&mut self, model: &str) -> bool {
        let key = Self::key(model);
        if key.is_empty() {
            return false;
        }
        self.models.remove(&key).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_transient_errors_and_leaves_quota_and_real_failures_alone() {
        assert_eq!(classify("API Error: 529 {\"type\":\"overloaded_error\"}"), Some(Kind::Overloaded));
        assert_eq!(classify("The server is overloaded"), Some(Kind::Overloaded));
        assert_eq!(classify("HTTP 429 rate_limit_error"), Some(Kind::RateLimited));
        assert_eq!(classify("Too many requests"), Some(Kind::RateLimited));
        assert_eq!(classify("API Error: The operation timed out."), Some(Kind::TimedOut));
        assert_eq!(classify("upstream request timeout"), Some(Kind::TimedOut));
        assert_eq!(classify("API Error: 502 Bad Gateway"), Some(Kind::Server));
        assert_eq!(classify("HTTP status 503"), Some(Kind::Server));
        assert_eq!(classify("API Error: 504"), Some(Kind::Server));
        assert_eq!(classify("Internal Server Error"), Some(Kind::Server));
        // 4xx codes that mean "try again".
        assert_eq!(classify("API Error: 408 Request Time-out"), Some(Kind::TimedOut));
        assert_eq!(classify("HTTP 409 conflict"), Some(Kind::Server));
        assert_eq!(classify("status 425 too early"), Some(Kind::Server));
        assert_eq!(classify("API Error: 400 bad request"), None);
        assert_eq!(classify("Error: file has 409 lines"), None);

        // Token boundaries and strict HTTP-status context reject unrelated numbers.
        assert_eq!(classify("parse failed at line 5291"), None);
        assert_eq!(classify("Error: file has 500 lines"), None);
        assert_eq!(classify("Error: status 5040 not found"), None);
        assert_eq!(classify("HTTP 4290"), None);
        assert_eq!(classify("status 5291"), None);
        assert_eq!(classify("nothttp 429"), None);
        assert_eq!(classify("mystatus 529"), None);
        // Quota 429s belong to UsageLimit, never transient retry.
        assert_eq!(classify("429: budget exhausted for this period"), None);
        assert_eq!(classify("HTTP 429: budget exhausted for this period"), None);
        assert_eq!(classify("API Error: 429 usage limit reached"), None);
        assert_eq!(classify("429: usage limit reached"), None);
        assert_eq!(classify("Out of quota"), None);
        assert_eq!(classify("tool crashed with exit code 1"), None);
        assert_eq!(classify(""), None);
    }

    #[test]
    fn bare_429_and_529_in_stderr_are_not_classified_as_transient() {
        // Bare 3-digit numbers in stderr (issue numbers, line numbers, PIDs, ports, byte counts,
        // durations, exit codes) must not trigger transient retries.
        for msg in [
            "process exited (code 0) before the turn finished: Warning: see issue #429",
            "process exited (code 0) before the turn finished: Warning: see issue #529",
            "process exited (code 1): src/main.rs:429:12: mismatched types",
            "process exited (code 1): src/main.rs:529:5: cannot borrow",
            "Error: file has 429 lines",
            "Error: file has 529 lines",
            "worker pid 429 exited unexpectedly",
            "worker pid 529 exited unexpectedly",
            "process exited (code 1): port 429 already in use",
            "process exited (code 1): wrote 529 bytes before EOF",
            "process exited (code 1): failed after 429ms",
            "process exited (code 1): exit code 429",
            "process exited (code 1): (429) unknown error",
            "process exited (code 1): (529) unknown error",
        ] {
            assert_eq!(classify(msg), None, "false positive on: {msg}");
        }

        // HTTP-status context for 429 and 529 still classifies accurately.
        for msg in [
            "API Error: 429",
            "HTTP 429",
            "HTTP/1.1 429",
            "HTTP/2 429",
            "status 429",
            "status code 429",
            "status: 429",
            "429 Too Many Requests",
            "429 rate_limit_error",
        ] {
            assert_eq!(classify(msg), Some(Kind::RateLimited), "missed 429: {msg}");
        }
        for msg in [
            "API Error: 529",
            "HTTP 529",
            "HTTP/1.1 529",
            "HTTP/2 529",
            "status 529",
            "status code 529",
            "status: 529",
            "529 overloaded",
        ] {
            assert_eq!(classify(msg), Some(Kind::Overloaded), "missed 529: {msg}");
        }
    }

    #[test]
    fn the_session_id_warning_that_once_read_as_a_rate_limit_is_not_transient() {
        // The stderr line behind the false "pi asked Loom to slow down" retries: `b429b` in a UUID.
        let msg = "process exited (code 0) before the turn finished: Warning: No project session found with id 'c68381cb-904e-499f-aa94-73b429ba0532'; creating a new session with that id.";
        assert_eq!(classify(msg), None);
        for msg in [
            "process exited (code 1) before the turn finished: request req_011CX529aBc was dropped",
            "process exited (code 1) before the turn finished: connect ECONNREFUSED 127.0.0.1:529",
            "process exited (code 1) before the turn finished: listen EADDRINUSE: address already in use :::4290",
            "process exited (code 1) before the turn finished: at Object.<anonymous> (/app/index.js:429:5)",
            "process exited (code 1) before the turn finished: took 0.529s",
            "process exited (code 1) before the turn finished: pi v1.429 started",
            "process exited (code 1) before the turn finished: {\"exit_code\": 429}",
        ] {
            assert_eq!(classify(msg), None, "false positive on: {msg}");
        }
    }

    #[test]
    fn provider_status_shapes_are_read_wherever_pi_puts_them() {
        for (msg, kind) in [
            // The SDKs put the status first, before a body or a stand-in for one.
            ("529 status code (no body)", Kind::Overloaded),
            ("429 status code (no body)", Kind::RateLimited),
            ("429 You have sent too many requests in a short time", Kind::RateLimited),
            ("503 status code (no body)", Kind::Server),
            ("500: {\"error\":{\"message\":\"Unable to complete this request\"}}", Kind::Server),
            ("408 status code (no body)", Kind::TimedOut),
            // pi labels a provider error `<provider> (<status>): <body>`.
            ("Mistral (529): {\"message\":\"busy\"}", Kind::Overloaded),
            ("OpenAI (503): upstream connect error", Kind::Server),
            // JSON bodies, and a gateway's HTML page.
            ("{\"error\":{\"status\":429,\"message\":\"slow down\"}}", Kind::RateLimited),
            ("{\"statusCode\": 502}", Kind::Server),
            ("<html><head><title>502 Bad Gateway</title></head></html>", Kind::Server),
            ("returned 504 Gateway Time-out", Kind::Server),
        ] {
            assert_eq!(classify(msg), Some(kind), "{msg}");
        }
        // Still not transient: a client error, and a quota stop in any of these shapes.
        assert_eq!(classify("400 status code (no body)"), None);
        assert_eq!(classify("429 status code (no body): You exceeded your current quota"), None);
        assert_eq!(classify("{\"error\":{\"code\":429,\"message\":\"Resource has been exhausted (e.g. check quota).\"}}"), None);
    }

    #[test]
    fn words_in_paths_and_urls_are_not_service_errors() {
        for msg in [
            "process exited (code 1) before the turn finished: Error: Cannot find module '/repo/src/rate_limit.js'",
            "process exited (code 1) before the turn finished: ENOENT: no such file or directory, open '/repo/overloaded/index.ts'",
            "process exited (code 1) before the turn finished: Warning: Could not parse /Users/me/Library/Application Support/Loom Dev/worktrees/demo/demo/t-0060-fix-timeout-handling/.pi/settings.json",
            "process exited (code 1) before the turn finished: loaded C:\\work\\timeout-tools\\ext.js",
            "process exited (code 1) before the turn finished: see https://example.com/docs/too-many-requests",
        ] {
            assert_eq!(classify(msg), None, "false positive on: {msg}");
        }
        // The same words outside a path still count.
        assert_eq!(classify("process exited (code 1) before the turn finished: request to https://api.example/v1 timed out"), Some(Kind::TimedOut));
        assert_eq!(classify("HTTP/2 stream error: the server is overloaded"), Some(Kind::Overloaded));
        assert_eq!(classify("HTTP/2 429"), Some(Kind::RateLimited), "a status after a protocol with a slash");
        // A compact JSON error body is one word, and a URL in it does not make it a path.
        assert_eq!(classify(r#"{"type":"error","error":{"type":"overloaded_error","doc":"https://example.com/errors"}}"#), Some(Kind::Overloaded));
    }

    #[test]
    fn retries_that_wait_together_are_spread_out() {
        assert_eq!(retry_at(1_000, 0), 1_000 + RETRY_DELAY_SECS);
        assert_eq!(retry_at(1_000, 1), 1_000 + RETRY_DELAY_SECS + RETRY_STAGGER_SECS);
        assert_eq!(retry_at(1_000, 3), 1_000 + RETRY_DELAY_SECS + 3 * RETRY_STAGGER_SECS);
        assert_eq!(retry_at(1_000, 1_000), 1_000 + RETRY_DELAY_SECS + RETRY_STAGGER_MAX_SECS);
    }

    #[test]
    fn copy_uses_plain_words_and_clock_times() {
        let s = scheduled_text(Kind::Overloaded, "pi", 1_800_000_060);
        assert!(s.starts_with("pi was busy. Loom tries again at ") && s.ends_with('.'), "{s}");
        assert!(transcript_waiting_text(1_800_000_060).starts_with("Waiting to try again at "));
        assert_eq!(retrying_notice(&Kind::TimedOut.cause_for("pi")), "Trying again after pi did not answer in time.");
        let p = retry_prompt(1_800_000_000, &Kind::Server.cause_for("pi"));
        assert!(p.contains("pi had a temporary error") && p.contains("Check what already happened"), "{p}");
        assert_eq!(no_retry_text(Kind::Overloaded, "pi"), "pi was busy. Loom will not try again.");
    }

    #[test]
    fn model_backoff_doubles_from_10m_to_2h_cap_and_resets_cleanly() {
        let mut st = ModelBackoffState::default();
        let t0 = 1_800_000_000;
        let expected_delays = [600, 1_200, 2_400, 4_800, 7_200, 7_200];
        for (idx, delay) in expected_delays.into_iter().enumerate() {
            let pause = st.record_failure("anthropic/claude-opus-5-5", t0, "529 overloaded").unwrap();
            assert_eq!(pause.failures, (idx + 1) as u32);
            assert_eq!(pause.paused_until, t0 + delay, "step {}", idx + 1);
            assert!(st.active_pause("claude-opus-5-5", t0 + delay - 1).is_some());
            assert!(st.active_pause("claude-opus-5-5", t0 + delay).is_none());
        }
        // Unrelated model is unaffected.
        assert!(st.active_pause("google/gemini-4-argon", t0).is_none());
        // JSON serde(default) round-trip + empty legacy JSON compatibility.
        let json = serde_json::to_string(&st).unwrap();
        let reloaded: ModelBackoffState = serde_json::from_str(&json).unwrap();
        assert_eq!(reloaded, st);
        let empty: ModelBackoffState = serde_json::from_str("{}").unwrap();
        assert!(empty.models.is_empty());
        // Manual clear / Completed reset wipes failure counter.
        assert!(st.clear("claude-opus-5-5"));
        assert!(!st.clear("claude-opus-5-5"));
        let fresh = st.record_failure("claude-opus-5-5", t0, "503").unwrap();
        assert_eq!((fresh.failures, fresh.paused_until), (1, t0 + 600));
    }
}
