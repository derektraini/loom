//! The coordinator's structured reply: `say` first (so it streams), then a flat list of actions the
//! app validates and executes. The model returns data; it never runs anything itself.

use crate::model::{MAX_ACTIONS_PER_TURN, Suggestion};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    StartThread {
        title: String,
        prompt: String,
        #[serde(default)]
        repo: Option<String>,
        #[serde(default)]
        base: Option<String>,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
    },
    SendToThread {
        thread: String,
        message: String,
    },
    SuggestThreads {
        items: Vec<Suggestion>,
    },
    Remember {
        #[serde(default)]
        file: Option<String>,
        title: String,
        #[serde(default)]
        hook: Option<String>,
        content: String,
        #[serde(default)]
        kind: Option<String>,
    },
    Forget {
        #[serde(default)]
        file: Option<String>,
        title: String,
    },
    SetThreadState {
        thread: String,
        state: String,
        #[serde(default)]
        reason: Option<String>,
    },
    StopThread {
        thread: String,
    },
    ReadThread {
        thread: String,
    },
    ProposeInstructions {
        content: String,
    },
    Schedule {
        title: String,
        prompt: String,
        cron: String,
    },
    /// An enforced coordination preference: `max_parallel_threads` or `require_go_ahead`.
    SetSetting {
        key: String,
        value: Value,
    },
    /// Propose that a thread continue on the other provider (Q1). Only ever a card the user
    /// accepts: a handoff never happens unasked.
    SuggestHandoff {
        thread: String,
        #[serde(default)]
        reason: Option<String>,
    },
    /// Propose a fan-out: several attempts at one task, compared side by side (Q2). Only ever a
    /// card the user starts.
    SuggestFanout {
        title: String,
        prompt: String,
        #[serde(default)]
        repo: Option<String>,
        #[serde(default)]
        count: Option<u8>,
    },
    /// Propose todos for the project's list (Q4). They exist only once the user accepts them.
    SuggestTodos {
        todos: Vec<SuggestedTodo>,
    },
}

/// One todo the coordinator proposes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SuggestedTodo {
    pub text: String,
    #[serde(default)]
    pub blocks_merge: bool,
}

impl Action {
    pub fn type_name(&self) -> &'static str {
        match self {
            Action::StartThread { .. } => "start_thread",
            Action::SendToThread { .. } => "send_to_thread",
            Action::SuggestThreads { .. } => "suggest_threads",
            Action::Remember { .. } => "remember",
            Action::Forget { .. } => "forget",
            Action::SetThreadState { .. } => "set_thread_state",
            Action::StopThread { .. } => "stop_thread",
            Action::ReadThread { .. } => "read_thread",
            Action::ProposeInstructions { .. } => "propose_instructions",
            Action::Schedule { .. } => "schedule",
            Action::SetSetting { .. } => "set_setting",
            Action::SuggestHandoff { .. } => "suggest_handoff",
            Action::SuggestFanout { .. } => "suggest_fanout",
            Action::SuggestTodos { .. } => "suggest_todos",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Envelope {
    pub say: String,
    pub actions: Vec<Action>,
    /// Problems found while parsing (unknown or malformed actions, actions past the cap). Each
    /// becomes a system note in the conversation; none is fatal.
    pub notes: Vec<String>,
}

/// The JSON schema handed to `claude --json-schema`. Flat on purpose: one object type for every
/// action with optional fields, which the CLI accepts and models fill reliably.
pub const SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "say": {"type": "string", "description": "Markdown reply for the user. Empty string means stay silent."},
    "actions": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "type": {"type": "string", "enum": ["start_thread","send_to_thread","suggest_threads","remember","forget","set_thread_state","stop_thread","read_thread","propose_instructions","schedule","set_setting","suggest_handoff","suggest_fanout","suggest_todos"]},
          "title": {"type": "string"},
          "prompt": {"type": "string"},
          "repo": {"type": ["string","null"]},
          "base": {"type": ["string","null"]},
          "kind": {"type": ["string","null"]},
          "provider": {"type": ["string","null"]},
          "model": {"type": ["string","null"]},
          "effort": {"type": ["string","null"]},
          "thread": {"type": "string"},
          "message": {"type": "string"},
          "items": {"type": "array", "items": {"type": "object", "properties": {"title": {"type": "string"}, "prompt": {"type": "string"}, "repo": {"type": ["string","null"]}, "kind": {"type": ["string","null"]}}, "required": ["title","prompt"]}},
          "file": {"type": ["string","null"]},
          "hook": {"type": ["string","null"]},
          "content": {"type": "string"},
          "state": {"type": "string"},
          "reason": {"type": ["string","null"]},
          "cron": {"type": "string"},
          "count": {"type": ["integer","null"]},
          "todos": {"type": "array", "items": {"type": "object", "properties": {"text": {"type": "string"}, "blocks_merge": {"type": "boolean"}}, "required": ["text"]}},
          "key": {"type": "string"},
          "value": {}
        },
        "required": ["type"]
      }
    }
  },
  "required": ["say", "actions"]
}"#;

