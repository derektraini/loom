//! Process + protocol layer: spawns the user's own signed-in `pi` CLI and turns its
//! wire formats into [`AgentEvent`]s. No Rune dependency, no async runtime: `std::process`, one
//! reader thread per pipe.
//!
//! "Local" here (amendment A6): the app, its data, sessions and coordination live on this Mac;
//! inference goes through the user's own signed-in CLI. The engine holds no tokens and passes
//! the user's HOME and auth environment through untouched.

pub mod event;
pub mod jsonl;
pub mod proc;
pub mod resolve;
pub mod archive;
pub mod pi;
pub mod testing;

use std::path::PathBuf;

pub use event::{AgentEvent, Block, Decision, Delivery, DENIED, Effort, EndReason, Sent, SessionStart, TurnUsage};

/// Result of probing a provider's executable.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Probe {
    pub provider: String,
    /// Absolute path the engine will spawn, when found.
    pub path: Option<PathBuf>,
    /// How the path was found: `env`, `config`, `path`, `login-shell`, `prefix:<dir>`.
    pub source: String,
    pub version: Option<String>,
    pub signed_in: Option<bool>,
    /// Human-readable problems (`not found`, `too old`, `not signed in`, ...). Empty = usable.
    pub problems: Vec<String>,
    /// Model ids the provider offers, as `provider/id` (pi only; empty when unknown).
    #[serde(default)]
    pub models: Vec<String>,
    /// Supported thinking levels per model id (`provider/id` → levels in Pi's order, e.g.
    /// `["low","medium","high","xhigh"]` or `["off"]`). Empty when unknown.
    #[serde(default)]
    pub model_thinking: std::collections::BTreeMap<String, Vec<String>>,
}

impl Probe {
    pub fn usable(&self) -> bool {
        self.path.is_some() && self.problems.is_empty()
    }
}

/// A one-shot, stateless turn (the coordinator's shape).
#[derive(Clone, Debug, Default)]
pub struct Oneshot {
    pub cwd: PathBuf,
    pub prompt: String,
    pub system_prompt_file: Option<PathBuf>,
    /// JSON schema text for structured output, when the provider supports it.
    pub json_schema: Option<String>,
    pub model: String,
    pub effort: Option<Effort>,
    /// Tool allowlist, e.g. `["Read","Glob","Grep"]`; empty = no tools.
    pub tools: Vec<String>,
    /// Optional cap on read-only tool-use turns (enforced by `loom-coordinator.mjs` when set).
    pub max_tool_turns: Option<u32>,
    pub env: Vec<(String, String)>,
    pub max_budget_usd: Option<f64>,
    pub timeout_secs: u64,
}

/// A long-lived, resumable worker session (a thread's shape).
#[derive(Clone, Debug, Default)]
pub struct SessionSpec {
    pub start: SessionStart,
    pub cwd: PathBuf,
    pub model: String,
    pub effort: Option<Effort>,
    /// Appended to the provider's system prompt.
    pub brief_file: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    /// Display name for the provider's own session list.
    pub name: String,
    pub max_budget_usd: Option<f64>,
    /// Archive every raw stdout line from the CLI to this file (rotated at a size cap).
    pub raw_log: Option<PathBuf>,
}

/// Receives every event of one run, from the reader thread. Must not block for long.
pub type EventSink = Box<dyn FnMut(AgentEvent) + Send + 'static>;

/// Outcome of a completed one-shot.
#[derive(Clone, Debug)]
pub struct TurnEnd {
    pub reason: EndReason,
    pub final_text: String,
    pub structured: Option<serde_json::Value>,
    pub usage: TurnUsage,
    pub exit_code: Option<i32>,
}

/// A handle to a running one-shot so it can be cancelled from another thread.
pub trait Cancel: Send + Sync {
    fn cancel(&self);
}

pub trait Provider: Send + Sync {
    /// `"pi"`.
    fn id(&self) -> &'static str;
    fn probe(&self) -> Probe;
    /// Run one stateless turn to completion, streaming events to `sink`. Blocks the caller.
    /// `on_spawn` receives a cancel handle as soon as the process exists.
    fn oneshot(&self, spec: &Oneshot, sink: &mut dyn FnMut(AgentEvent), on_spawn: &mut dyn FnMut(std::sync::Arc<dyn Cancel>)) -> anyhow::Result<TurnEnd>;
    /// Spawn a long-lived session. Events (ending with `Exited`) arrive on the sink from a reader thread.
    fn open(&self, spec: &SessionSpec, sink: EventSink) -> anyhow::Result<Box<dyn Session>>;
}

pub trait Session: Send {
    fn send(&mut self, text: &str, mode: Delivery) -> anyhow::Result<Sent>;
    fn answer_permission(&mut self, req: &str, decision: Decision) -> anyhow::Result<()>;
    fn interrupt(&mut self) -> anyhow::Result<()>;
    /// Close stdin, wait up to 5 s, then SIGTERM the process group, 2 s, SIGKILL.
    fn close(&mut self);
    /// Process-group id of the child (== its pid; every child leads its own group).
    fn pgid(&self) -> i32;
    fn is_alive(&mut self) -> bool;
    /// Switch the live session's model in place (`provider/id` or Loom alias), preserving history.
    /// Returns `Err` when the provider does not support live model switching.
    fn set_model(&mut self, _model: &str) -> anyhow::Result<()> {
        anyhow::bail!("live model switching is not supported by this provider")
    }
    /// Switch the live session's reasoning/thinking level in place.
    fn set_thinking_level(&mut self, _level: Effort) -> anyhow::Result<()> {
        anyhow::bail!("live thinking-level switching is not supported by this provider")
    }
}

/// Build the provider for an id using resolution rules in [`resolve`].
pub fn provider(id: &str) -> Option<Box<dyn Provider>> {
    match id {
        "pi" => Some(Box::new(pi::Pi::resolve())),
        _ => None,
    }
}

/// The providers Loom can run, in the order pickers show them.
pub const PROVIDERS: [&str; 1] = ["pi"];

/// A clean name for a model id (`anthropic/claude-opus-5-5` → `Claude Opus 5.5`).
pub fn model_display(_provider: &str, model: &str) -> String {
    pi::model_display(model)
}

/// Display names for a list of model ids, in the same order, all different.
pub fn model_labels(_provider: &str, models: &[String]) -> Vec<String> {
    pi::model_labels(models)
}
