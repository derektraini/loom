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
        /// Completion criteria, added directly as safeguards on the new thread.
        #[serde(default)]
        done_when: Vec<String>,
        /// Threads (ids or exact titles) the new thread lands after.
        #[serde(default)]
        after: Vec<String>,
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
        kind: Option<crate::memory::MemoryKind>,
        #[serde(default)]
        tier: Option<crate::memory::MemoryTier>,
        #[serde(default)]
        paths: Vec<String>,
        #[serde(default)]
        rejected_alternatives: Vec<String>,
        #[serde(default, alias = "source_thread")]
        source: Option<String>,
        #[serde(default)]
        source_turn: Option<u32>,
        #[serde(default)]
        cue: Option<String>,
        #[serde(default)]
        evidence: Option<String>,
        #[serde(default)]
        confidence: Option<crate::memory::MemoryConfidence>,
        #[serde(default)]
        verified: Option<String>,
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
    /// Strictly read-only GitHub visibility: list open PRs for the project's repositories, or inspect
    /// live PR, CI check, and mergeability status for one PR number or thread.
    ReadGithub {
        #[serde(default)]
        repo: Option<String>,
        #[serde(default)]
        pr: Option<u64>,
        #[serde(default)]
        thread: Option<String>,
    },
    ProposeInstructions {
        content: String,
    },
    /// An enforced coordination preference: `max_parallel_threads` or `require_go_ahead`.
    SetSetting {
        key: String,
        value: Value,
    },
    /// Add safeguards directly to one thread (no accept card; shows a receipt with Undo).
    /// Accepts the legacy `suggest_checks` action name and `checks` field as parse aliases.
    #[serde(alias = "suggest_checks")]
    AddSafeguards {
        thread: String,
        #[serde(alias = "checks")]
        safeguards: Vec<AddedSafeguard>,
    },
    /// Replace the project's plan with this whole Markdown document. It does not count toward
    /// the per-turn action limit: keeping the plan current never crowds out work.
    UpdatePlan {
        markdown: String,
    },
    /// Propose a gated remote Git/GitHub operation (`push`, `merge_pr`, `land`, `sync_base`).
    /// Only opens a pinned confirmation card; Hub executes only after explicit user approval.
    ProposeRemote {
        op: String,
        #[serde(default)]
        thread: Option<String>,
        #[serde(default)]
        repo: Option<String>,
        #[serde(default)]
        reason: Option<String>,
    },
    /// Propose a bounded read-only question to another active/paused project's context (depth = 1).
    /// Hub validates both sides' policies and gates untrusted pairs on explicit user approval.
    ProposeProjectQuery {
        target: String,
        question: String,
    },
    /// Propose a gated cross-project action (`spawn_thread` or `open_thread_in_project`).
    /// Always pins a confirmation card; Hub executes only after explicit user confirmation.
    ProposeProjectAction {
        op: String, target: String,
        #[serde(default)] title: Option<String>, #[serde(default)] prompt: Option<String>,
        #[serde(default)] thread: Option<String>, #[serde(default)] repo: Option<String>,
        #[serde(default)] kind: Option<String>, #[serde(default)] reason: Option<String>,
    },
}

