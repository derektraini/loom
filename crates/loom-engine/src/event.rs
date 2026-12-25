//! The normalized agent stream. Nothing above `loom-engine` ever sees a provider's wire format;
//! adapters translate into these and unknown lines become [`AgentEvent::Raw`] (never fatal).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One content block of an authoritative assistant message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Block {
    Text { text: String },
    Thinking { text: String },
    ToolUse { id: String, name: String, input: Value },
}

/// Why a turn ended. `is_error` on the wire always wins over `subtype == "success"` (amendment A2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum EndReason {
    Completed,
    Interrupted,
    Error(String),
    /// The plan's usage limit was hit; `resets_at` is unix seconds when the provider reported one.
    UsageLimit { resets_at: Option<i64> },
}

/// Token counts for exactly one turn, plus the provider's *cumulative* cost counter as reported.
///
/// Amendment A2: `input/output/cache_*` come from the turn's own `result.usage` and may be summed.
/// `cost_total_usd` is cumulative for the native session (it keeps growing across `--resume`), so
/// callers must convert it to a delta against a persisted per-session checkpoint and never sum it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Cumulative for the native session, as reported. `None` when the provider gives no cost.
    pub cost_total_usd: Option<f64>,
    pub context_window: Option<u64>,
    /// Context tokens of the latest assistant message in this turn
    /// (`input + cache_read + cache_write + output` when non-zero), for context-fill readout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_context_tokens: Option<u64>,
    /// The model the provider says served the turn, when known.
    pub model: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    SessionStarted { native_id: String, model: String },
    TurnStarted,
    TextDelta { block: u32, text: String },
    ThinkingDelta { block: u32, text: String },
    /// A new structured-output tool call started (e.g. after a schema-validation retry): clear
    /// any previously buffered `StructuredDelta` chunks before appending the new stream.
    StructuredReset,
    /// Partial JSON of a structured-output (`--json-schema` / `loom_respond`) answer as it streams.
    StructuredDelta { partial_json: String },
    /// Authoritative full assistant message; replaces any streamed deltas for the same message.
    Message { blocks: Vec<Block> },
    ToolStarted { id: String, name: String, input: Value },
    /// Live cumulative output snapshot from a running tool (e.g. Pi's `tool_execution_update`).
    ToolOutput { id: String, output: String },
    ToolFinished {
        id: String,
        is_error: bool,
        excerpt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
    },
    PermissionRequested {
        req: String,
        tool: String,
        input: Value,
    },
    /// The provider is retrying an upstream API call (e.g. 529/504): NOT forward progress.
    ApiRetry { status: Option<u16> },
    /// The provider auto-denied a tool call (no prompt channel, or a deny rule).
    PermissionDenied { tool: String, detail: String },
    /// `usage` is the turn's own token counts; `None` for a turn that did no model work.
    TurnEnded { reason: EndReason, final_text: String, structured: Option<Value>, usage: Option<TurnUsage> },
    /// The provider took a message we sent off its input queue. `mid_turn` means it was folded
    /// into the turn already running (a steer), so no separate turn will follow for it. Not
    /// `mid_turn`: a message sent as a steer reached the provider after its turn had settled, so
    /// it starts a turn of its own.
    MessageTaken { mid_turn: bool },
    /// The live session reported its active model, active thinking level, and/or the thinking
    /// levels supported by that model (at startup, after `set_model`, or after `set_thinking_level`).
    ModelChanged {
        model: String,
        thinking_level: Option<String>,
        available_levels: Vec<String>,
    },
    /// Incremental cumulative session cost reported mid-turn after each assistant message, so
    /// Hub can interrupt scheduled runs live if a per-run or monthly spend ceiling is reached.
    CostProgress { cost_total_usd: f64 },
    /// The child process is gone. Always the last event of a run.
    Exited { code: Option<i32> },
    /// Stderr tail or diagnostics worth showing in a failure banner.
    Stderr { line: String },
    /// Anything unrecognized: logged, never fatal.
    Raw { line: String },
}

/// How a message is delivered to a live session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// Start a turn now (the session is idle).
    Now,
    /// The session is mid-turn: steer it (provider permitting), else queue as a follow-up.
    Steer,
    FollowUp,
}

/// What [`crate::Session::send`] did with a message, by the session's own view of its turn
/// (the caller's view can lag: the turn's end may still be on its way as an event).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    /// It starts a turn of its own.
    Started,
    /// It joins the turn in flight (a steer or a follow-up): no turn of its own follows.
    Joined,
}

