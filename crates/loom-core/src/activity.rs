//! What a running thread is doing right now, in plain words, for the activity strip.
//!
//! The hub owns the truth: every agent event updates the thread's current action and the time
//! the last event arrived, and the ticker hands the UI a small list whenever it changes. The
//! words always name the real tool event ("running cargo test", "editing src/main.rs"); there is
//! no generic filler, so a long wait still says what is being waited on.

use crate::model::clip;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One thread with a turn in flight.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadActivity {
    pub tid: String,
    /// The current action as a lower-case phrase that reads after the thread's title.
    pub action: String,
    /// Unix seconds the action became current (for "Still working: …" past ten seconds).
    pub action_since: i64,
    /// Unix seconds the turn started.
    pub turn_started: i64,
    /// Unix seconds of the last event from the worker, of any kind. Coarse: the hub refreshes it
    /// about every five seconds while events flow, which is enough to name a stall in minutes.
    pub last_event: i64,
    /// Messages waiting for the current turn to end (the composer's queue mode).
    #[serde(default)]
    pub queued: usize,
}

pub const STARTING: &str = "starting";
pub const THINKING: &str = "thinking";
pub const WRITING: &str = "writing a reply";

/// The last two components of a path: enough to recognise a file without its whole worktree.
pub fn short_path(path: &str) -> String {
    let parts: Vec<&str> = path.trim_end_matches('/').rsplit('/').filter(|p| !p.is_empty()).take(2).collect();
    match parts.as_slice() {
        [] => path.to_owned(),
        [one] => (*one).to_owned(),
        [file, dir] => format!("{dir}/{file}"),
        _ => unreachable!(),
    }
}

/// A tool call as a phrase: "running cargo test", "editing src/main.rs".
pub fn tool_phrase(name: &str, input: &Value) -> String {
    let pick = |k: &str| input.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let line = |s: &str| clip(s.lines().next().unwrap_or("").trim(), 48);
    match name {
        "Bash" => pick("command").map(|c| format!("running {}", line(c))).unwrap_or_else(|| "running a command".into()),
        "Read" => pick("file_path").map(|p| format!("reading {}", short_path(p))).unwrap_or_else(|| "reading a file".into()),
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => pick("file_path").or(pick("notebook_path")).map(|p| format!("editing {}", short_path(p))).unwrap_or_else(|| "editing a file".into()),
        "Glob" | "Grep" => pick("pattern").map(|p| format!("searching for {}", line(p))).unwrap_or_else(|| "searching the files".into()),
        "WebFetch" => pick("url").map(|u| format!("fetching {}", line(u.trim_start_matches("https://").trim_start_matches("http://")))).unwrap_or_else(|| "fetching a page".into()),
        "WebSearch" => pick("query").map(|q| format!("searching the web for {}", line(q))).unwrap_or_else(|| "searching the web".into()),
        "Task" | "Agent" => pick("description").map(|d| format!("delegating: {}", line(d))).unwrap_or_else(|| "delegating a subtask".into()),
        "TodoWrite" => "updating its task list".into(),
        other => format!("using {other}"),
    }
}

pub fn permission_phrase(tool: &str) -> String {
    format!("waiting for permission to use {tool}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_events_become_specific_phrases() {
        assert_eq!(tool_phrase("Bash", &json!({"command": "cargo test\n--all"})), "running cargo test");
        assert_eq!(tool_phrase("Edit", &json!({"file_path": "/Users/x/wt/src/main.rs"})), "editing src/main.rs");
        assert_eq!(tool_phrase("Read", &json!({"file_path": "README.md"})), "reading README.md");
        assert_eq!(tool_phrase("Grep", &json!({"pattern": "fn main"})), "searching for fn main");
        assert_eq!(tool_phrase("WebFetch", &json!({"url": "https://example.com/a"})), "fetching example.com/a");
        assert_eq!(tool_phrase("Custom", &json!({})), "using Custom");
        assert_eq!(tool_phrase("Bash", &json!({})), "running a command");
        assert!(tool_phrase("Bash", &json!({"command": "x".repeat(400)})).chars().count() <= 8 + 48);
    }

    #[test]
    fn paths_are_shortened_to_two_components() {
        assert_eq!(short_path("/a/b/c/d.rs"), "c/d.rs");
        assert_eq!(short_path("d.rs"), "d.rs");
        assert_eq!(short_path("/d.rs"), "d.rs");
        assert_eq!(short_path("dir/"), "dir");
    }
}
