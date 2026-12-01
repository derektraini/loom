//! Process + protocol layer: spawns the user's own signed-in `claude`, `pi`, and `codex` CLIs and turns their
//! wire formats into [`AgentEvent`]s. No Rune dependency, no async runtime: `std::process`, one
//! reader thread per pipe.
//!
//! "Local" here (amendment A6): the app, its data, sessions and coordination live on this Mac;
//! inference goes through the user's own signed-in CLI. The engine holds no tokens and passes
//! the user's HOME and auth environment through untouched.

mod codex_probe;
pub mod event;
pub mod jsonl;
pub mod proc;
pub mod resolve;
pub mod claude;
pub mod codex;
pub mod pi;
pub mod sessions;
pub mod testing;

use std::path::PathBuf;

pub use event::{AgentEvent, Block, Decision, Delivery, EndReason, TurnUsage};

/// What a provider can do; the UI and coordinator degrade on `false`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub structured_output: bool,
    pub permission_prompts: bool,
    pub steer_mid_turn: bool,
    pub efforts: &'static [&'static str],
    pub cost_reported: bool,
}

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
    /// Display label for the authentication method and plan, when reported by the CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Human-readable problems (`not found`, `too old`, `not signed in`, ...). Empty = usable.
    pub problems: Vec<String>,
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
    pub effort: String,
    /// Tool allowlist, e.g. `["Read","Glob","Grep"]`; empty = no tools.
    pub tools: Vec<String>,
    pub env: Vec<(String, String)>,
    pub max_budget_usd: Option<f64>,
    pub timeout_secs: u64,
}

/// A long-lived, resumable worker session (a thread's shape).
#[derive(Clone, Debug, Default)]
pub struct SessionSpec {
    /// The provider-native session id (a UUID for claude).
    pub native_id: String,
    /// `false` on the first spawn (`--session-id`), `true` afterwards (`--resume`).
    pub resume: bool,
    pub cwd: PathBuf,
    pub model: String,
    pub effort: String,
    pub permission_mode: String,
    /// Appended to the provider's system prompt.
    pub brief_file: Option<PathBuf>,
    pub add_dirs: Vec<PathBuf>,
    pub env: Vec<(String, String)>,
    /// Display name for the provider's own session list.
    pub name: String,
    pub max_budget_usd: Option<f64>,
    /// Continue the session stored in this record file instead of one found by `native_id`
    /// (pi resumes an imported session by file: `--session <file>`).
    pub session_file: Option<PathBuf>,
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
    /// The provider name, e.g. `"claude"`, `"pi"`, or `"codex"`.
    fn id(&self) -> &'static str;
    fn probe(&self) -> Probe;
    fn caps(&self) -> Caps;
    /// Run one stateless turn to completion, streaming events to `sink`. Blocks the caller.
    /// `on_spawn` receives a cancel handle as soon as the process exists.
    fn oneshot(&self, spec: &Oneshot, sink: &mut dyn FnMut(AgentEvent), on_spawn: &mut dyn FnMut(std::sync::Arc<dyn Cancel>)) -> anyhow::Result<TurnEnd>;
    /// Spawn a long-lived session. Events (ending with `Exited`) arrive on the sink from a reader thread.
    fn open(&self, spec: &SessionSpec, sink: EventSink) -> anyhow::Result<Box<dyn Session>>;
    /// The CLI's own session store (read-only for Loom), when it has one Loom can import from.
    fn session_store(&self) -> Option<sessions::SessionStore> {
        None
    }
}

pub trait Session: Send {
    /// Provider-issued ID learned while opening a session. Persist before the first send.
    fn native_id(&self) -> Option<&str> { None }
    fn send(&mut self, text: &str, mode: Delivery) -> anyhow::Result<()>;
    fn answer_permission(&mut self, req: &str, decision: Decision) -> anyhow::Result<()>;
    fn interrupt(&mut self) -> anyhow::Result<()>;
    /// Close stdin, wait up to 5 s, then SIGTERM the process group, 2 s, SIGKILL.
    fn close(&mut self);
    /// Process-group id of the child (== its pid; every child leads its own group).
    fn pgid(&self) -> i32;
    fn is_alive(&mut self) -> bool;
}

/// Build the provider for an id using resolution rules in [`resolve`].
pub fn provider(id: &str) -> Option<Box<dyn Provider>> {
    match id {
        "claude" => Some(Box::new(claude::Claude::resolve())),
        "codex" => Some(Box::new(codex::Codex::resolve())),
        "pi" => Some(Box::new(pi::Pi::resolve())),
        _ => None,
    }
}