/// A reasoning effort. The words are pi's thinking levels; they are also what Loom stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh")]
    XHigh,
    Max,
}

impl Effort {
    pub const ALL: [Effort; 7] = [Effort::Off, Effort::Minimal, Effort::Low, Effort::Medium, Effort::High, Effort::XHigh, Effort::Max];

    /// The word for this level, as pi's `--thinking` and Loom's files spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            Effort::Off => "off",
            Effort::Minimal => "minimal",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::XHigh => "xhigh",
            Effort::Max => "max",
        }
    }

    /// The level a word names (surrounding space ignored); `None` for an empty or unknown word.
    pub fn parse(word: &str) -> Option<Effort> {
        let word = word.trim();
        Effort::ALL.into_iter().find(|e| e.as_str() == word)
    }
}

/// How a session starts: a new one, a later turn of a stored one, or a record file to continue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionStart {
    /// First spawn: the provider creates the session with this id.
    New(String),
    /// A later spawn: the provider continues the session with this id.
    Resume(String),
    /// Continue the session stored in this record file instead of one found by id (pi resumes an
    /// imported session by file: `--session <file>`).
    File(std::path::PathBuf),
}

impl Default for SessionStart {
    fn default() -> Self {
        SessionStart::New(String::new())
    }
}

impl SessionStart {
    /// The provider-native session id; a record file has none.
    pub fn id(&self) -> Option<&str> {
        match self {
            SessionStart::New(id) | SessionStart::Resume(id) => Some(id),
            SessionStart::File(_) => None,
        }
    }
}

/// What a deny says when the caller gave no reason.
pub const DENIED: &str = "The user denied this request.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    /// Allow the call. Allowing a tool for the whole thread is the caller's record: every later
    /// call still reaches the caller's gate.
    Allow,
    Deny { message: Option<String> },
    /// Answer an `AskUserQuestion` request: allow it with the original input plus `answers`, an
    /// object mapping each question's text to the chosen label(s) or the user's own words
    /// (shape captured from 2.1.326, `fixtures/claude/*-s7-askuserquestion.stdin.jsonl`).
    Answer { answers: Value },
}

/// The first HTTP error status (400 to 599) that an error text names. See [`http_statuses`].
pub fn http_status(text: &str) -> Option<u16> {
    http_statuses(text).into_iter().next()
}

/// Every HTTP error status (400 to 599) that an error text names, in order. One reading for the
/// whole app: the automatic retry, the stall card and the failed-turn card all use it.
///
/// A three-digit number counts only when it is written as a status:
/// - at the very start, as the provider SDKs write it (`529 {"type":"error",…}`,
///   `429 status code (no body)`, `503: upstream connect error`);
/// - after a status word (`API Error: 429`, `HTTP 429`, `HTTP/2 503`, `HTTP Error 502`,
///   `upstream 504`, `status 504`, `status code: 429`, `status=529`, `"status": 429`,
///   `"statusCode":503`, `"code": 429`);
/// - in parentheses before a colon, as pi labels a provider's error (`Mistral (429): …`);
/// - just before its own reason phrase (`503 Service Unavailable`, `<title>502 Bad Gateway`).
///
/// So a line or column number (`main.rs:429:12`), a port (`:5290`, `port 529`), a byte count, a
/// duration (`429ms`), a process or issue number (`pid 429`, `#529`), a decimal or a version
/// (`0.429`, `1.529`), or digits inside a longer word or number (`b429b` in a UUID, `4290`) is
/// never a status.
pub fn http_statuses(text: &str) -> Vec<u16> {
    // ASCII lowercasing keeps every byte offset, so `lower` slices line up with `text`.
    let lower = text.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i - start != 3 || !matches!(b[start], b'4' | b'5') || !standalone(b, start, i) {
            continue;
        }
        let Ok(code) = lower[start..i].parse::<u16>() else { continue };
        let before = &lower[..start];
        if before.trim().is_empty() || after_status_word(before) || in_parens_before_colon(b, start, i) || reason_follows(code, &lower[i..]) {
            out.push(code);
        }
    }
    out
}

