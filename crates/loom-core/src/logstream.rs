//! Structured log stream model and parser for live command/tool output.
//!
//! Pure and UI-free: turns raw log lines (JSONL, logfmt, middot-separated structured logs, or plain
//! shell/compiler/test output) into typed [`LogLine`] records inside a bounded [`LogStream`] ring
//! buffer, with level counts, pause-snapshot accounting, and ordered UTF-8 byte spans for
//! single-pass styled rendering.

use serde_json::Value;
use std::collections::VecDeque;

/// Default ring-buffer capacity for one log stream (keeps the newest lines).
const DEFAULT_CAP: usize = 2_000;

/// Maximum characters stored in `TranscriptItem.text` for command tool output (tail-preserved on
/// line boundaries so live and finished log cards keep the newest lines).
pub const MAX_STORED_CHARS: usize = 16_384;

/// True for shell/command execution tools whose output belongs in a log card.
pub fn is_command_tool(tool: &str) -> bool {
    crate::activity::ToolKind::of(tool) == crate::activity::ToolKind::Run
}

/// Keep at most the last `max_chars` characters of `text`, snapping forward past a partial first
/// line when a newline exists within the kept tail so the first visible row stays whole.
pub fn clip_tail(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    let skip = count - max_chars;
    let byte_start = text.char_indices().nth(skip).map(|(b, _)| b).unwrap_or(text.len());
    let tail = &text[byte_start..];
    if let Some(nl) = tail.find('\n')
        && nl + 1 < tail.len()
    {
        return tail[nl + 1..].to_owned();
    }
    tail.to_owned()
}

/// Severity level of one parsed log line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LogLevel {
    #[default]
    Info,
    Warn,
    Error,
}

impl LogLevel {
    /// Fixed 5-character column label so messages align vertically in mono.
    pub const fn padded(self) -> &'static str {
        match self {
            LogLevel::Info => "info ",
            LogLevel::Warn => "warn ",
            LogLevel::Error => "error",
        }
    }
}

/// Active severity filter tab on a log card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LogFilter {
    #[default]
    All,
    Info,
    Warn,
    Error,
}

impl LogFilter {
    pub const ALL: [LogFilter; 4] = [LogFilter::All, LogFilter::Info, LogFilter::Warn, LogFilter::Error];

    pub const fn label(self) -> &'static str {
        match self {
            LogFilter::All => "All",
            LogFilter::Info => "Info",
            LogFilter::Warn => "Warn",
            LogFilter::Error => "Error",
        }
    }

    pub const fn matches(self, level: LogLevel) -> bool {
        match self {
            LogFilter::All => true,
            LogFilter::Info => matches!(level, LogLevel::Info),
            LogFilter::Warn => matches!(level, LogLevel::Warn),
            LogFilter::Error => matches!(level, LogLevel::Error),
        }
    }

    pub const fn count(self, counts: LogCounts) -> usize {
        match self {
            LogFilter::All => counts.all,
            LogFilter::Info => counts.info,
            LogFilter::Warn => counts.warn,
            LogFilter::Error => counts.error,
        }
    }
}

/// Counts per severity level in a [`LogStream`] (or paused snapshot).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LogCounts {
    pub all: usize,
    pub info: usize,
    pub warn: usize,
    pub error: usize,
}

impl LogCounts {
    fn add(&mut self, level: LogLevel) {
        self.all += 1;
        match level {
            LogLevel::Info => self.info += 1,
            LogLevel::Warn => self.warn += 1,
            LogLevel::Error => self.error += 1,
        }
    }

    fn sub(&mut self, level: LogLevel) {
        self.all = self.all.saturating_sub(1);
        match level {
            LogLevel::Info => self.info = self.info.saturating_sub(1),
            LogLevel::Warn => self.warn = self.warn.saturating_sub(1),
            LogLevel::Error => self.error = self.error.saturating_sub(1),
        }
    }
}

/// Semantic value type for Value Inks coloring (data typing, never thread state).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ValueKind {
    /// Identifiers, labels, quoted strings, or descriptive notes (`PricingTable`, `default`, `must be an array`).
    Str,
    /// Numbers, ratios, durations, sizes, percentages (`5923ms`, `2815`, `81/100`, `1.8s`, `184kb`, `200`).
    Num,
    /// Routes, URLs, and filesystem paths (`/api/render`, `crates/loom-app/src/theme.rs`).
    Path,
    /// Unclassified plain value.
    Plain,
}

/// One structured field or middot-separated detail note on a [`LogLine`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LogField {
    /// Empty for a standalone detail note (e.g. `cleanup · removed 26 stale sessions`).
    pub key: String,
    pub value: String,
    pub kind: ValueKind,
}

/// Semantic role of one byte span returned by [`LogLine::layout_spans`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpanRole {
    Timestamp,
    Level(LogLevel),
    Message,
    Separator,
    Key,
    Value(ValueKind),
}

/// One ordered, non-overlapping UTF-8 byte range in a formatted log row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StyledSpan {
    pub start: usize,
    pub end: usize,
    pub role: SpanRole,
}

/// Which optional columns a row draws before its message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Columns {
    pub timestamp: bool,
    pub level: bool,
}

/// One parsed line in a [`LogStream`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LogLine {
    /// Monotonic 1-based sequence number across the stream's lifetime.
    pub seq: u64,
    /// Clock time (`HH:MM:SS`) when present on the line.
    pub timestamp: Option<String>,
    pub level: LogLevel,
    /// The level is known: the line named it (a level word, a JSON `level`), or it matched a
    /// compiler/test/shell error or warning pattern. A plain line is `Info` but not classified, and
    /// draws no level word.
    pub classified: bool,
    /// Primary event or message text.
    pub message: String,
    /// Structured `key=value` fields or middot-separated notes following the message.
    pub fields: Vec<LogField>,
    /// Cleaned original line (ANSI escapes stripped), for hover tooltips and copy.
    pub raw: String,
}

