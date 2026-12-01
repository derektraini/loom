//! Translate events from the single thread Loom opened. A Codex session can also emit
//! notifications for other threads (for instance a subagent).
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use super::{Writer, write};
use crate::proc::LineHandler;
use crate::{AgentEvent, Block, EndReason, TurnUsage};
use serde_json::{Value, json};

pub(super) struct Approval {
    pub id: Value,
    pub allow_session: bool,
}
pub(super) type Approvals = Arc<Mutex<HashMap<String, Approval>>>;

pub(super) struct Handler {
    replies: mpsc::Sender<(u64, Value)>,
    writer: Writer,
    pub approvals: Approvals,
    pub pending_steer: Arc<AtomicU64>,
    deferred_end: Vec<AgentEvent>,
    thread: String,
    model: String,
    in_turn: bool,
    final_text: String,
    last_total: Option<Value>,
    usage: Option<TurnUsage>,
    resets_at: Option<i64>,
    items: HashMap<String, Value>,
}

impl Handler {
    pub fn new(replies: mpsc::Sender<(u64, Value)>, writer: Writer) -> Self {
        Self {
            replies,
            writer,
            approvals: Default::default(),
            pending_steer: Default::default(),
            deferred_end: Vec::new(),
            thread: String::new(),
            model: String::new(),
            in_turn: false,
            final_text: String::new(),
            last_total: None,
            usage: None,
            resets_at: None,
            items: HashMap::new(),
        }
    }

    fn request(&mut self, id: &Value, method: &str, params: &Value) -> Vec<AgentEvent> {
        let tool = match method {
            "item/commandExecution/requestApproval" => Some("commandExecution"),
            "item/fileChange/requestApproval" => Some("fileChange"),
            _ => None,
        };
        if let Some(tool) = tool {
            let allowed = |decision: &str| match &params["availableDecisions"] {
                Value::Null => true,
                Value::Array(options) => options.iter().any(|v| v == decision),
                _ => false,
            };
            if params["threadId"] != self.thread
                || self.thread.is_empty()
                || !allowed("accept")
                || !allowed("decline")
            {
                let reply = if allowed("decline") {
                    json!({"id":id,"result":{"decision":"decline"}})
                } else if allowed("cancel") {
                    json!({"id":id,"result":{"decision":"cancel"}})
                } else {
                    json!({"id":id,"error":{"code":-32602,"message":"No supported Codex approval decision"}})
                };
                let _ = write(&self.writer, &reply);
                return vec![];
            }
            let req = id.to_string(); // retain the wire distinction between 3 and "3"
            let approval = Approval {
                id: id.clone(),
                allow_session: allowed("acceptForSession") && params["kind"] != "humanCommand",
            };
            self.approvals.lock().unwrap().insert(req.clone(), approval);
            let item = self.items.get(string(params, "itemId"));
            let mut detail = Vec::new();
            for key in ["reason", "command", "cwd", "grantRoot"] {
                if let Some(s) = params[key].as_str() {
                    detail.push(format!("{key}: {s}"));
                }
            }
            if let Some(changes) = item.and_then(|i| i["changes"].as_array()) {
                detail.extend(
                    changes
                        .iter()
                        .filter_map(|c| c["path"].as_str())
                        .map(str::to_owned),
                );
            }
            if let Some(context) = params
                .get("networkApprovalContext")
                .filter(|v| !v.is_null())
            {
                detail.push(format!("Network access: {context}"));
            }
            if let Some(extra) = params.get("additionalPermissions").filter(|v| !v.is_null()) {
                detail.push(format!("Additional permissions: {extra}"));
            }
            return vec![AgentEvent::PermissionRequested {
                req,
                tool: tool.into(),
                input: params.clone(),
                description: detail.join("\n"),
                session_rule: None,
            }];
        }
        // Fail closed and finish the request; an unanswered request would stall the turn.
        let _ = write(
            &self.writer,
            &json!({"id":id,"error":{"code":-32601,"message":"Loom does not support this Codex request"}}),
        );
        vec![AgentEvent::PermissionDenied {
            tool: method.into(),
            detail: "Unsupported Codex request.".into(),
        }]
    }

    fn item(&mut self, item: &Value, completed: bool) -> Vec<AgentEvent> {
        let kind = string(item, "type");
        let id = string(item, "id").to_owned();
        match kind {
            "agentMessage" if completed => {
                self.final_text = string(item, "text").to_owned();
                vec![AgentEvent::Message {
                    blocks: vec![Block::Text {
                        text: self.final_text.clone(),
                    }],
                }]
            }
            "commandExecution"
            | "fileChange"
            | "mcpToolCall"
            | "webSearch"
            | "dynamicToolCall"
            | "collabAgentToolCall" => {
                if completed {
                    self.items.remove(&id);
                    let excerpt = string(item, "aggregatedOutput").chars().take(400).collect();
                    let is_error = matches!(string(item, "status"), "failed" | "declined")
                        || item["exitCode"].as_i64().is_some_and(|code| code != 0);
                    vec![AgentEvent::ToolFinished {
                        id,
                        is_error,
                        excerpt,
                    }]
                } else {
                    if kind == "fileChange" {
                        self.items.insert(id.clone(), item.clone());
                    }
                    vec![AgentEvent::ToolStarted {
                        id,
                        name: kind.into(),
                        input: item.clone(),
                    }]
                }
            }
            _ => vec![],
        }
    }