/// The digits `b[start..end]` are a number of their own: not inside a word or a longer number, and
/// not the end or the start of a decimal or a version (`1.429`, `429.5`).
fn standalone(b: &[u8], start: usize, end: usize) -> bool {
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    if let Some(&c) = start.checked_sub(1).and_then(|p| b.get(p))
        && (word(c) || (matches!(c, b'.' | b',') && start >= 2 && b[start - 2].is_ascii_digit()))
    {
        return false;
    }
    if let Some(&c) = b.get(end)
        && (word(c) || (matches!(c, b'.' | b',') && b.get(end + 1).is_some_and(u8::is_ascii_digit)))
    {
        return false;
    }
    true
}

/// Lowercase words that put a status number after them (separators and one quote may sit
/// between). A word only counts at the start of a word: `nothttp 429` and `mystatus 529` do not.
const STATUS_WORDS: [&str; 19] = [
    "http",
    "http/1.0",
    "http/1.1",
    "http/2",
    "http/2.0",
    "http/3",
    "http error",
    "api error",
    "upstream",
    "status",
    "status code",
    "statuscode",
    "status_code",
    "\"status\"",
    "\"statuscode\"",
    "\"status_code\"",
    "\"code\"",
    "'status'",
    "'code'",
];

fn after_status_word(before: &str) -> bool {
    let head = before.strip_suffix(['"', '\'']).unwrap_or(before);
    let head = head.trim_end_matches([' ', '\t', ':', '=', '(']);
    STATUS_WORDS.iter().any(|w| head.strip_suffix(w).is_some_and(|rest| rest.chars().next_back().is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')))
}

/// `(429):`, pi's label for a provider's error (`<provider> (<status>): <body>`).
fn in_parens_before_colon(b: &[u8], start: usize, end: usize) -> bool {
    start > 0 && b[start - 1] == b'(' && b.get(end) == Some(&b')') && b.get(end + 1) == Some(&b':')
}

/// `after` (lowercase) opens with the status's own reason phrase, as a whole word.
fn reason_follows(code: u16, after: &str) -> bool {
    let phrases: &[&str] = match code {
        400 => &["bad request"],
        401 => &["unauthorized"],
        403 => &["forbidden"],
        404 => &["not found"],
        408 => &["request timeout", "request time-out"],
        409 => &["conflict"],
        413 => &["payload too large", "request entity too large"],
        425 => &["too early"],
        429 => &["too many requests"],
        500 => &["internal server error"],
        502 => &["bad gateway"],
        503 => &["service unavailable", "service temporarily unavailable"],
        504 => &["gateway timeout", "gateway time-out"],
        529 => &["overloaded", "site is overloaded"],
        _ => &[],
    };
    let rest = after.trim_start_matches([' ', '\t', '-', ':']);
    phrases.iter().any(|p| rest.strip_prefix(p).is_some_and(|tail| !tail.starts_with(|c: char| c.is_ascii_alphanumeric())))
}

/// Clip `s` to at most `max` characters from the start, appending `…` if truncated.
pub(crate) fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_owned() } else { s.chars().take(max).collect::<String>() + "…" }
}

/// Keep the trailing `max` characters of `s`, snapping past the first partial line when multi-line.
pub(crate) fn clip_tail(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        return s.to_owned();
    }
    let skip = count - max;
    let byte_start = s.char_indices().nth(skip).map(|(b, _)| b).unwrap_or(s.len());
    let tail = &s[byte_start..];
    if let Some(nl) = tail.find('\n')
        && nl + 1 < tail.len()
    {
        return tail[nl + 1..].to_owned();
    }
    tail.to_owned()
}

/// A plan limit, as opposed to a transient 429: only wording that says so counts.
pub(crate) fn is_usage_limit(text: &str) -> bool {
    let t = text.to_lowercase();
    ["usage limit", "limit reached", "out of extra usage"].iter().any(|w| t.contains(w))
}

#[cfg(test)]
mod tests {
    use super::{http_status, http_statuses, is_usage_limit};

    #[test]
    fn a_plan_limit_is_a_usage_limit_and_a_plain_429_is_not() {
        assert!(is_usage_limit("429 {\"message\":\"usage limit reached\"}"));
        assert!(!is_usage_limit("429 rate limit exceeded, please retry"));
    }