/// Parse a structured-output value. Each action is parsed on its own so one bad action becomes a
/// note instead of discarding the whole reply. Returns `None` only when `v` is not an envelope.
pub fn parse(v: &Value) -> Option<Envelope> {
    let obj = v.as_object()?;
    let say = match obj.get("say") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(_) => return None,
    };
    if !obj.contains_key("say") && !obj.contains_key("actions") {
        return None;
    }
    let mut env = Envelope { say, ..Envelope::default() };
    let raw = match obj.get("actions") {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Null) | None => Vec::new(),
        Some(_) => return None,
    };
    for (i, a) in raw.iter().enumerate() {
        if env.actions.len() >= MAX_ACTIONS_PER_TURN {
            env.notes.push(format!("Ignored {} action(s) past the limit of {MAX_ACTIONS_PER_TURN} per turn.", raw.len() - i));
            break;
        }
        match serde_json::from_value::<Action>(strip_nulls(a.clone())) {
            Ok(action) => env.actions.push(action),
            Err(e) => {
                let ty = a.get("type").and_then(Value::as_str).unwrap_or("?");
                env.notes.push(format!("Ignored an invalid `{ty}` action: {e}"));
            }
        }
    }
    Some(env)
}

/// Drop `null` fields so `Option` defaults apply and required strings fail loudly, not as "null".
fn strip_nulls(mut v: Value) -> Value {
    if let Value::Object(m) = &mut v {
        m.retain(|_, x| !x.is_null());
    }
    v
}

/// Fallback when the provider has no structured output (or it failed): take the last ```json fence,
/// else the outermost `{...}` of the text.
pub fn extract_from_text(text: &str) -> Option<Envelope> {
    let candidates = [last_fence(text), outer_object(text)];
    candidates.into_iter().flatten().find_map(|c| serde_json::from_str::<Value>(c).ok().as_ref().and_then(parse))
}

fn last_fence(text: &str) -> Option<&str> {
    let open = text.rfind("```json")?;
    let start = open + text[open..].find('\n')? + 1;
    let end = start + text[start..].find("```")?;
    Some(text[start..end].trim())
}

fn outer_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then(|| &text[start..=end])
}

