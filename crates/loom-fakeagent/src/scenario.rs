//! Scenario file: `{"rules": [ {"when": {...}, ...outcome...}, ... ]}`. First matching rule wins.

use serde_json::{Value, json};

pub struct Scenario {
    rules: Vec<Value>,
}

/// What a rule's `when` is matched against.
pub struct Ctx<'a> {
    pub role: &'a str,
    /// `type` attribute of the last `<event type="...">` tag in the text (coordinator prompts).
    pub event: Option<String>,
    /// The prompt (one-shot) or the user message (session turn).
    pub text: &'a str,
    /// 1-based count of user messages for this session id, across respawns.
    pub turn: u64,
    /// `LOOM_THREAD_ID`.
    pub thread: Option<String>,
    /// 1-based count of invocations that received exactly this text for this role.
    pub attempt: u64,
}

impl Scenario {
    /// `FAKEAGENT_SCENARIO`; unset = no rules (built-in echo behaviour). A broken file is fatal:
    /// a test must never silently run against the default.
    pub fn load() -> Result<Scenario, String> {
        let Some(path) = std::env::var_os("FAKEAGENT_SCENARIO").filter(|p| !p.is_empty()) else {
            return Ok(Scenario { rules: Vec::new() });
        };
        let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read scenario {}: {e}", path.to_string_lossy()))?;
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("scenario {} is not valid JSON: {e}", path.to_string_lossy()))?;
        let rules = if let Value::Array(a) = &v {
            a.clone()
        } else {
            v["rules"].as_array().cloned().ok_or_else(|| format!("scenario {} has no \"rules\" array", path.to_string_lossy()))?
        };
        Ok(Scenario { rules })
    }

    #[cfg(test)]
    pub fn from_value(v: Value) -> Scenario {
        Scenario { rules: v["rules"].as_array().cloned().unwrap_or_default() }
    }

    pub fn find(&self, ctx: &Ctx) -> Option<(usize, &Value)> {
        self.rules.iter().enumerate().find(|(_, rule)| matches(&rule["when"], ctx))
    }

    /// Match `text` for `(role, turn)` against this scenario, bumping the attempt counter and
    /// falling back to the role's default echo/envelope rule when nothing matches.
    pub fn rule_for(&self, role: &str, turn: u64, text: &str) -> (Option<usize>, Value) {
        let attempt = crate::store::bump_attempt(role, text);
        let ctx = Ctx { role, event: last_event_type(text), text, turn, thread: std::env::var("LOOM_THREAD_ID").ok(), attempt };
        let found = self.find(&ctx).map(|(i, r)| (i, r.clone()));
        let index = found.as_ref().map(|(i, _)| *i);
        let rule = found.map(|(_, r)| r).unwrap_or_else(|| {
            if role == "coordinator" {
                json!({"envelope": {"say": "(fakeagent: no rule matched)", "actions": []}})
            } else if role == "advisor" {
                json!({"envelope": {"verdict": "clean", "findings": []}})
            } else {
                // Echo the user's words, not the `<loom_status/>` line Loom puts first.
                let words = text.strip_prefix("<loom_status ").and_then(|rest| rest.split_once("/>\n")).map_or(text, |(_, w)| w);
                let head: String = words.chars().take(80).collect();
                json!({"script": [{"text": format!("ack: {head}")}, {"report": {"status": "done", "summary": format!("ack: {head}")}}]})
            }
        });
        (index, rule)
    }
}

fn strings(v: &Value) -> Vec<&str> {
    match v {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => Vec::new(),
    }
}

/// Every key present in `when` must match; an absent or empty `when` matches everything.
pub fn matches(when: &Value, ctx: &Ctx) -> bool {
    let Some(obj) = when.as_object() else { return true };
    obj.iter().all(|(key, want)| match key.as_str() {
        "role" => want.as_str() == Some(ctx.role),
        "event" => want.as_str() == ctx.event.as_deref(),
        "contains" => strings(want).iter().all(|s| ctx.text.contains(s)),
        // Only the body of the last `<event>`: a coordinator prompt also carries the recent
        // conversation, so `contains` would match earlier messages too.
        "event_contains" => {
            let body = last_event_body(ctx.text);
            strings(want).iter().all(|s| body.contains(&**s))
        }
        "not_contains" => !strings(want).iter().any(|s| ctx.text.contains(s)),
        "turn" => want.as_u64() == Some(ctx.turn),
        "thread" => want.as_str() == ctx.thread.as_deref(),
        "attempt" => want.as_u64() == Some(ctx.attempt),
        // An unknown condition never matches, so a typo cannot turn a rule into a catch-all.
        _ => false,
    })
}