    #[test]
    fn statuses_in_the_shapes_providers_write() {
        for (text, code) in [
            // The SDKs: the status first, then the body or a stand-in for it.
            ("529 {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}", 529),
            ("429 status code (no body)", 429),
            ("  503: upstream connect error", 503),
            ("429", 429),
            // After a status word.
            ("API Error: 429 {\"type\":\"error\"}", 429),
            ("HTTP 502", 502),
            ("HTTP/1.1 503 Service Unavailable", 503),
            ("http/2 429", 429),
            ("HTTP Error 504: Gateway Time-out", 504),
            ("Error: upstream 504", 504),
            ("Provider returned status 503 (Service Unavailable)", 503),
            ("Request failed with status code 429", 429),
            ("got status: 429 Too Many Requests.", 429),
            ("status=529", 529),
            ("status code (500)", 500),
            ("(status 504)", 504),
            ("{\"error\":{\"status\":429,\"message\":\"slow down\"}}", 429),
            ("{\"statusCode\": 503}", 503),
            ("{\"status\": \"529\"}", 529),
            ("{\"error\":{\"code\":429,\"status\":\"RESOURCE_EXHAUSTED\"}}", 429),
            ("{'status': 502}", 502),
            // pi's `<provider> (<status>): <body>`.
            ("Mistral (429): {\"message\":\"Requests rate limit exceeded\"}", 429),
            // Before the reason phrase, wherever it sits.
            ("Gateway returned 503 Service Unavailable", 503),
            ("<html><head><title>502 Bad Gateway</title></head>", 502),
            ("upstream said 529 overloaded_error", 529),
            ("proxy: 504 - gateway timeout", 504),
            ("it answered 409 Conflict", 409),
            ("HTTP 429.", 429),
        ] {
            assert_eq!(http_status(text), Some(code), "{text}");
        }
    }

    #[test]
    fn numbers_that_are_not_statuses() {
        for text in [
            // A UUID in pi's "creating a new session" warning (the bare `429` misread before 0.5.1).
            "Warning: No project session found with id 'c68381cb-904e-499f-aa94-73b429ba0532'; creating a new session with that id.",
            "request req_011CX429aBc failed",
            // Line and column numbers.
            "src/main.rs:429:12: mismatched types",
            "at Object.<anonymous> (/app/index.js:529:5)",
            "parse failed at line 503",
            // Ports and addresses.
            "connect ECONNREFUSED 127.0.0.1:529",
            "listen EADDRINUSE: address already in use :::5290",
            "port 429 already in use",
            "http://localhost:429/v1/messages",
            "see https://httpstat.us/503",
            // Counts, sizes, durations.
            "wrote 529 bytes before EOF",
            "Read 4290 bytes",
            "file has 429 lines",
            "failed after 429ms",
            "took 0.529s",
            "pi v1.429 started",
            "retry 429.5 times",
            // Ids, numbers and codes that are not HTTP.
            "worker pid 429 exited unexpectedly",
            "see issue #529",
            "exit code 429",
            "process exited (code 1): (429) unknown error",
            "{\"exit_code\": 429}",
            "nothttp 429",
            "mystatus 529",
            "HTTP 4290",
            "status 5291",
            "HTTP 42",
            "HTTP 429x",
            // Not an error status at all.
            "HTTP 200 OK",
            "status 302",
            "merge stopped: 409 conflicts were found",
            "",
        ] {
            assert_eq!(http_status(text), None, "{text}");
        }
    }

    #[test]
    fn every_status_in_order() {
        assert_eq!(http_statuses("HTTP 502 Bad Gateway, then status 429, at line 503"), vec![502, 429]);
        assert_eq!(http_statuses("process exited (code 1) before the turn finished: src/main.rs:429:12"), Vec::<u16>::new());
        // A status after unrelated text still needs its own context.
        assert_eq!(http_statuses("process exited (code 1) before the turn finished: 429 Too Many Requests"), vec![429]);
        assert_eq!(http_statuses("process exited (code 1) before the turn finished: 429 tests passed"), Vec::<u16>::new());
    }

    #[test]
    fn effort_words_parse_and_a_session_start_names_its_id() {
        use super::{Effort, SessionStart};
        for e in Effort::ALL {
            assert_eq!(Effort::parse(e.as_str()), Some(e));
        }
        assert_eq!((Effort::parse(" high "), Effort::parse(""), Effort::parse("ludicrous")), (Some(Effort::High), None, None));
        assert_eq!(SessionStart::New("a".into()).id(), Some("a"));
        assert_eq!(SessionStart::Resume("b".into()).id(), Some("b"));
        assert_eq!(SessionStart::File("/x/y.jsonl".into()).id(), None);
        assert_eq!(SessionStart::default(), SessionStart::New(String::new()));
    }
}
