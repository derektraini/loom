//! Writers for the stream-json records Claude Code 2.1.326 emits (shapes copied from
//! `fixtures/claude/*.stream.jsonl`). Only the fields the engine reads, plus enough of the rest
//! to keep the lines recognisable.

use std::io::Write;

use serde_json::{Value, json};

pub struct Out {
    pub session_id: String,
    pub model: String,
    pub cwd: String,
    pub permission_mode: String,
    pub tools: Vec<String>,
    seq: u64,
    msg_id: String,
}

pub struct ResultLine {
    pub subtype: &'static str,
    pub is_error: bool,
    pub result: Option<String>,
    pub terminal_reason: &'static str,
    pub stop_reason: Option<&'static str>,
    pub structured: Option<Value>,
    pub usage: Value,
    pub cost: f64,
    pub context_window: u64,
    pub errors: Vec<String>,
    pub api_error_status: Option<u16>,
    pub num_turns: u64,
}

pub fn zero_usage() -> Value {
    json!({"input_tokens": 0, "output_tokens": 0, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0})
}

/// Split into about `n` pieces on char boundaries (how the API streams a block).
pub fn chunks(text: &str, n: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let size = chars.len().div_ceil(n.max(1));
    chars.chunks(size).map(|c| c.iter().collect()).collect()
}

impl Out {
    pub fn new(session_id: String, model: String, permission_mode: String, tools: Vec<String>) -> Out {
        let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
        Out { session_id, model, cwd, permission_mode, tools, seq: 0, msg_id: String::new() }
    }

    pub fn next_id(&mut self, prefix: &str) -> String {
        self.seq += 1;
        format!("{prefix}_fake_{:06}", self.seq)
    }