/// Text between the last `<event ...>` tag and its `</event>` (the whole text when there is none).
pub fn last_event_body(text: &str) -> &str {
    let Some(start) = text.rfind("<event ") else { return text };
    let rest = &text[start..];
    let rest = &rest[rest.find('>').map(|i| i + 1).unwrap_or(0)..];
    &rest[..rest.find("</event>").unwrap_or(rest.len())]
}

/// `type` of the last `<event type="...">` tag.
pub fn last_event_type(text: &str) -> Option<String> {
    let start = text.rfind("<event ")?;
    let tag = &text[start..];
    let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
    let at = tag.find("type=")? + 5;
    let rest = &tag[at..];
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let rest = &rest[1..];
    Some(rest[..rest.find(quote)?].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx<'a>(role: &'a str, text: &'a str, turn: u64) -> Ctx<'a> {
        Ctx { role, event: last_event_type(text), text, turn, thread: Some("t-0001".into()), attempt: 1 }
    }

    #[test]
    fn event_contains_ignores_the_history_before_the_event() {
        let p = "<recent_conversation>\nuser: fix the flaky login\n</recent_conversation>\n<event type=\"user_message\">\nalso add a test\n</event>\n";
        assert_eq!(last_event_body(p).trim(), "also add a test");
        assert!(matches(&json!({"event_contains": "also add"}), &ctx("coordinator", p, 1)));
        assert!(!matches(&json!({"event_contains": "flaky login"}), &ctx("coordinator", p, 1)));
        assert!(matches(&json!({"contains": "flaky login"}), &ctx("coordinator", p, 1)));
        assert_eq!(last_event_body("no tags"), "no tags");
    }

    #[test]
    fn event_type_is_taken_from_the_last_tag() {
        let p = "<event type=\"project_created\">x</event>\n...\n<event type='user_message' n=\"2\">What is 2+2?</event>";
        assert_eq!(last_event_type(p).as_deref(), Some("user_message"));
        assert_eq!(last_event_type("no tags here"), None);
        assert_eq!(last_event_type("<event kind=\"x\">"), None);
    }

    #[test]
    fn first_matching_rule_wins_and_all_keys_must_match() {
        let s = Scenario::from_value(json!({"rules": [
            {"when": {"role": "coordinator", "event": "user_message", "contains": "2+2", "not_contains": "banana"}, "envelope": {"say": "4"}},
            {"when": {"role": "coordinator", "contains": ["flaky", "login"]}, "envelope": {"say": "started"}},
            {"when": {"role": "thread", "turn": 2, "thread": "t-0001"}, "script": []},
            {"when": {"role": "thread"}, "script": [{"text": "fallback"}]}
        ]}));
        let p = "<event type=\"user_message\">What is 2+2?</event>";
        assert_eq!(s.find(&ctx("coordinator", p, 1)).unwrap().0, 0);
        assert!(s.find(&ctx("coordinator", "<event type=\"user_message\">2+2 banana</event>", 1)).is_none());
        assert!(s.find(&ctx("coordinator", "<event type=\"thread_reports\">2+2</event>", 1)).is_none());
        assert_eq!(s.find(&ctx("coordinator", "fix the flaky login test", 1)).unwrap().0, 1);
        assert!(s.find(&ctx("coordinator", "fix the flaky test", 1)).is_none());
        assert_eq!(s.find(&ctx("thread", "anything", 2)).unwrap().0, 2);
        assert_eq!(s.find(&ctx("thread", "anything", 1)).unwrap().0, 3);
        let mut other = ctx("thread", "anything", 2);
        other.thread = Some("t-0002".into());
        assert_eq!(s.find(&other).unwrap().0, 3);
    }

    #[test]
    fn missing_when_matches_everything_and_unknown_keys_match_nothing() {
        assert!(matches(&Value::Null, &ctx("thread", "x", 1)));
        assert!(matches(&json!({}), &ctx("thread", "x", 1)));
        assert!(!matches(&json!({"rol": "thread"}), &ctx("thread", "x", 1)));
        let mut c = ctx("coordinator", "x", 1);
        c.attempt = 2;
        assert!(matches(&json!({"attempt": 2}), &c) && !matches(&json!({"attempt": 1}), &c));
    }
}