impl LogLine {
    /// Format this line into a single copyable string and ordered non-overlapping UTF-8 byte spans
    /// ready for `rune::rich(text, spans)`.
    ///
    /// When `columns.timestamp` is true, rows without a timestamp receive an 8-space blank gutter so
    /// the level and message columns stay vertically aligned across mixed lines. `columns.level`
    /// draws the level column; an unclassified line leaves it blank, so it never claims a level
    /// it does not have.
    pub fn layout_spans(&self, columns: Columns) -> (String, Vec<StyledSpan>) {
        let Columns { timestamp: show_timestamp, level: show_level } = columns;
        let mut out = String::with_capacity(self.raw.len() + 24);
        let mut spans = Vec::with_capacity(4 + self.fields.len() * 3);

        if show_timestamp {
            if let Some(ts) = &self.timestamp {
                push_span(&mut out, &mut spans, ts, SpanRole::Timestamp);
            } else {
                out.push_str("        ");
            }
            out.push_str("  ");
        }

        if show_level {
            if self.classified {
                push_span(&mut out, &mut spans, self.level.padded(), SpanRole::Level(self.level));
            } else {
                out.push_str("     ");
            }
            out.push_str("  ");
        }

        let mut wrote_body = false;
        if !self.message.is_empty() {
            push_span(&mut out, &mut spans, &self.message, SpanRole::Message);
            wrote_body = true;
        }

        for f in &self.fields {
            if wrote_body {
                push_span(&mut out, &mut spans, " · ", SpanRole::Separator);
            }
            if !f.key.is_empty() {
                let start = out.len();
                out.push_str(&f.key);
                out.push('=');
                spans.push(StyledSpan { start, end: out.len(), role: SpanRole::Key });
            }
            if !f.value.is_empty() {
                push_span(&mut out, &mut spans, &f.value, SpanRole::Value(f.kind));
            }
            wrote_body = true;
        }

        (out, spans)
    }
}

fn push_span(out: &mut String, spans: &mut Vec<StyledSpan>, s: &str, role: SpanRole) {
    if s.is_empty() {
        return;
    }
    let start = out.len();
    out.push_str(s);
    spans.push(StyledSpan { start, end: out.len(), role });
}

/// Bounded ring buffer of parsed log lines with live counts and pause-snapshot queries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogStream {
    cap: usize,
    lines: VecDeque<LogLine>,
    counts: LogCounts,
    next_seq: u64,
    version: u64,
    timestamps_present: usize,
    classified_present: usize,
    exit_code: Option<i32>,
}

impl Default for LogStream {
    fn default() -> Self {
        Self::new(DEFAULT_CAP)
    }
}

impl LogStream {
    fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            lines: VecDeque::new(),
            counts: LogCounts::default(),
            next_seq: 1,
            version: 0,
            timestamps_present: 0,
            classified_present: 0,
            exit_code: None,
        }
    }

    /// Build a stream from a multi-line text buffer (e.g. a command tool's `TranscriptItem.text`).
    #[cfg(test)]
    pub fn from_text(raw: &str) -> Self {
        let mut s = Self::default();
        s.push_text(raw);
        s
    }

    /// Parse and append one raw line. Blank lines (after ANSI stripping) are ignored. The shell
    /// tool's closing "Command exited with code N" is not a line: it sets [`Self::exit_code`].
    pub fn push_line(&mut self, raw: &str) -> Option<&LogLine> {
        let cleaned = strip_ansi(raw);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(code) = exit_code_line(trimmed) {
            self.exit_code = Some(code);
            self.version += 1;
            return None;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        let parsed = parse_cleaned(seq, trimmed);
        if self.lines.len() >= self.cap
            && let Some(old) = self.lines.pop_front()
        {
            self.counts.sub(old.level);
            if old.timestamp.is_some() {
                self.timestamps_present = self.timestamps_present.saturating_sub(1);
            }
            if old.classified {
                self.classified_present = self.classified_present.saturating_sub(1);
            }
        }
        self.counts.add(parsed.level);
        if parsed.timestamp.is_some() {
            self.timestamps_present += 1;
        }
        if parsed.classified {
            self.classified_present += 1;
        }
        self.lines.push_back(parsed);
        self.version += 1;
        self.lines.back()
    }

    /// Parse and append every non-empty line in `chunk`.
    pub fn push_text(&mut self, chunk: &str) {
        for line in chunk.lines() {
            self.push_line(line);
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn counts(&self) -> LogCounts {
        self.counts
    }

    /// Monotonically bumped on every appended (or evicted) line; useful for virtual-row invalidation.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Highest sequence number currently in the stream (`0` when empty).
    pub fn latest_seq(&self) -> u64 {
        self.lines.back().map(|l| l.seq).unwrap_or(0)
    }

    pub fn lines(&self) -> &VecDeque<LogLine> {
        &self.lines
    }

    /// True if at least one retained line carries a clock timestamp.
    pub fn has_timestamps(&self) -> bool {
        self.timestamps_present > 0
    }

    /// True if at least one retained line has a known level, so rows draw the level column.
    pub fn has_levels(&self) -> bool {
        self.classified_present > 0
    }

    /// The exit code from the shell tool's closing "Command exited with code N", when it came.
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }

    /// Visible lines matching `filter`, optionally frozen at `paused_at_seq`.
    pub fn visible_lines(&self, filter: LogFilter, paused_at_seq: Option<u64>) -> Vec<&LogLine> {
        self.lines
            .iter()
            .filter(|l| filter.matches(l.level) && paused_at_seq.is_none_or(|max| l.seq <= max))
            .collect()
    }

    /// Number of retained lines that arrived after `paused_at_seq` matching `filter`.
    pub fn buffered_since(&self, paused_at_seq: u64, filter: LogFilter) -> usize {
        self.lines.iter().filter(|l| l.seq > paused_at_seq && filter.matches(l.level)).count()
    }

    /// Counts up to `paused_at_seq` (or O(1) live [`Self::counts`] when not paused).
    pub fn counts_up_to(&self, paused_at_seq: Option<u64>) -> LogCounts {
        let Some(max) = paused_at_seq else {
            return self.counts;
        };
        let mut c = LogCounts::default();
        for l in &self.lines {
            if l.seq <= max {
                c.add(l.level);
            }
        }
        c
    }
}

/// Pass and fail counts from a test runner's summary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TestCounts {
    pub passed: usize,
    /// Failed tests, and tests that errored before they could pass or fail.
    pub failed: usize,
}

impl TestCounts {
    pub fn total(&self) -> usize {
        self.passed + self.failed
    }
}