    pub fn line(&self, v: Value) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{v}");
        let _ = out.flush();
    }

    pub fn init(&self) {
        self.line(json!({
            "type": "system", "subtype": "init", "cwd": self.cwd, "session_id": self.session_id, "tools": self.tools,
            "mcp_servers": [], "model": self.model, "permissionMode": self.permission_mode, "slash_commands": [],
            "apiKeySource": "none", "claude_code_version": "2.1.326", "output_style": "default", "agents": [], "skills": [], "plugins": [],
        }));
        self.line(json!({"type": "system", "subtype": "status", "status": "requesting", "session_id": self.session_id}));
    }

    fn stream(&self, event: Value) {
        self.line(json!({"type": "stream_event", "event": event, "session_id": self.session_id, "parent_tool_use_id": null}));
    }

    pub fn message_start(&mut self) {
        self.msg_id = self.next_id("msg");
        self.stream(json!({"type": "message_start", "message": {
            "model": self.model, "id": self.msg_id, "type": "message", "role": "assistant", "content": [], "stop_reason": null,
            "usage": {"input_tokens": 100, "cache_creation_input_tokens": 50, "cache_read_input_tokens": 1000, "output_tokens": 1}}}));
    }

    pub fn block_start(&self, index: u32, block: Value) {
        self.stream(json!({"type": "content_block_start", "index": index, "content_block": block}));
    }

    pub fn delta(&self, index: u32, delta: Value) {
        self.stream(json!({"type": "content_block_delta", "index": index, "delta": delta}));
    }

    /// The authoritative `assistant` line for one content block of the current message.
    pub fn assistant(&self, block: Value, aborted: bool) {
        let mut v = json!({
            "type": "assistant",
            "message": {"model": self.model, "id": self.msg_id, "type": "message", "role": "assistant", "content": [block], "stop_reason": null,
                        "usage": {"input_tokens": 100, "cache_creation_input_tokens": 50, "cache_read_input_tokens": 1000, "output_tokens": 20}},
            "parent_tool_use_id": null, "session_id": self.session_id,
        });
        if aborted {
            v["aborted"] = json!(true);
        }
        self.line(v);
    }

    pub fn message_end(&self, index: u32, stop_reason: Option<&str>) {
        self.stream(json!({"type": "content_block_stop", "index": index}));
        self.stream(json!({"type": "message_delta", "delta": {"stop_reason": stop_reason, "stop_sequence": null}, "usage": {"output_tokens": 20}}));
        self.stream(json!({"type": "message_stop"}));
    }

    pub fn tool_result(&self, tool_use_id: &str, content: &str, is_error: bool) {
        self.line(json!({
            "type": "user",
            "message": {"role": "user", "content": [{"tool_use_id": tool_use_id, "type": "tool_result", "content": content, "is_error": is_error}]},
            "parent_tool_use_id": null, "session_id": self.session_id,
        }));
    }

    /// The echo `--replay-user-messages` produces when a message is taken off the input queue.
    pub fn user_replay(&self, text: &str) {
        self.line(json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": text}]},
                         "parent_tool_use_id": null, "session_id": self.session_id, "isReplay": true}));
    }

    pub fn user_text(&self, text: &str) {
        self.line(json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": text}]},
                         "parent_tool_use_id": null, "session_id": self.session_id}));
    }

    pub fn rate_limit(&self, status: &str, resets_at: Option<i64>) {
        // The seven-day window resets later than the five-hour one, as in the real captures.
        let window = |util: f64, later: i64| match resets_at {
            Some(t) => json!({"utilization": util, "resetsAt": t + later, "status": status}),
            None => json!({"utilization": util, "status": status}),
        };
        let mut info = json!({"status": status, "rateLimitType": "five_hour", "overageStatus": "rejected", "isUsingOverage": false,
            "unifiedWindows": {"five_hour": window(if status == "allowed" { 0.25 } else { 1.0 }, 0), "seven_day": window(0.5, 372_000)}});
        if let Some(t) = resets_at {
            info["resetsAt"] = json!(t);
        }
        self.line(json!({"type": "rate_limit_event", "session_id": self.session_id, "rate_limit_info": info}));
    }

    pub fn permission_request(&self, request_id: &str, tool: &str, input: &Value, tool_use_id: &str) {
        let description = input["description"].as_str().map(str::to_string).unwrap_or_else(|| format!("fakeagent wants to use {tool}"));
        let content = input["command"].as_str().map(|c| format!("{} *", c.split_whitespace().next().unwrap_or(""))).unwrap_or_else(|| "*".to_string());
        self.line(json!({"type": "control_request", "request_id": request_id, "request": {
            "subtype": "can_use_tool", "tool_name": tool, "display_name": tool, "input": input, "description": description,
            "permission_suggestions": [
                {"type": "addRules", "rules": [{"toolName": tool, "ruleContent": content}], "behavior": "allow", "destination": "localSettings"},
                {"type": "addRules", "rules": [{"toolName": tool}], "behavior": "allow", "destination": "session"}
            ],
            "tool_use_id": tool_use_id}}));
    }

    pub fn control_response(&self, request_id: &str, response: Value) {
        self.line(json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id, "response": response}}));
    }

    pub fn control_error(&self, request_id: &str, error: &str) {
        self.line(json!({"type": "control_response", "response": {"subtype": "error", "request_id": request_id, "error": error}}));
    }

    pub fn result(&self, r: ResultLine) {
        let u = &r.usage;
        let mut v = json!({
            "type": "result", "subtype": r.subtype, "is_error": r.is_error, "duration_ms": 1, "duration_api_ms": 1, "num_turns": r.num_turns,
            "stop_reason": r.stop_reason, "session_id": self.session_id, "total_cost_usd": r.cost, "usage": r.usage,
            "modelUsage": {&self.model: {
                "inputTokens": u["input_tokens"], "outputTokens": u["output_tokens"], "cacheReadInputTokens": u["cache_read_input_tokens"],
                "cacheCreationInputTokens": u["cache_creation_input_tokens"], "costUSD": r.cost, "contextWindow": r.context_window, "maxOutputTokens": 64000}},
            "permission_denials": [], "terminal_reason": r.terminal_reason, "api_error_status": r.api_error_status,
        });
        if let Some(text) = r.result {
            v["result"] = json!(text);
        }
        if let Some(s) = r.structured {
            v["structured_output"] = s;
        }
        if !r.errors.is_empty() {
            v["errors"] = json!(r.errors);
        }
        self.line(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_split_on_char_boundaries_and_rejoin() {
        let text = "{\"say\":\"héllo 🧵 wörld\",\"actions\":[]}";
        let parts = chunks(text, 3);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts.concat(), text);
        assert_eq!(chunks("ab", 3).concat(), "ab");
        assert!(chunks("", 3).is_empty());
    }
}