/// One safeguard the coordinator adds to a thread. Accepts either `{"text": "..."}` or a bare
/// string so both structured-output objects and short lists parse cleanly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "SafeguardWire")]
pub struct AddedSafeguard {
    pub text: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SafeguardWire {
    Obj { text: String },
    Text(String),
}

impl From<SafeguardWire> for AddedSafeguard {
    fn from(w: SafeguardWire) -> Self {
        match w {
            SafeguardWire::Obj { text } | SafeguardWire::Text(text) => Self { text },
        }
    }
}

impl Action {
    pub fn type_name(&self) -> &'static str {
        match self {
            Action::StartThread { .. } => "start_thread", Action::SendToThread { .. } => "send_to_thread",
            Action::SuggestThreads { .. } => "suggest_threads", Action::Remember { .. } => "remember",
            Action::Forget { .. } => "forget", Action::SetThreadState { .. } => "set_thread_state",
            Action::StopThread { .. } => "stop_thread", Action::ReadThread { .. } => "read_thread",
            Action::ReadGithub { .. } => "read_github", Action::ProposeInstructions { .. } => "propose_instructions",
            Action::SetSetting { .. } => "set_setting", Action::AddSafeguards { .. } => "add_safeguards",
            Action::UpdatePlan { .. } => "update_plan", Action::ProposeRemote { .. } => "propose_remote",
            Action::ProposeProjectQuery { .. } => "propose_project_query", Action::ProposeProjectAction { .. } => "propose_project_action",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Envelope {
    pub say: String,
    pub actions: Vec<Action>,
    /// Problems found while parsing (unknown or malformed actions, actions past the cap).
    /// Each becomes a system note in the conversation; none is fatal.
    pub notes: Vec<String>,
}

/// The JSON schema handed to pi's `loom_respond` tool. Flat on purpose: one object type for every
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
          "type": {"type": "string", "enum": ["start_thread","send_to_thread","suggest_threads","remember","forget","set_thread_state","stop_thread","read_thread","read_github","propose_instructions","set_setting","add_safeguards","update_plan","propose_remote","propose_project_query","propose_project_action"]},
          "op": {"type": "string", "enum": ["push","merge_pr","land","sync_base","spawn_thread","open_thread_in_project"]},
          "target": {"type": ["string","null"], "description": "propose_project_query: exact project name from <other_projects>"},
          "question": {"type": ["string","null"], "description": "propose_project_query: clear, self-contained read-only question for the target project"},
          "title": {"type": "string"},
          "prompt": {"type": "string"},
          "repo": {"type": ["string","null"]},
          "pr": {"type": ["integer","null"], "description": "read_github: pull request number to inspect in detail; omit to list open PRs"},
          "base": {"type": ["string","null"]},
          "kind": {"type": ["string","null"], "enum": ["code","research","decision","requirement","pitfall","preference","reference",null]},
          "provider": {"type": ["string","null"]},
          "model": {"type": ["string","null"]},
          "effort": {"type": ["string","null"]},
          "done_when": {"type": ["array","null"], "items": {"type": "string"}, "description": "Completion criteria; added directly as safeguards on the new thread."},
          "after": {"type": ["array","null"], "items": {"type": "string"}, "description": "start_thread: ids or exact titles of threads this one lands after"},
          "thread": {"type": ["string","null"]},
          "message": {"type": "string"},
          "items": {"type": "array", "items": {"type": "object", "properties": {"title": {"type": "string"}, "prompt": {"type": "string"}, "repo": {"type": ["string","null"]}, "base": {"type": ["string","null"]}, "kind": {"type": ["string","null"], "enum": ["code","research",null]}, "effort": {"type": ["string","null"]}, "done_when": {"type": ["array","null"], "items": {"type": "string"}}, "after": {"type": ["array","null"], "items": {"type": "string"}}}, "required": ["title","prompt"]}},
          "file": {"type": ["string","null"], "enum": ["decisions.md","requirements.md","pitfalls.md","preferences.md","reference.md",null]},
          "hook": {"type": ["string","null"]},
          "content": {"type": "string"},
          "tier": {"type": ["string","null"], "enum": ["core","active","archive",null], "description": "remember: optional injection tier (core, active, or archive)"},
          "paths": {"type": ["array","null"], "items": {"type": "string"}, "description": "remember: optional path globs scoping when this memory is injected into worker briefs"},
          "rejected_alternatives": {"type": ["array","null"], "items": {"type": "string"}, "description": "remember: optional short notes of alternatives considered and rejected"},
          "source": {"type": ["string","null"], "description": "remember: optional provenance thread id (e.g. t-0211)"},
          "source_turn": {"type": ["integer","null"], "description": "remember: optional provenance turn number"},
          "cue": {"type": ["string","null"], "description": "remember: optional trigger condition describing when this memory applies"},
          "evidence": {"type": ["string","null"], "description": "remember: optional observed proof backing this memory"},
          "confidence": {"type": ["string","null"], "enum": ["low","medium","high",null], "description": "remember: optional confidence level"},
          "verified": {"type": ["string","null"], "description": "remember: optional verification stamp (YYYY-MM-DD or short git OID)"},
          "state": {"type": ["string","null"], "enum": ["waiting_on_you","idle","resolved",null]},
          "reason": {"type": ["string","null"]},
          "safeguards": {"type": "array", "items": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
          "key": {"type": ["string","null"], "enum": ["max_parallel_threads","require_go_ahead",null]},
          "markdown": {"type": "string"},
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
    let is_plan = |a: &Value| a.get("type").and_then(Value::as_str) == Some("update_plan");
    let action_of = |a: &Value| serde_json::from_value::<Action>(strip_nulls(a.clone()));
    let mut counted = 0;
    for (i, a) in raw.iter().enumerate() {
        if counted >= MAX_ACTIONS_PER_TURN && !is_plan(a) {
            // A plan update after the cut still applies.
            let (plans, rest): (Vec<&Value>, Vec<&Value>) = raw[i..].iter().partition(|a| is_plan(a));
            env.notes.push(format!("Ignored {} past the limit of {MAX_ACTIONS_PER_TURN} per turn.", crate::words::plural(rest.len(), "action")));
            env.actions.extend(plans.into_iter().filter_map(|a| action_of(a).ok()));
            break;
        }
        match action_of(a) {
            Ok(action) => {
                counted += usize::from(!is_plan(a));
                env.actions.push(action)
            }
            Err(_) => env.notes.push(invalid_action_note(a.get("type").and_then(Value::as_str).unwrap_or(""))),
        }
    }
    Some(env)
}

/// Plain-English note for an unrecognized or incomplete coordinator action (never leaks raw
/// serde field names like ``missing field `content` `` into the user's conversation).
fn invalid_action_note(ty: &str) -> String {
    match ty {
        "suggest_fanout" => "Skipped an unsupported fan-out action.".into(),
        "remember" => "The coordinator's save-memory action was incomplete and was skipped.".into(),
        "forget" => "The coordinator's forget-memory action was incomplete and was skipped.".into(),
        "start_thread" => "The coordinator tried to start a thread with missing details; it was skipped.".into(),
        "send_to_thread" => "The coordinator tried to message a thread with missing details; it was skipped.".into(),
        "suggest_threads" => "The coordinator's thread suggestions were incomplete and were skipped.".into(),
        "update_plan" => "The coordinator's plan update was incomplete and was skipped.".into(),
        "add_safeguards" | "suggest_checks" => "The coordinator's safeguard addition was incomplete and was skipped.".into(),
        "read_github" => "The coordinator's GitHub status request was incomplete and was skipped.".into(),
        "" => "Skipped an incomplete coordinator action.".into(),
        other => format!("Skipped an unsupported coordinator action ({other})."),
    }
}

/// Drop `null` fields so `Option` defaults apply and required strings fail loudly, not as "null".
fn strip_nulls(mut v: Value) -> Value {
    if let Value::Object(m) = &mut v { m.retain(|_, x| !x.is_null()); }
    v
}

/// Fallback when the provider has no structured output (or it failed): take the last ```json fence,
/// else the outermost `{...}` of the text.
pub fn extract_from_text(text: &str) -> Option<Envelope> {
    [last_fence(text), outer_object(text)].into_iter().flatten().find_map(|c| serde_json::from_str::<Value>(c).ok().as_ref().and_then(parse))
}

/// The JSON object a model with no schema output answers with: the last ```json fence, else the
/// outermost `{...}` of the text (what [`extract_from_text`] reads an envelope from).
pub fn json_from_text(text: &str) -> Option<Value> {
    [last_fence(text), outer_object(text)].into_iter().flatten().find_map(|c| serde_json::from_str::<Value>(c).ok().filter(Value::is_object))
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

/// Minimal JSON schema for read-only Coordinator `/btw` side questions.
pub const BTW_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "answer": {"type": "string", "description": "Concise read-only Markdown answer to the user's side question."}
  },
  "required": ["answer"],
  "additionalProperties": false
}"#;

/// Minimal JSON schema for bounded read-only cross-project queries (`depth = 1` structurally:
/// no `actions` field exists and `additionalProperties` is false).
pub const PROJECT_QUERY_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "answer": {"type": "string", "description": "Concise, factual read-only Markdown answer to the requesting project's question."},
    "sources": {"type": "array", "items": {"type": "string"}, "description": "Optional short relative file paths consulted (e.g. plan.md, memory/decisions.md)."},
    "threads": {"type": "array", "items": {"type": "string"}, "description": "Optional thread IDs (t-NNNN) from <threads> referenced in the answer."}
  },
  "required": ["answer"],
  "additionalProperties": false
}"#;