/// Pull the `say` string out of a partial JSON stream (`{"say": "2 + 2 = 4`) so the reply renders
/// while the envelope is still arriving. Handles escapes; stops at the closing quote if present.
pub fn partial_say(partial_json: &str) -> Option<String> {
    let key = partial_json.find("\"say\"")?;
    let after = &partial_json[key + 5..];
    let colon = after.find(':')?;
    let rest = after[colon + 1..].trim_start();
    let mut chars = rest.strip_prefix('"')?.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => {}
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if hex.len() < 4 {
                        break;
                    }
                    if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                Some(other) => out.push(other),
                None => break,
            },
            c => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_schema_is_valid_json_and_names_every_action() {
        let v: Value = serde_json::from_str(SCHEMA).unwrap();
        let names = v["properties"]["actions"]["items"]["properties"]["type"]["enum"].as_array().unwrap();
        assert_eq!(names.len(), 14);
    }

    #[test]
    fn the_phase_3_proposals_parse() {
        let e = parse(&json!({"say": "", "actions": [
            {"type": "suggest_handoff", "thread": "t-0002", "reason": "parked on the usage limit"},
            {"type": "suggest_fanout", "title": "Speed up the parser", "prompt": "Make it faster.", "repo": "demo", "count": 3},
            {"type": "suggest_todos", "todos": [{"text": "Add a regression test", "blocks_merge": true}, {"text": "Update the changelog"}]}
        ]})).unwrap();
        assert!(e.notes.is_empty(), "{:?}", e.notes);
        assert_eq!(e.actions.iter().map(Action::type_name).collect::<Vec<_>>(), ["suggest_handoff", "suggest_fanout", "suggest_todos"]);
        match &e.actions[2] {
            Action::SuggestTodos { todos } => assert_eq!((todos.len(), todos[0].blocks_merge, todos[1].blocks_merge), (2, true, false)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn say_only_is_an_answer_in_place() {
        let e = parse(&json!({"say": "4", "actions": []})).unwrap();
        assert_eq!(e.say, "4");
        assert!(e.actions.is_empty() && e.notes.is_empty());
    }

    #[test]
    fn actions_parse_with_nulls_as_absent() {
        let e = parse(&json!({"say": "Started.", "actions": [
            {"type":"start_thread","title":"Fix login","prompt":"do it","repo":"auth","base":null,"kind":"code","provider":null,"model":null,"effort":null},
            {"type":"send_to_thread","thread":"t-0003","message":"also this"},
            {"type":"remember","file":"decisions.md","title":"Friday","hook":"release moved","content":"Release moved to Friday","kind":"decision"}
        ]}))
        .unwrap();
        assert_eq!(e.actions.len(), 3);
        assert!(matches!(&e.actions[0], Action::StartThread { repo: Some(r), base: None, .. } if r == "auth"));
        assert_eq!(e.actions[1].type_name(), "send_to_thread");
    }

    #[test]
    fn a_bad_action_becomes_a_note_and_the_rest_survive() {
        let e = parse(&json!({"say": "", "actions": [
            {"type":"launch_missiles"},
            {"type":"start_thread","title":"no prompt"},
            {"type":"stop_thread","thread":"t-0001"}
        ]}))
        .unwrap();
        assert_eq!(e.actions, vec![Action::StopThread { thread: "t-0001".into() }]);
        assert_eq!(e.notes.len(), 2);
        assert!(e.notes[0].contains("launch_missiles"));
    }

    #[test]
    fn actions_past_the_cap_are_dropped_with_a_note() {
        let many: Vec<Value> = (0..7).map(|i| json!({"type":"stop_thread","thread":format!("t-{i}")})).collect();
        let e = parse(&json!({"say": "", "actions": many})).unwrap();
        assert_eq!(e.actions.len(), MAX_ACTIONS_PER_TURN);
        assert!(e.notes[0].contains("3 action(s)"));
    }

    #[test]
    fn non_envelopes_are_rejected() {
        assert!(parse(&json!("hello")).is_none());
        assert!(parse(&json!({"reply": "x"})).is_none());
        assert!(parse(&json!({"say": 3, "actions": []})).is_none());
    }

    #[test]
    fn text_fallback_reads_a_fence_or_a_bare_object() {
        let fenced = "Here you go:\n```json\n{\"say\":\"hi\",\"actions\":[]}\n```\nthanks";
        assert_eq!(extract_from_text(fenced).unwrap().say, "hi");
        assert_eq!(extract_from_text("{\"say\":\"bare\",\"actions\":[]}").unwrap().say, "bare");
        assert!(extract_from_text("just prose, no json").is_none());
    }

    #[test]
    fn partial_say_streams_with_escapes() {
        assert_eq!(partial_say("{\"say\": \"2 + 2").as_deref(), Some("2 + 2"));
        assert_eq!(partial_say("{\"say\":\"line\\nnext \\\"q\\\" \\u00e9\",\"actions\":[").as_deref(), Some("line\nnext \"q\" é"));
        assert_eq!(partial_say("{\"sa"), None);
        assert_eq!(partial_say("{\"say\": \"cut \\u00"), Some("cut ".into()));
    }
}