/// The test counts a command's output reports, read from its summary lines only (cheap: no
/// per-test parsing). Cargo's `test result:` lines are summed over every test binary; else the
/// last pytest (`=== 4 failed, 8 passed in 0.3s ===`), jest (`Tests: 4 failed, 8 passed, 12 total`)
/// or vitest (`Tests  4 failed | 8 passed (12)`) summary counts. `None` when no summary counts a
/// test.
pub fn test_counts(output: &str) -> Option<TestCounts> {
    let (mut cargo, mut found_cargo, mut last) = (TestCounts::default(), false, None);
    for raw in output.lines() {
        let line = strip_ansi(raw);
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("test result:") {
            let c = counts_in(rest);
            cargo.passed += c.passed;
            cargo.failed += c.failed;
            found_cargo = true;
        } else if is_runner_summary(l) {
            last = Some(counts_in(l));
        }
    }
    let c = if found_cargo { Some(cargo) } else { last };
    c.filter(|c| c.total() > 0)
}

fn is_runner_summary(l: &str) -> bool {
    let counts = l.contains(" passed") || l.contains(" failed");
    // pytest frames its summary in `=`; jest says `Tests:`, vitest `Tests  ` (not `Test Files`).
    counts && ((l.starts_with('=') && l.ends_with('=')) || l.starts_with("Tests:") || l.starts_with("Tests "))
}

/// `<n> passed`, `<n> failed`, `<n> error(s)` pairs in a summary line.
fn counts_in(s: &str) -> TestCounts {
    let words: Vec<&str> = s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let mut c = TestCounts::default();
    for pair in words.windows(2) {
        let Ok(n) = pair[0].parse::<usize>() else { continue };
        match pair[1] {
            "passed" => c.passed += n,
            "failed" | "error" | "errors" => c.failed += n,
            _ => {}
        }
    }
    c
}

/// Parse one raw line into a [`LogLine`] with sequence number `seq`.
pub fn parse_line(seq: u64, raw: &str) -> LogLine {
    let cleaned = strip_ansi(raw);
    parse_cleaned(seq, cleaned.trim())
}

/// The code from the shell tool's closing line "Command exited with code N" (ANSI stripped).
pub fn exit_code_line(line: &str) -> Option<i32> {
    line.trim().strip_prefix("Command exited with code ")?.trim().parse().ok()
}

// -------------------------------------------------------------------------------------------------
// Parsing helpers
// -------------------------------------------------------------------------------------------------

/// Strip ANSI CSI (`\x1b[...m`) and OSC (`\x1b]...\x07` / `\x1b\\`) escape sequences and `\r`.
pub fn strip_ansi(input: &str) -> String {
    if !input.as_bytes().iter().any(|&b| b == 0x1b || b == b'\r') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\r' {
            i += 1;
            continue;
        }
        if b == 0x1b {
            i += 1;
            if i < bytes.len() && bytes[i] == b'[' {
                // CSI sequence: parameter bytes 0x30..=0x3f, intermediates 0x20..=0x2f, final 0x40..=0x7e.
                i += 1;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
            } else if i < bytes.len() && bytes[i] == b']' {
                // OSC sequence: ends at BEL (0x07) or ST (`\x1b\\`).
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == 0x07 {
                        i += 1;
                        break;
                    }
                    if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                        i += 2;
                        break;
                    }
                    i += 1;
                }
            } else if i < bytes.len() && bytes[i].is_ascii() {
                // Two-byte ESC sequence (e.g. ESC 7 / ESC 8 / ESC c). Never skip one byte into a
                // multi-byte UTF-8 character following a bare ESC byte.
                i += 1;
            }
            continue;
        }
        // Advance one UTF-8 char from `input[i..]`.
        let Some(ch) = input[i..].chars().next() else { break };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_cleaned(seq: u64, raw: &str) -> LogLine {
    if raw.starts_with('{')
        && raw.ends_with('}')
        && let Some(line) = parse_json_line(seq, raw)
    {
        return line;
    }

    let mut rest = raw;
    let mut timestamp = None;
    if let Some((ts, after)) = take_leading_timestamp(rest) {
        timestamp = Some(ts);
        rest = after.trim_start();
    }

    let (level, explicit_level, after_level) = take_leading_level(rest);
    if explicit_level {
        rest = after_level.trim_start();
    }

    let has_prefix = timestamp.is_some() || explicit_level;
    let (message, fields) = if !has_prefix && rest.starts_with("line=") {
        // `agent-cli` wraps raw subprocess output as `line=<text>`; keep it verbatim rather than
        // splitting it into logfmt `key=value` fields or ` · ` segments.
        (rest.to_owned(), Vec::new())
    } else if rest.contains(" · ") {
        parse_middot_body(rest)
    } else {
        parse_logfmt_body(rest, has_prefix)
    };

    let (level, classified) = if explicit_level { (level, true) } else { infer_level_from_message(&message, raw).map_or((LogLevel::Info, false), |l| (l, true)) };

    LogLine {
        seq,
        timestamp,
        level,
        classified,
        message,
        fields,
        raw: raw.to_owned(),
    }
}

fn parse_json_line(seq: u64, raw: &str) -> Option<LogLine> {
    let Value::Object(map) = serde_json::from_str::<Value>(raw).ok()? else {
        return None;
    };
    let mut timestamp = None;
    let mut level = None;
    let mut message = None;
    let mut fields = Vec::new();

    let mut entries: Vec<(&String, &Value)> = map.iter().collect();
    entries.sort_by_key(|(k, _)| *k);
    for (k, v) in entries {
        let low = k.to_ascii_lowercase();
        if timestamp.is_none() && matches!(low.as_str(), "ts" | "time" | "timestamp" | "@timestamp")
            && let Some(s) = v.as_str() {
                timestamp = extract_hms(s);
                continue;
            }
        if level.is_none() && matches!(low.as_str(), "level" | "lvl" | "severity" | "sev")
            && let Some(s) = v.as_str() {
                level = parse_level_word(s);
                continue;
            }
        if message.is_none() && matches!(low.as_str(), "msg" | "message" | "event")
            && let Some(s) = v.as_str() {
                message = Some(s.to_owned());
                continue;
            }
        let val = match v {
            Value::String(s) => s.clone(),
            Value::Null => "null".to_owned(),
            Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => v.to_string(),
        };
        let kind = match v {
            Value::Number(_) => ValueKind::Num,
            Value::Bool(_) => ValueKind::Str,
            Value::Null | Value::String(_) | Value::Array(_) | Value::Object(_) => classify_value(&val),
        };
        fields.push(LogField { key: k.clone(), value: val, kind });
    }

    let msg = message.unwrap_or_default();
    let lvl = level.or_else(|| infer_level_from_message(&msg, raw));
    Some(LogLine { seq, timestamp, level: lvl.unwrap_or_default(), classified: lvl.is_some(), message: msg, fields, raw: raw.to_owned() })
}

