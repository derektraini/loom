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
    MaxTurns,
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
    /// Partial JSON of a structured-output (`--json-schema`) answer as it streams.
    StructuredDelta { partial_json: String },
    /// Authoritative full assistant message; replaces any streamed deltas for the same message.
    Message { blocks: Vec<Block> },
    ToolStarted { id: String, name: String, input: Value },
    ToolFinished { id: String, is_error: bool, excerpt: String },
    PermissionRequested {
        req: String,
        tool: String,
        input: Value,
        description: String,
        /// The provider's suggested "allow for the rest of this session" rule, passed back verbatim.
        session_rule: Option<Value>,
    },
    /// The provider auto-denied a tool call (no prompt channel, or a deny rule).
    PermissionDenied { tool: String, detail: String },
    Usage(TurnUsage),
    RateLimit {
        status: String,
        resets_at: Option<i64>,
        five_hour: Option<f32>,
        seven_day: Option<f32>,
        /// When each window resets (unix seconds), when the provider says so per window.
        #[serde(default)]
        five_hour_resets_at: Option<i64>,
        #[serde(default)]
        seven_day_resets_at: Option<i64>,
    },
    TurnEnded { reason: EndReason, final_text: String, structured: Option<Value> },
    /// The provider took a message we sent off its input queue. `mid_turn` means it was folded
    /// into the turn already running (a steer), so no separate turn will follow for it.
    MessageTaken { mid_turn: bool },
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    AllowOnce,
    /// Allow and install the provider's session rule (`PermissionRequested::session_rule`).
    AllowSession { rule: Option<Value> },
    Deny { message: String },
    /// Answer an `AskUserQuestion` request: allow it with the original input plus `answers`, an
    /// object mapping each question's text to the chosen label(s) or the user's own words
    /// (shape captured from 2.1.326, `fixtures/claude/*-s7-askuserquestion.stdin.jsonl`).
    Answer { answers: Value },
}