/// Replace every token-bounded `@t-NNNN` / `t-NNNN` in `text` using `resolve` (or `"a thread"` if unresolved),
/// leaving file paths and branch names (adjacent to `/`, `_`, `-`, `\`) untouched.
pub fn scrub_thread_ids<'a>(text: &str, mut resolve: impl FnMut(&str) -> Option<&'a str>) -> String {
    let is_sep = |c: u8| !c.is_ascii_alphanumeric() && !matches!(c, b'/' | b'_' | b'-' | b'\\');
    let (b, mut out, mut i) = (text.as_bytes(), String::with_capacity(text.len()), 0);
    while i < b.len() {
        let start = if b[i] == b'@' && i + 6 < b.len() && b[i + 1] == b't' && b[i + 2] == b'-' { i + 1 } else { i };
        if start + 5 < b.len() && b[start] == b't' && b[start + 1] == b'-' && (i == 0 || is_sep(b[i - 1])) {
            let mut j = start + 2;
            while j < b.len() && b[j].is_ascii_digit() { j += 1; }
            if j >= start + 6 && (j == b.len() || is_sep(b[j])) {
                out.push_str(resolve(&text[start..j]).unwrap_or("a thread"));
                i = j;
                continue;
            }
        }
        let Some(ch) = text[i..].chars().next() else { break };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Extract unique `t-NNNN` thread IDs from `explicit` list and inline mentions in `text`.
pub fn extract_thread_ids(text: &str, explicit: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push_id = |raw: &str| {
        let id = raw.trim().trim_start_matches('@');
        if id.len() >= 6 && id.starts_with("t-") && id[2..].bytes().all(|b| b.is_ascii_digit()) && !out.iter().any(|x| x == id) && out.len() < 8 { out.push(id.to_owned()); }
    };
    for s in explicit { push_id(s); }
    let _ = scrub_thread_ids(text, |id| { push_id(id); None });
    out
}

/// Parse a structured cross-project read-only reply (`{"answer": "...", "sources": [...], "threads": [...]}`).
pub fn parse_project_query_reply(v: &Value) -> Option<(String, Vec<String>, Vec<String>)> {
    let obj = v.as_object()?;
    let ans = obj.get("answer")?.as_str()?.trim();
    if ans.is_empty() { return None; }
    let str_arr = |k: &str| {
        obj.get(k).and_then(Value::as_array).map(|arr| {
            arr.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).take(8).map(str::to_owned).collect()
        }).unwrap_or_default()
    };
    let explicit_threads: Vec<String> = str_arr("threads");
    Some((ans.to_owned(), str_arr("sources"), extract_thread_ids(ans, &explicit_threads)))
}

/// Extract a cross-project reply from fallback JSON or plain text.
pub fn extract_project_query_from_text(text: &str) -> Option<(String, Vec<String>, Vec<String>)> {
    if let Some(res) = json_from_text(text).as_ref().and_then(parse_project_query_reply) {
        return Some(res);
    }
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| (trimmed.to_owned(), Vec::new(), extract_thread_ids(trimmed, &[])))
}