    /// The total counter survives resume; only count the increase since our previous sample.
    /// For the first observed sample, Codex provides the last individual model request.
    fn tokens(&mut self, token_usage: &Value) {
        let total = &token_usage["total"];
        let delta = |k: &str| match &self.last_total {
            Some(prior) => total[k]
                .as_u64()
                .unwrap_or(0)
                .saturating_sub(prior[k].as_u64().unwrap_or(0)),
            None => token_usage["last"][k].as_u64().unwrap_or(0),
        };
        let usage = self.usage.get_or_insert_with(TurnUsage::default);
        let cache = delta("cachedInputTokens");
        usage.input += delta("inputTokens").saturating_sub(cache);
        usage.cache_read += cache;
        usage.output += delta("outputTokens");
        usage.model = Some(self.model.clone());
        usage.context_window = token_usage["modelContextWindow"].as_u64();
        self.last_total = Some(total.clone());
    }

    fn limits(&mut self, limits: &Value) -> Vec<AgentEvent> {
        if limits["limitId"].as_str().is_some_and(|id| id != "codex") {
            return vec![];
        }
        let mut five = None;
        let mut week = None;
        let mut five_reset = None;
        let mut week_reset = None;
        let mut reset = None;
        for w in [&limits["primary"], &limits["secondary"]] {
            let percent = w["usedPercent"].as_f64().map(|u| (u / 100.0) as f32);
            let time = w["resetsAt"].as_i64();
            if percent.is_some_and(|p| p >= 1.) {
                reset = reset.max(time);
            }
            match w["windowDurationMins"].as_u64() {
                Some(300) => {
                    five = percent;
                    five_reset = time;
                }
                Some(10080) => {
                    week = percent;
                    week_reset = time;
                }
                _ => {}
            }
        }
        self.resets_at = reset;
        vec![AgentEvent::RateLimit {
            status: if reset.is_some() {
                "rejected"
            } else {
                "allowed"
            }
            .into(),
            resets_at: reset,
            five_hour: five,
            seven_day: week,
            five_hour_resets_at: five_reset,
            seven_day_resets_at: week_reset,
        }]
    }

    fn end(&mut self, reason: EndReason) -> Vec<AgentEvent> {
        self.in_turn = false;
        self.items.clear();
        self.approvals.lock().unwrap().clear();
        let mut events = Vec::new();
        if let Some(usage) = self.usage.take() {
            events.push(AgentEvent::Usage(usage));
        }
        events.push(AgentEvent::TurnEnded {
            reason,
            final_text: std::mem::take(&mut self.final_text),
            structured: None,
        });
        events
    }

    fn notification(&mut self, method: &str, p: &Value) -> Vec<AgentEvent> {
        if p.get("threadId").is_some_and(|id| id != &self.thread) {
            return vec![];
        }
        match method {
            "turn/started" => {
                self.in_turn = true;
                self.final_text.clear();
                vec![AgentEvent::TurnStarted]
            }
            "item/agentMessage/delta" => vec![AgentEvent::TextDelta {
                block: 0,
                text: string(p, "delta").into(),
            }],
            "item/reasoning/summaryTextDelta" => vec![AgentEvent::ThinkingDelta {
                block: 0,
                text: string(p, "delta").into(),
            }],
            "item/started" | "item/completed" => self.item(&p["item"], method == "item/completed"),
            "thread/tokenUsage/updated" if self.in_turn => {
                self.tokens(&p["tokenUsage"]);
                vec![]
            }
            "account/rateLimits/updated" => self.limits(&p["rateLimits"]),
            "turn/completed" => {
                let turn = &p["turn"];
                let reason = match string(turn, "status") {
                    "completed" => EndReason::Completed,
                    "interrupted" => EndReason::Interrupted,
                    _ if matches!(
                        string(&turn["error"], "codexErrorInfo"),
                        "usageLimitExceeded" | "rateLimitExceeded"
                    ) =>
                    {
                        EndReason::UsageLimit {
                            resets_at: self.resets_at,
                        }
                    }
                    _ => EndReason::Error(
                        turn["error"]["message"]
                            .as_str()
                            .unwrap_or("Codex turn failed")
                            .into(),
                    ),
                };
                let end = self.end(reason);
                // A successful steer pays off the extra turn Loom counted. Always emit its
                // acknowledgement first, even if Codex finished while the reply was in flight.
                if self.pending_steer.load(Ordering::SeqCst) != 0 {
                    self.deferred_end = end;
                    vec![]
                } else {
                    end
                }
            }
            _ => vec![],
        }
    }
}

fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