/// Extract a leading timestamp (`HH:MM:SS`, `HH:MM:SS.fff`, or ISO8601 `YYYY-MM-DD[T ]HH:MM:SS...`),
/// optionally wrapped in `[...]`. Returns `("HH:MM:SS", remainder)`.
fn take_leading_timestamp(s: &str) -> Option<(String, &str)> {
    let (inner, after_wrap) = if let Some(rest) = s.strip_prefix('[') {
        let close = rest.find(']')?;
        (&rest[..close], &rest[close + 1..])
    } else {
        let end = s.find(char::is_whitespace).unwrap_or(s.len());
        let first = &s[..end];
        // Handle space-separated `YYYY-MM-DD HH:MM:SS...`.
        if is_iso_date(first) {
            let after_date = s[end..].trim_start();
            let t_end = after_date.find(char::is_whitespace).unwrap_or(after_date.len());
            let time_tok = &after_date[..t_end];
            if let Some(hms) = extract_hms(time_tok) {
                return Some((hms, &after_date[t_end..]));
            }
        }
        (first, &s[end..])
    };
    let hms = extract_hms(inner)?;
    Some((hms, after_wrap))
}

fn is_iso_date_bytes(b: &[u8]) -> bool {
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn is_iso_date(tok: &str) -> bool {
    is_iso_date_bytes(tok.as_bytes())
}

/// Extract `HH:MM:SS` from a clock token or ISO8601 timestamp string.
fn extract_hms(s: &str) -> Option<String> {
    let s = s.trim();
    // Direct `HH:MM:SS` (with optional `.fff` / `Z` / offset).
    if is_hms_prefix(s) {
        return Some(s[..8].to_owned());
    }
    // ISO8601 `YYYY-MM-DD[T ]HH:MM:SS...`
    let b = s.as_bytes();
    if b.len() >= 19 && is_iso_date_bytes(&b[..10]) && matches!(b[10], b'T' | b't' | b' ') && is_hms_prefix(&s[11..]) {
        return Some(s[11..19].to_owned());
    }
    None
}

fn is_hms_prefix(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 8 {
        return false;
    }
    if !(b[2] == b':' && b[5] == b':' && b[0..2].iter().all(u8::is_ascii_digit) && b[3..5].iter().all(u8::is_ascii_digit) && b[6..8].iter().all(u8::is_ascii_digit)) {
        return false;
    }
    let h: u8 = s[0..2].parse().unwrap_or(99);
    let m: u8 = s[3..5].parse().unwrap_or(99);
    let sec: u8 = s[6..8].parse().unwrap_or(99);
    if h > 23 || m > 59 || sec > 60 {
        return false;
    }
    // Remainder after HH:MM:SS must be empty or valid fractional/timezone punctuation.
    let tail = &b[8..];
    tail.is_empty() || matches!(tail[0], b'.' | b',' | b'Z' | b'z' | b'+' | b'-')
}

/// Parse a leading severity token (`info`, `warn`, `error`, `[WARN]`, `ERROR:`, `level=warn`, etc.).
fn take_leading_level(s: &str) -> (LogLevel, bool, &str) {
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    let tok = &s[..end];
    let rest = &s[end..];

    // `level=warn` / `lvl=error`
    if let Some((k, v)) = tok.split_once('=')
        && matches!(k.to_ascii_lowercase().as_str(), "level" | "lvl" | "severity")
        && let Some(lvl) = parse_level_word(v)
    {
        return (lvl, true, rest);
    }

    // Strip optional surrounding `[...]` or trailing `:` (but NOT Rust's `error[E0308]:` — keep the
    // error code intact inside the message while still classifying as Error).
    let stripped = tok
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .or_else(|| tok.strip_suffix(':'))
        .unwrap_or(tok);

    // Only strip the leading token if there is message/fields following it (so a lone `"error"` line
    // doesn't lose its entire body).
    if !rest.trim().is_empty()
        && let Some(lvl) = parse_level_word(stripped)
    {
        return (lvl, true, rest);
    }

    (LogLevel::Info, false, s)
}

fn parse_level_word(word: &str) -> Option<LogLevel> {
    match word.to_ascii_lowercase().as_str() {
        "error" | "err" | "fatal" | "panic" | "crit" | "critical" | "emerg" | "alert" => Some(LogLevel::Error),
        "warn" | "warning" | "wrn" => Some(LogLevel::Warn),
        "info" | "inf" | "debug" | "dbg" | "trace" | "trc" | "notice" | "log" => Some(LogLevel::Info),
        _ => None,
    }
}

/// Fallback severity inference for unstructured command output (cargo, rustc, pytest, npm, bash):
/// `None` for a line that matches no pattern.
fn infer_level_from_message(message: &str, raw: &str) -> Option<LogLevel> {
    let low = raw.to_ascii_lowercase();
    let msg_low = message.to_ascii_lowercase();
    if msg_low.starts_with("error[")
        || msg_low.starts_with("error:")
        || msg_low.starts_with("fatal:")
        || msg_low.starts_with("panic")
        || msg_low.starts_with("thread '") && low.contains("panicked at")
        || low.contains("test result: failed")
        || raw.ends_with("... FAILED")
        || msg_low.starts_with("err!")
        || msg_low.starts_with("npm error")
        || msg_low.starts_with("traceback (most recent call last)")
    {
        return Some(LogLevel::Error);
    }
    if msg_low.starts_with("warning:")
        || msg_low.starts_with("warning[")
        || msg_low.starts_with("warn:")
        || msg_low.starts_with("npm warn")
    {
        return Some(LogLevel::Warn);
    }
    None
}

/// Parse a body already delimited with ` · ` (e.g. `render failed · component=PricingTable · timeout=5923ms`
/// or `cleanup · removed 26 stale sessions`).
fn parse_middot_body(body: &str) -> (String, Vec<LogField>) {
    let mut parts = body.split(" · ").map(str::trim).filter(|p| !p.is_empty());
    let mut message = String::new();
    let mut fields = Vec::new();

    if let Some(first) = parts.next() {
        if let Some((k, v)) = split_kv(first) {
            fields.push(LogField { key: k.to_owned(), value: unquote(v), kind: classify_value(&unquote(v)) });
        } else {
            message = first.to_owned();
        }
    }

    for seg in parts {
        if let Some((k, v)) = split_kv(seg) {
            let val = unquote(v);
            let kind = classify_value(&val);
            fields.push(LogField { key: k.to_owned(), value: val, kind });
        } else {
            let val = unquote(seg);
            let kind = classify_value(&val);
            fields.push(LogField { key: String::new(), value: val, kind });
        }
    }

    (message, fields)
}

/// Parse whitespace-separated text with trailing logfmt `key=value` pairs (supporting quoted
/// values like `props.items="must be an array"`).
///
/// Valid logfmt puts every `key=value` field at the end (or makes the whole line `key=value`).
/// When any bare non-`key=value` token follows a `key=value` token (for example `RUST_LOG=debug
/// cargo test`, `cmd=cargo test -p loom-app`, or prose containing `a=b`), the line is plain
/// command output and stays verbatim as the message without inserting ` · ` separators.
fn parse_logfmt_body(body: &str, has_prefix: bool) -> (String, Vec<LogField>) {
    let tokens = split_logfmt_tokens(body);
    let Some(first_kv) = tokens.iter().position(|t| split_kv(t).is_some()) else {
        return (body.to_owned(), Vec::new());
    };
    let tail = &tokens[first_kv..];
    if !tail.iter().all(|t| split_kv(t).is_some()) {
        return (body.to_owned(), Vec::new());
    }
    // Without a leading timestamp or level, a single trailing `key=value` after plain words (such
    // as `export PATH=/usr/local/bin`) is usually shell output, not structured logfmt.
    if !has_prefix && first_kv > 0 && tail.len() < 2 {
        return (body.to_owned(), Vec::new());
    }

    let message = tokens[..first_kv].join(" ");
    let fields = tail
        .iter()
        .filter_map(|t| split_kv(t))
        .map(|(k, v)| {
            let val = unquote(v);
            let kind = classify_value(&val);
            LogField { key: k.to_owned(), value: val, kind }
        })
        .collect();

    (message, fields)
}

/// Split by ASCII whitespace while keeping quoted segments (`key="a b c"`) together.
fn split_logfmt_tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        let mut quote: Option<u8> = None;
        while i < bytes.len() {
            let b = bytes[i];
            if let Some(q) = quote {
                if b == b'\\' && i + 1 < bytes.len() && bytes[i + 1].is_ascii() {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
                i += 1;
            } else if b.is_ascii_whitespace() {
                break;
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
                i += 1;
            } else {
                i += 1;
            }
        }
        out.push(&s[start..i]);
    }
    out
}