/// Parse a structured `/btw` reply (`{"answer": "..."}`).
pub fn parse_btw_answer(v: &Value) -> Option<String> {
    let ans = v.as_object()?.get("answer")?.as_str()?.trim();
    (!ans.is_empty()).then(|| ans.to_owned())
}

/// Extract a `/btw` answer from fallback plain or JSON text.
pub fn extract_btw_from_text(text: &str) -> Option<String> {
    if let Some(ans) = json_from_text(text).as_ref().and_then(parse_btw_answer) {
        return Some(ans);
    }
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Pull the `say` string out of a partial JSON stream (`{"say": "2 + 2 = 4`) so the reply renders
/// while the envelope is still arriving. Handles escapes; stops at the closing quote if present.
pub fn partial_say(partial_json: &str) -> Option<String> {
    partial_string_field(partial_json, "\"say\"")
}

/// Pull the `answer` string out of a partial `/btw` JSON stream (`{"answer": "...`).
pub fn partial_answer(partial_json: &str) -> Option<String> {
    partial_string_field(partial_json, "\"answer\"")
}

fn unescape_partial_str(rest: &str) -> Option<String> {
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
                    if hex.len() < 4 { break; }
                    if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) { out.push(ch); }
                }
                Some(other) => out.push(other),
                None => break,
            },
            c => out.push(c),
        }
    }
    Some(out)
}