impl LineHandler for Handler {
    fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return vec![AgentEvent::Raw {
                line: "Unrecognized Codex stdout record".into(),
            }];
        };
        if let Some(method) = v["method"].as_str() {
            if let Some(id) = v.get("id") {
                return self.request(id, method, &v["params"]);
            }
            return self.notification(method, &v["params"]);
        }
        let mut events = vec![];
        if let Some(id) = v["id"].as_u64() {
            if let Some(thread_id) = v.pointer("/result/thread/id").and_then(Value::as_str) {
                self.thread = thread_id.into();
                self.model = string(&v["result"], "model").into();
                events.push(AgentEvent::SessionStarted {
                    native_id: self.thread.clone(),
                    model: self.model.clone(),
                });
            }
            if self
                .pending_steer
                .compare_exchange(id, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                if v.get("result").is_some() && v.get("error").is_none() {
                    events.push(AgentEvent::MessageTaken { mid_turn: true });
                }
                events.append(&mut self.deferred_end);
            }
            let _ = self.replies.send((id, v));
        }
        events
    }

    fn eof(&mut self, _: Option<i32>, _: &[String]) -> Vec<AgentEvent> {
        if !self.deferred_end.is_empty() {
            return std::mem::take(&mut self.deferred_end);
        }
        if self.in_turn {
            self.end(EndReason::Error("Codex exited during the turn".into()))
        } else {
            vec![]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handler() -> Handler {
        let mut handler = Handler::new(mpsc::channel().0, Arc::new(Mutex::new(None)));
        handler.thread = "active".into();
        handler
    }

    #[test]
    fn usage_after_resume_counts_current_calls_once() {
        let mut h = handler();
        let sample = json!({"total":{"inputTokens":900,"cachedInputTokens":400,"outputTokens":80},
            "last":{"inputTokens":50,"cachedInputTokens":30,"outputTokens":6},"modelContextWindow":200000});
        h.tokens(&sample);
        h.tokens(&sample);
        h.tokens(&json!({"total":{"inputTokens":960,"cachedInputTokens":410,"outputTokens":89}}));
        let events = h.end(EndReason::Completed);
        let AgentEvent::Usage(u) = &events[0] else {
            panic!("no usage")
        };
        assert_eq!(
            (u.input, u.cache_read, u.output, u.cost_total_usd),
            (70, 40, 15, None)
        );
    }

    #[test]
    fn successful_steer_is_acknowledged_before_a_racing_completion() {
        for ok in [true, false] {
            let mut h = handler();
            h.pending_steer.store(42, Ordering::SeqCst);
            let premature = h.notification(
                "turn/completed",
                &json!({"threadId":"active","turn":{"status":"completed"}}),
            );
            assert!(premature.is_empty());
            let reply = if ok {
                json!({"id":42,"result":{"turnId":"running"}})
            } else {
                json!({"id":42,"error":{"message":"turn closed"}})
            };
            let events = h.line(&reply.to_string());
            assert_eq!(
                matches!(
                    events.first(),
                    Some(AgentEvent::MessageTaken { mid_turn: true })
                ),
                ok
            );
            assert!(matches!(events.last(), Some(AgentEvent::TurnEnded { .. })));
        }
    }

    #[test]
    fn other_threads_cannot_complete_this_turn_or_request_approval() {
        let mut h = handler();
        h.notification("turn/started", &json!({"threadId":"active"}));
        let params = json!({"threadId":"child","turn":{"status":"completed"}});
        assert!(h.notification("turn/completed", &params).is_empty());
        assert!(h.in_turn);
        assert!(
            h.request(&json!(5), "item/commandExecution/requestApproval", &params)
                .is_empty()
        );
        assert!(h.approvals.lock().unwrap().is_empty());
    }

    #[test]
    fn respects_the_decisions_offered_for_the_specific_approval() {
        let mut h = handler();
        let params = json!({"threadId":"active","availableDecisions":["accept","decline"]});
        let events = h.request(&json!(42), "item/commandExecution/requestApproval", &params);
        assert!(matches!(
            events.first(),
            Some(AgentEvent::PermissionRequested { .. })
        ));
        assert!(!h.approvals.lock().unwrap()["42"].allow_session);
        let only_cancel = json!({"threadId":"active","availableDecisions":["cancel"]});
        assert!(
            h.request(
                &json!(43),
                "item/commandExecution/requestApproval",
                &only_cancel
            )
            .is_empty()
        );
        assert!(!h.approvals.lock().unwrap().contains_key("43"));
    }

    #[test]
    fn exhausted_subscription_window_parks_with_reported_reset() {
        let mut h = handler();
        let events = h.limits(&json!({"limitId":"codex","primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":1234}}));
        assert!(
            matches!(events.first(), Some(AgentEvent::RateLimit {five_hour:Some(x), ..}) if *x == 1.0)
        );
        let events = h.notification("turn/completed",&json!({"threadId":"active","turn":{"status":"failed","error":{"codexErrorInfo":"usageLimitExceeded"}}}));
        assert!(matches!(
            events.last(),
            Some(AgentEvent::TurnEnded {
                reason: EndReason::UsageLimit {
                    resets_at: Some(1234)
                },
                ..
            })
        ));
    }
}