/// Split `key=value` if `key` is a valid logfmt identifier (`[A-Za-z_][A-Za-z0-9_.-]*`) and `value`
/// is non-empty and not an equality comparison (`==`).
fn split_kv(tok: &str) -> Option<(&str, &str)> {
    let eq = tok.find('=')?;
    let k = &tok[..eq];
    let v = &tok[eq + 1..];
    if k.is_empty() || v.is_empty() || v.starts_with('=') {
        return None;
    }
    let kb = k.as_bytes();
    if !(kb[0].is_ascii_alphabetic() || kb[0] == b'_') {
        return None;
    }
    if !kb.iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')) {
        return None;
    }
    Some((k, v))
}

fn unquote(v: &str) -> String {
    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
        v[1..v.len() - 1].replace("\\\"", "\"").replace("\\'", "'")
    } else {
        v.to_owned()
    }
}

/// Classify a structured field value for Value Inks coloring.
pub fn classify_value(val: &str) -> ValueKind {
    let v = val.trim();
    if v.is_empty() {
        return ValueKind::Plain;
    }
    if is_path_or_route(v) {
        return ValueKind::Path;
    }
    if is_numeric_or_measure(v) {
        return ValueKind::Num;
    }
    ValueKind::Str
}

fn is_path_or_route(v: &str) -> bool {
    if v.contains(char::is_whitespace) {
        return false;
    }
    if v.starts_with('/')
        || v.starts_with("./")
        || v.starts_with("../")
        || v.starts_with("~/")
        || v.starts_with("http://")
        || v.starts_with("https://")
        || v.starts_with("ws://")
        || v.starts_with("wss://")
    {
        return v.len() > 1;
    }
    // Relative file path like `crates/loom-app/src/theme.rs` or `src/main.rs:42` (not numeric ratios like `81/100`).
    if v.contains('/')
        && !is_ratio(v)
        && let Some((head, tail)) = v.rsplit_once('/')
        && !head.is_empty()
        && !tail.is_empty()
        && tail.contains('.')
        && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b':'))
    {
        return true;
    }
    false
}

fn is_ratio(v: &str) -> bool {
    let Some((a, b)) = v.split_once('/') else { return false };
    is_plain_number(a) && is_plain_number(b)
}

fn is_plain_number(s: &str) -> bool {
    let s = s.strip_prefix('-').or_else(|| s.strip_prefix('+')).unwrap_or(s);
    if s.is_empty() {
        return false;
    }
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let mut seen_dot = false;
    let mut seen_digit = false;
    for b in s.bytes() {
        if b.is_ascii_digit() {
            seen_digit = true;
        } else if b == b'.' && !seen_dot {
            seen_dot = true;
        } else {
            return false;
        }
    }
    seen_digit
}