fn partial_string_field(partial_json: &str, needle: &str) -> Option<String> {
    let (want, bytes) = (needle.trim_matches('"'), partial_json.as_bytes());
    let (mut i, mut depth, mut in_str) = (partial_json.find('{')? + 1, 1usize, false);
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' { i += 2; continue; }
            if b == b'"' { in_str = false; }
            i += 1;
            continue;
        }
        match b {
            b'{' | b'[' => { depth += 1; i += 1; }
            b'}' | b']' => { depth = depth.saturating_sub(1); i += 1; }
            b'"' if depth == 1 => {
                let mut end = i + 1;
                while end < bytes.len() { if bytes[end] == b'\\' { end += 2; } else if bytes[end] == b'"' { break; } else { end += 1; } }
                if end >= bytes.len() { return None; }
                if &partial_json[i + 1..end] == want && let Some(rest) = partial_json[end + 1..].trim_start().strip_prefix(':') {
                    return unescape_partial_str(rest.trim_start());
                }
                i = end + 1;
            }
            b'"' => { in_str = true; i += 1; }
            _ => i += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_schema_is_valid_json_and_names_every_action() {
        let v: Value = serde_json::from_str(SCHEMA).unwrap();
        let names: Vec<&str> = v["properties"]["actions"]["items"]["properties"]["type"]["enum"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(names.len(), 16);
        assert!(!names.contains(&"schedule"), "{names:?}");
        assert!(names.contains(&"add_safeguards") && !names.contains(&"suggest_checks"), "{names:?}");
        assert!(names.contains(&"read_github"), "{names:?}");
        assert!(!names.contains(&"search_memory") && !names.contains(&"suggest_model_switch"), "{names:?}");
        assert!(names.contains(&"propose_remote"), "{names:?}");
        assert!(names.contains(&"propose_project_query"), "{names:?}");
        assert!(names.contains(&"propose_project_action"), "{names:?}");
        // Verify PROJECT_QUERY_SCHEMA is valid JSON and structurally forbids actions (depth = 1).
        let pq: Value = serde_json::from_str(PROJECT_QUERY_SCHEMA).unwrap();
        assert_eq!(pq["additionalProperties"], Value::Bool(false));
        assert!(pq["properties"].get("actions").is_none());
    }

    #[test]
    fn read_github_parses_all_optional_forms() {
        let e = parse(&json!({"say": "", "actions": [
            {"type": "read_github"},
            {"type": "read_github", "repo": "loom", "pr": null, "thread": null},
            {"type": "read_github", "repo": "loom", "pr": 240},
            {"type": "read_github", "thread": "t-0003"}
        ]}))
        .unwrap();
        assert!(e.notes.is_empty(), "{:?}", e.notes);
        assert_eq!(
            e.actions,
            vec![
                Action::ReadGithub { repo: None, pr: None, thread: None },
                Action::ReadGithub { repo: Some("loom".into()), pr: None, thread: None },
                Action::ReadGithub { repo: Some("loom".into()), pr: Some(240), thread: None },
                Action::ReadGithub { repo: None, pr: None, thread: Some("t-0003".into()) },
            ]
        );
    }

    #[test]
    fn a_plan_update_parses_and_does_not_count_toward_the_limit() {
        let send = |n: usize| json!({"type": "send_to_thread", "thread": format!("t-000{n}"), "message": "go"});
        let plan = json!({"type": "update_plan", "markdown": "## To do\n\n- [ ] Ship it"});
        let mut actions: Vec<Value> = (1..=4).map(send).collect();
        actions.push(plan.clone());
        actions.push(send(5));
        let e = parse(&json!({"say": "", "actions": actions})).unwrap();
        assert_eq!(e.actions.iter().map(Action::type_name).collect::<Vec<_>>(), ["send_to_thread"; 4].into_iter().chain(["update_plan"]).collect::<Vec<_>>());
        assert_eq!(e.notes, ["Ignored 1 action past the limit of 4 per turn."]);
        let e = parse(&json!({"say": "", "actions": [plan]})).unwrap();
        assert!(matches!(&e.actions[0], Action::UpdatePlan { markdown } if markdown.contains("Ship it")));
    }

    #[test]
    fn add_safeguards_and_its_suggest_checks_alias_parse() {
        let e = parse(&json!({"say": "", "actions": [
            {"type": "add_safeguards", "thread": "t-0002", "safeguards": [{"text": "Add a regression test"}, "Update the changelog"]},
            {"type": "suggest_checks", "thread": "t-0003", "checks": [{"text": "Verify migration rollback"}]}
        ]})).unwrap();
        assert!(e.notes.is_empty(), "{:?}", e.notes);
        assert_eq!(e.actions.iter().map(Action::type_name).collect::<Vec<_>>(), ["add_safeguards", "add_safeguards"]);
        let Action::AddSafeguards { thread, safeguards } = &e.actions[0] else {
            panic!("{:?}", e.actions[0]);
        };
        assert_eq!((thread.as_str(), safeguards.len(), safeguards[0].text.as_str(), safeguards[1].text.as_str()), ("t-0002", 2, "Add a regression test", "Update the changelog"));
        let Action::AddSafeguards { thread, safeguards } = &e.actions[1] else {
            panic!("{:?}", e.actions[1]);
        };
        assert_eq!((thread.as_str(), safeguards.len(), safeguards[0].text.as_str()), ("t-0003", 1, "Verify migration rollback"));
    }

    #[test]
    fn a_stray_fan_out_action_from_the_removed_feature_is_ignored_in_words() {
        let e = parse(&json!({"say": "Trying a few ways.", "actions": [
            {"type": "suggest_fanout", "title": "Speed up the parser", "prompt": "Make it faster.", "repo": "demo", "count": 3},
            {"type": "remember", "title": "Parser", "content": "The parser is slow."}
        ]})).unwrap();
        assert_eq!(e.actions.len(), 1, "the other actions still run: {:?}", e.actions);
        assert_eq!(e.notes.len(), 1);
        assert!(e.notes[0].contains("fan-out") && !e.notes[0].contains("missing field"), "{:?}", e.notes);
    }

    #[test]
    fn the_schema_has_no_ui_and_a_ui_key_is_ignored() {
        let v: Value = serde_json::from_str(SCHEMA).unwrap();
        assert!(v["properties"].get("ui").is_none(), "cards are openui fences in say");
        assert_eq!(v["required"], json!(["say", "actions"]));
        let e = parse(&json!({"say": "Status:", "actions": [], "ui": [{"kind":"table","columns":["a"],"rows":[]}]})).unwrap();
        assert_eq!(e.say, "Status:");
        assert!(e.notes.is_empty());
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
            {"type":"remember","file":"decisions.md","title":"Friday","hook":"release moved","content":"Release moved to Friday","kind":"decision","paths":["scripts/dist.sh"],"rejected_alternatives":["Wednesday release"]}
        ]}))
        .unwrap();
        assert_eq!(e.actions.len(), 3);
        assert!(matches!(&e.actions[0], Action::StartThread { repo: Some(r), base: None, .. } if r == "auth"));
        assert_eq!(e.actions[1].type_name(), "send_to_thread");
        assert!(matches!(&e.actions[0], Action::StartThread { done_when, .. } if done_when.is_empty()), "done_when is optional");
        assert!(matches!(&e.actions[2], Action::Remember { tier: None, paths, rejected_alternatives, .. } if paths == &["scripts/dist.sh"] && rejected_alternatives == &["Wednesday release"]));

        let e_tier = parse(&json!({"say": "", "actions": [
            {"type":"remember","file":"decisions.md","title":"Old","content":"body","kind":"decision","tier":"archive"},
            {"type":"remember","file":"decisions.md","title":"Pinned","content":"body","kind":"decision","tier":"core"}
        ]}))
        .unwrap();
        assert!(matches!(&e_tier.actions[0], Action::Remember { tier: Some(crate::memory::MemoryTier::Archive), .. }));
        assert!(matches!(&e_tier.actions[1], Action::Remember { tier: Some(crate::memory::MemoryTier::Core), .. }));
        let v: Value = serde_json::from_str(SCHEMA).unwrap();
        assert_eq!(v["properties"]["actions"]["items"]["properties"]["tier"]["type"], json!(["string", "null"]));
    }

    #[test]
    fn done_when_parses_on_start_thread_and_on_suggested_items() {
        let e = parse(&json!({"say": "", "actions": [
            {"type":"start_thread","title":"Fix login","prompt":"Goal: ...\nDone when: it passes","repo":"auth","done_when":["The login test passes"]},
            {"type":"start_thread","title":"Null list","prompt":"p","done_when":null},
            {"type":"suggest_threads","items":[{"title":"A","prompt":"p","effort":"low","done_when":["One","Two"]},{"title":"B","prompt":"p","effort":null,"done_when":null}]}
        ]}))
        .unwrap();
        assert!(e.notes.is_empty(), "{:?}", e.notes);
        assert!(matches!(&e.actions[0], Action::StartThread { done_when, .. } if done_when == &["The login test passes"]));
        assert!(matches!(&e.actions[1], Action::StartThread { done_when, .. } if done_when.is_empty()));
        let Action::SuggestThreads { items } = &e.actions[2] else {
            panic!("{:?}", e.actions[2]);
        };
        assert_eq!((items[0].done_when.len(), items[1].done_when.len()), (2, 0));
        assert_eq!((items[0].effort.as_deref(), items[1].effort.as_deref()), (Some("low"), None));
        let v: Value = serde_json::from_str(SCHEMA).unwrap();
        let props = &v["properties"]["actions"]["items"]["properties"];
        assert_eq!(props["done_when"]["items"]["type"], "string");
        assert_eq!(props["items"]["items"]["properties"]["done_when"]["items"]["type"], "string");
        assert_eq!(props["items"]["items"]["properties"]["effort"]["type"], json!(["string", "null"]));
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
        assert!(e.notes[0].contains("3 actions"));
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
        // Nested `"say"` inside an action prompt must never be mistaken for the top-level `say` field.
        assert_eq!(partial_say(r#"{"actions":[{"type":"start_thread","prompt":"{\"say\":\"inner\"}"}],"say":"outer"#).as_deref(), Some("outer"));
        assert_eq!(partial_say(r#"{"actions":[{"type":"start_thread","prompt":"{\"say\":\"inner\"}"}]"#), None);
    }

    #[test]
    fn schema_has_enums_nullable_after_suggest_base_and_no_dead_count() {
        let v: Value = serde_json::from_str(SCHEMA).unwrap();
        let props = &v["properties"]["actions"]["items"]["properties"];
        assert!(props.get("count").is_none(), "dead count property must be removed");
        assert!(props["state"]["enum"].is_array() && props["file"]["enum"].is_array() && props["key"]["enum"].is_array() && props["tier"]["enum"].is_array() && props["kind"]["enum"].is_array());
        assert_eq!(props["after"]["type"], json!(["array", "null"]));
        assert_eq!(props["items"]["items"]["properties"]["base"]["type"], json!(["string", "null"]));
        assert_eq!(props["items"]["items"]["properties"]["after"]["type"], json!(["array", "null"]));
    }

    #[test]
    fn removed_search_memory_and_model_switch_actions_are_skipped_in_words() {
        let e = parse(&json!({"say": "", "actions": [
            {"type": "search_memory", "query": "sign at land", "limit": null},
            {"type": "suggest_model_switch", "thread": "t-0002", "model": "google/gemini-4-argon"},
            {"type": "stop_thread", "thread": "t-0001"}
        ]}))
        .unwrap();
        assert_eq!(e.actions, vec![Action::StopThread { thread: "t-0001".into() }]);
        assert_eq!(e.notes.len(), 2);
        assert!(e.notes.iter().all(|n| !n.contains("missing field")), "{:?}", e.notes);
    }

    #[test]
    fn an_openui_block_coexists_with_the_envelope_and_the_report() {
        let block = "Here is the status.\n\n```openui\nroot = Card([Text(\"ok\")], title: \"Status\")\n```\n";
        let json = serde_json::json!({"say": block, "actions": []}).to_string();

        let env_bare = extract_from_text(&json).unwrap();
        assert_eq!(env_bare.say, block);

        let fenced = format!("```json\n{json}\n```");
        let env_fenced = extract_from_text(&fenced).unwrap();
        assert_eq!(env_fenced.say, block);

        let reply = format!(
            "{block}\n```loom-report\n{{\"status\": \"done\", \"summary\": \"Checked\"}}\n```\n"
        );
        let (report, shown) = crate::report::parse(&reply);
        assert!(report.structured && report.summary == "Checked");
        assert!(shown.contains("```openui\nroot = Card("));

        let (blocks, _) = crate::openui::split_blocks(&shown);
        assert_eq!(blocks.len(), 1);
        assert_eq!(crate::openui::parse(&blocks[0], false).unwrap().root.name(), "Card");
    }
}