fn is_numeric_or_measure(v: &str) -> bool {
    if is_plain_number(v) || is_ratio(v) {
        return true;
    }
    // Split leading numeric part from unit suffix (e.g. `5923ms`, `1.8s`, `184kb`, `99.5%`).
    let num_end = v
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && (c == '-' || c == '+'))))
        .map(|(i, _)| i)
        .unwrap_or(v.len());
    if num_end == 0 || num_end == v.len() {
        return false;
    }
    let (num, unit) = (&v[..num_end], &v[num_end..]);
    if !is_plain_number(num) {
        return false;
    }
    matches!(
        unit.to_ascii_lowercase().as_str(),
        "ns" | "us" | "µs" | "ms" | "s" | "m" | "h" | "d" | "b" | "kb" | "mb" | "gb" | "tb" | "kib" | "mib" | "gib" | "%" | "fps" | "hz" | "rps" | "rpm" | "x"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Columns = Columns { timestamp: true, level: true };

    const REFERENCE_14: &str = "\
18:23:02 info cleanup · removed 26 stale sessions
18:23:03 error render failed · component=PricingTable · timeout=5923ms
18:23:04 info job queued · job=2815 · queue=default
18:23:05 info cache hit · entry=preview-590 · age=42ms
18:23:06 warn rate limit warning · rpm=81/100 · route=/api/render
18:23:07 info socket connected · client=canvas-02 · ping=12ms
18:23:08 info webhook delivered · status=200 · duration=142ms
18:23:09 error invariant failed · props.items=must be an array
18:23:10 warn slow query · duration=812ms · table=components
18:23:11 info agent run finished · steps=6 · duration=1.8s
18:23:12 info build finished · duration=3.2s · bundle=184kb
18:23:13 warn retry scheduled · attempt=2 · delay=500ms
18:23:14 info cleanup · removed 26 stale sessions
18:23:15 error render failed · component=PricingTable · timeout=5923ms";

    #[test]
    fn parses_all_14_reference_lines_with_exact_counts_and_value_kinds() {
        let s = LogStream::from_text(REFERENCE_14);
        assert_eq!(s.len(), 14);
        assert_eq!(s.counts(), LogCounts { all: 14, info: 8, warn: 3, error: 3 });
        assert!(s.has_timestamps());

        let lines: Vec<&LogLine> = s.lines().iter().collect();
        // Line 1: middot detail note without key
        assert_eq!(lines[0].timestamp.as_deref(), Some("18:23:02"));
        assert_eq!(lines[0].level, LogLevel::Info);
        assert_eq!(lines[0].message, "cleanup");
        assert_eq!(lines[0].fields, vec![LogField { key: "".into(), value: "removed 26 stale sessions".into(), kind: ValueKind::Str }]);

        // Line 2: error with Str and Duration(Num)
        assert_eq!(lines[1].level, LogLevel::Error);
        assert_eq!(lines[1].message, "render failed");
        assert_eq!(lines[1].fields[0], LogField { key: "component".into(), value: "PricingTable".into(), kind: ValueKind::Str });
        assert_eq!(lines[1].fields[1], LogField { key: "timeout".into(), value: "5923ms".into(), kind: ValueKind::Num });

        // Line 5: warn with ratio (Num) and route (Path)
        assert_eq!(lines[4].level, LogLevel::Warn);
        assert_eq!(lines[4].message, "rate limit warning");
        assert_eq!(lines[4].fields[0], LogField { key: "rpm".into(), value: "81/100".into(), kind: ValueKind::Num });
        assert_eq!(lines[4].fields[1], LogField { key: "route".into(), value: "/api/render".into(), kind: ValueKind::Path });

        // Line 8: dotted key with multi-word string value
        assert_eq!(lines[7].level, LogLevel::Error);
        assert_eq!(lines[7].message, "invariant failed");
        assert_eq!(lines[7].fields[0], LogField { key: "props.items".into(), value: "must be an array".into(), kind: ValueKind::Str });

        // Line 11: duration in seconds + bundle in kb
        assert_eq!(lines[10].fields[0].kind, ValueKind::Num);
        assert_eq!(lines[10].fields[1].kind, ValueKind::Num);
    }

    #[test]
    fn parses_jsonl_and_logfmt_and_plain_compiler_lines() {
        let json = parse_line(1, r#"{"ts":"2026-12-04T18:23:06.123Z","level":"warn","msg":"rate limit","rpm":"81/100","route":"/api/render"}"#);
        assert_eq!(json.timestamp.as_deref(), Some("18:23:06"));
        assert_eq!(json.level, LogLevel::Warn);
        assert_eq!(json.message, "rate limit");
        assert!(json.fields.contains(&LogField { key: "route".into(), value: "/api/render".into(), kind: ValueKind::Path }));
        assert!(json.fields.contains(&LogField { key: "rpm".into(), value: "81/100".into(), kind: ValueKind::Num }));

        let logfmt = parse_line(2, r#"2026-12-04T18:23:09Z ERROR invariant failed props.items="must be an array" code=500"#);
        assert_eq!(logfmt.timestamp.as_deref(), Some("18:23:09"));
        assert_eq!(logfmt.level, LogLevel::Error);
        assert_eq!(logfmt.message, "invariant failed");
        assert_eq!(logfmt.fields[0], LogField { key: "props.items".into(), value: "must be an array".into(), kind: ValueKind::Str });
        assert_eq!(logfmt.fields[1], LogField { key: "code".into(), value: "500".into(), kind: ValueKind::Num });

        let rustc_err = parse_line(3, "\x1b[1;31merror[E0308]\x1b[0m: mismatched types");
        assert_eq!(rustc_err.level, LogLevel::Error);
        assert_eq!(rustc_err.message, "error[E0308]: mismatched types");
        assert_eq!(rustc_err.timestamp, None);

        let rustc_warn = parse_line(4, "\x1b[33mwarning:\x1b[0m unused variable `x`");
        assert_eq!(rustc_warn.level, LogLevel::Warn);
        assert_eq!(rustc_warn.message, "unused variable `x`");
    }

    #[test]
    fn ring_buffer_evicts_and_tracks_pause_buffer_accurately() {
        let mut s = LogStream::new(4);
        s.push_line("18:23:01 info one");
        s.push_line("18:23:02 warn two");
        let paused_at = s.latest_seq();
        assert_eq!(paused_at, 2);

        s.push_line("18:23:03 error three");
        s.push_line("18:23:04 info four");
        assert_eq!(s.buffered_since(paused_at, LogFilter::All), 2);
        assert_eq!(s.buffered_since(paused_at, LogFilter::Error), 1);
        let seqs = |s: &LogStream| s.visible_lines(LogFilter::All, Some(paused_at)).iter().map(|l| l.seq).collect::<Vec<_>>();
        assert_eq!(seqs(&s), vec![1, 2]);
        assert_eq!(s.counts_up_to(Some(paused_at)), LogCounts { all: 2, info: 1, warn: 1, error: 0 });

        // Pushing a 5th line evicts seq 1 (`info one`).
        s.push_line("18:23:05 warn five");
        assert_eq!(s.len(), 4);
        assert_eq!(s.counts(), LogCounts { all: 4, info: 1, warn: 2, error: 1 });
        assert_eq!(seqs(&s), vec![2]); // only seq 2 remains <= 2
        assert_eq!(s.buffered_since(paused_at, LogFilter::All), 3);
    }

    #[test]
    fn layout_spans_are_ordered_non_overlapping_and_valid_utf8() {
        let s = LogStream::from_text(REFERENCE_14);
        for line in s.lines() {
            let (text, spans) = line.layout_spans(ALL);
            let mut prev_end = 0;
            for sp in &spans {
                assert!(sp.start <= sp.end && sp.end <= text.len(), "out of bounds: {sp:?} in {text:?}");
                assert!(sp.start >= prev_end, "overlapping spans: {sp:?} after {prev_end}");
                assert!(text.is_char_boundary(sp.start) && text.is_char_boundary(sp.end));
                prev_end = sp.end;
            }
        }
        let line = &s.lines()[4]; // warn rate limit warning · rpm=81/100 · route=/api/render
        let (text, spans) = line.layout_spans(ALL);
        assert_eq!(text, "18:23:06  warn   rate limit warning · rpm=81/100 · route=/api/render");
        assert_eq!(spans[0].role, SpanRole::Timestamp);
        assert_eq!(&text[spans[0].start..spans[0].end], "18:23:06");
        assert_eq!(spans[1].role, SpanRole::Level(LogLevel::Warn));
        assert_eq!(&text[spans[1].start..spans[1].end], "warn ");
        assert_eq!(spans[2].role, SpanRole::Message);
        assert_eq!(&text[spans[2].start..spans[2].end], "rate limit warning");
        assert_eq!(spans.last().unwrap().role, SpanRole::Value(ValueKind::Path));
        assert_eq!(&text[spans.last().unwrap().start..spans.last().unwrap().end], "/api/render");
    }

    #[test]
    fn plain_lines_claim_no_level() {
        let s = LogStream::from_text("Compiling loom-core v0.5.0\nFinished `dev` profile in 4.2s\n");
        assert!(!s.has_levels(), "plain output has no level column");
        let line = &s.lines()[0];
        assert_eq!((line.level, line.classified), (LogLevel::Info, false));
        let (text, spans) = line.layout_spans(Columns { timestamp: false, level: s.has_levels() });
        assert_eq!(text, "Compiling loom-core v0.5.0");
        assert!(spans.iter().all(|sp| !matches!(sp.role, SpanRole::Level(_))));

        // Beside a classified line, a plain one keeps the column blank so the messages align.
        let mixed = LogStream::from_text("plain words\nwarning: unused variable `x`\n");
        assert!(mixed.has_levels());
        let (plain, plain_spans) = mixed.lines()[0].layout_spans(Columns { timestamp: false, level: true });
        let (warn, _) = mixed.lines()[1].layout_spans(Columns { timestamp: false, level: true });
        assert_eq!(plain, "       plain words");
        assert!(plain_spans.iter().all(|sp| !matches!(sp.role, SpanRole::Level(_))));
        assert_eq!(warn, "warn   unused variable `x`");
        assert!(mixed.lines()[1].classified);

        // An explicit `info` word and a JSON level are classified.
        assert!(parse_line(1, "18:23:02 info job queued").classified);
        assert!(parse_line(2, r#"{"level":"info","msg":"ok"}"#).classified);
        assert!(!parse_line(3, r#"{"msg":"ok"}"#).classified);
    }

    #[test]
    fn the_exit_code_line_is_not_a_row() {
        assert_eq!(exit_code_line("Command exited with code 1"), Some(1));
        assert_eq!(exit_code_line("  Command exited with code 127 "), Some(127));
        assert_eq!(exit_code_line("Command exited with code"), None);
        assert_eq!(exit_code_line("echo Command exited with code 1"), None);

        let s = LogStream::from_text("ls: /nope: No such file or directory\n\nCommand exited with code 1");
        assert_eq!(s.len(), 1, "only the real output is a row");
        assert_eq!(s.counts(), LogCounts { all: 1, info: 1, warn: 0, error: 0 });
        assert_eq!(s.exit_code(), Some(1));
        assert_eq!(s.latest_seq(), 1);

        let ok = LogStream::from_text("done\n");
        assert_eq!(ok.exit_code(), None);
        // ANSI colour around it still matches.
        let mut c = LogStream::default();
        c.push_line("\x1b[31mCommand exited with code 2\x1b[0m");
        assert_eq!((c.exit_code(), c.len()), (Some(2), 0));
    }

    #[test]
    fn clip_tail_snaps_to_line_boundary() {
        let text = "line1\nline2\nline3\nline4";
        assert_eq!(clip_tail(text, 100), text);
        assert_eq!(clip_tail(text, 14), "line3\nline4");
        assert_eq!(clip_tail("abcdef", 3), "def");
    }

    #[test]
    fn command_tool_detection_and_ansi_stripping() {
        assert!(is_command_tool("Bash"));
        assert!(is_command_tool("bash"));
        assert!(is_command_tool("shell"));
        assert!(!is_command_tool("Read"));
        assert_eq!(strip_ansi("\x1b[32mhello\x1b[0m\r\nworld"), "hello\nworld");
        assert_eq!(strip_ansi("\x1b]0;title\x07clean"), "clean");
        // Bare ESC before a multi-byte UTF-8 character (e.g. lossy-decoded binary output) must not
        // split the character and panic on a non-char boundary.
        assert_eq!(strip_ansi("acp\u{FFFD}\x03\x1b\u{FFFD}\u{FFFD}+"), "acp\u{FFFD}\x03\u{FFFD}\u{FFFD}+");
        assert_eq!(strip_ansi("pre\x1b…post"), "pre…post");
        assert_eq!(strip_ansi("a\x1b🚀b\x1b"), "a🚀b");
        assert_eq!(strip_ansi("x\x1b7y"), "xy");
        // Non-ASCII strings >= 19 bytes where byte 10 falls inside a UTF-8 char must not panic in
        // ISO8601 timestamp parsing or quoted logfmt tokenizing.
        let parsed = parse_line(1, "══════════════ msg=\"a\\🚀\"");
        assert!(parsed.timestamp.is_none());
        assert_eq!(test_counts("acp\u{FFFD}\x03\x1b\u{FFFD}\u{FFFD}+\ntest result: ok. 12 passed; 0 failed; 0 ignored"), Some(TestCounts { passed: 12, failed: 0 }));
    }

    #[test]
    fn agent_cli_line_output_and_plain_kv_lines_stay_verbatim_without_middots() {
        // Exact lines emitted by `./bin/agent-cli test -v` that previously got scrambled into
        // `result: · line=test · ok. · 13 · passed; · ...`.
        let summary = "line=test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 354 filtered out; finished in 0.00s";
        let parsed = parse_line(1, summary);
        assert_eq!(parsed.message, summary);
        assert!(parsed.fields.is_empty());
        assert_eq!(parsed.layout_spans(Columns::default()).0, summary);
        assert!(!parsed.classified);

        let test_ok = "line=test checks::tests::pr_section_renders_states_and_evidence_and_is_none_when_empty ... ok";
        let parsed = parse_line(2, test_ok);
        assert_eq!(parsed.message, test_ok);
        assert!(parsed.fields.is_empty());
        assert_eq!(parsed.layout_spans(Columns::default()).0, test_ok);

        // Failed test output wrapped in `line=` keeps its verbatim text and still classifies as Error.
        let test_fail = "line=test checks::tests::foo ... FAILED";
        let parsed = parse_line(3, test_fail);
        assert_eq!(parsed.message, test_fail);
        assert!(parsed.fields.is_empty());
        assert_eq!((parsed.level, parsed.classified), (LogLevel::Error, true));

        let result_fail = "line=test result: FAILED. 12 passed; 1 failed; 0 ignored";
        let parsed = parse_line(4, result_fail);
        assert_eq!(parsed.message, result_fail);
        assert!(parsed.fields.is_empty());
        assert_eq!((parsed.level, parsed.classified), (LogLevel::Error, true));

        // Indented compiler output, single-word `line=ok`, and `line=` wrapping kv-like tokens stay verbatim.
        for raw in [
            "line=   Compiling serde v1.0.229",
            "line=ok",
            "line=FOO=1 BAR=2",
            "cmd=cargo test -p loom-app --lib",
            "check=verify ok=False detail=exit 1",
            "RUST_LOG=debug cargo test --lib",
            "export PATH=/usr/local/bin",
        ] {
            let p = parse_line(5, raw);
            assert_eq!(p.message, raw, "plain command line stays verbatim: {raw:?}");
            assert!(p.fields.is_empty(), "plain command line gets no logfmt fields: {raw:?}");
            assert!(!p.layout_spans(Columns::default()).0.contains(" · "), "no middots inserted: {raw:?}");
        }

        // Inline `a=b` in an error message is not split into middot tokens.
        let err_inline = parse_line(6, "error: expected a=b in expression");
        assert_eq!(err_inline.level, LogLevel::Error);
        assert_eq!(err_inline.message, "expected a=b in expression");
        assert!(err_inline.fields.is_empty());

        // Real logfmt lines still parse their structured fields cleanly.
        let pure = parse_line(7, "component=PricingTable timeout=5923ms");
        assert_eq!(pure.message, "");
        assert_eq!(pure.fields.len(), 2);
        assert_eq!(pure.layout_spans(Columns::default()).0, "component=PricingTable · timeout=5923ms");

        let trailing = parse_line(8, "request finished status=200 duration=142ms");
        assert_eq!(trailing.message, "request finished");
        assert_eq!(trailing.fields.len(), 2);
        assert_eq!(trailing.layout_spans(Columns::default()).0, "request finished · status=200 · duration=142ms");

        let prefixed = parse_line(9, "18:23:03 error panic file=main.rs line=42");
        assert_eq!(prefixed.timestamp.as_deref(), Some("18:23:03"));
        assert_eq!(prefixed.level, LogLevel::Error);
        assert_eq!(prefixed.message, "panic");
        assert_eq!(prefixed.fields.len(), 2);
        assert_eq!(prefixed.fields[1], LogField { key: "line".into(), value: "42".into(), kind: ValueKind::Num });
    }

    #[test]
    fn test_counts_read_runner_summaries() {
        let tc = |passed, failed| Some(TestCounts { passed, failed });
        // Cargo: every test binary's summary is summed; an empty doc-test run adds nothing.
        let cargo = "running 9 tests\ntest a ... ok\ntest result: FAILED. 8 passed; 4 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.02s\n\n   Doc-tests x\ntest result: ok. 0 passed; 0 failed; 0 ignored\n";
        assert_eq!(test_counts(cargo), tc(8, 4));
        assert_eq!(test_counts("test result: ok. 12 passed; 0 failed\ntest result: ok. 3 passed; 0 failed"), tc(15, 0));
        assert_eq!(test_counts("\x1b[31mtest result: \x1b[0mFAILED. 1 passed; 2 failed"), tc(1, 2));
        // pytest, jest and vitest summaries; errors count as failures.
        assert_eq!(test_counts("..F\n========= 4 failed, 8 passed, 1 error in 0.31s ========="), tc(8, 5));
        assert_eq!(test_counts("Test Suites: 1 failed, 2 passed, 3 total\nTests:       4 failed, 8 passed, 12 total"), tc(8, 4));
        assert_eq!(test_counts(" Test Files  1 failed | 3 passed (4)\n      Tests  2 failed | 30 passed (32)"), tc(30, 2));
        // No summary, or a summary that counts nothing.
        assert_eq!(test_counts("Compiling loom-core\nerror[E0425]: cannot find value `x`"), None);
        assert_eq!(test_counts("test result: ok. 0 passed; 0 failed; 0 ignored"), None);
        assert_eq!(test_counts("all 3 checks passed"), None, "prose is not a summary");
    }
}
