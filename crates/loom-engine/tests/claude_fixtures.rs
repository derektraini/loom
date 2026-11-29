//! L0: the pure parser against streams captured from the real CLI (`fixtures/claude/`), plus
//! hand-written lines for shapes that cannot be captured on demand.

use loom_engine::claude::ClaudeParser;
use loom_engine::{AgentEvent, Block, EndReason};
use serde_json::{Value, json};

fn fixture(what: &str) -> Vec<String> {
    let path = format!("{}/../../fixtures/claude/claude-2.1.326-{what}.stream.jsonl", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}")).lines().map(str::to_string).collect()
}

fn parse(lines: &[String]) -> (Vec<AgentEvent>, ClaudeParser) {
    let mut parser = ClaudeParser::new();
    let events = lines.iter().flat_map(|l| parser.feed_line(l)).collect();
    (events, parser)
}

fn ends(events: &[AgentEvent]) -> Vec<(EndReason, String, Option<Value>)> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TurnEnded { reason, final_text, structured } => Some((reason.clone(), final_text.clone(), structured.clone())),
            _ => None,
        })
        .collect()
}

fn usages(events: &[AgentEvent]) -> Vec<loom_engine::TurnUsage> {
    events.iter().filter_map(|e| if let AgentEvent::Usage(u) = e { Some(u.clone()) } else { None }).collect()
}

fn count(events: &[AgentEvent], pred: impl Fn(&AgentEvent) -> bool) -> usize {
    events.iter().filter(|e| pred(e)).count()
}

#[test]
fn every_capture_parses_without_raw_lines_and_one_end_per_result() {
    let dir = format!("{}/../../fixtures/claude", env!("CARGO_MANIFEST_DIR"));
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".stream.jsonl") {
            continue;
        }
        seen += 1;
        let lines: Vec<String> = std::fs::read_to_string(entry.path()).unwrap().lines().map(str::to_string).collect();
        let (events, parser) = parse(&lines);
        let raw: Vec<_> = events.iter().filter(|e| matches!(e, AgentEvent::Raw { .. })).collect();
        assert!(raw.is_empty(), "{name}: unexpected Raw events {raw:?}");
        let results = lines.iter().filter(|l| l.contains("\"type\":\"result\"")).count();
        assert_eq!(ends(&events).len(), results, "{name}");
        assert_eq!(parser.turns_ended() as usize, results, "{name}");
        assert!(!parser.in_turn(), "{name}: every captured turn finished");
        // A Usage event is immediately followed by its TurnEnded.
        for (i, e) in events.iter().enumerate() {
            if matches!(e, AgentEvent::Usage(_)) {
                assert!(matches!(events[i + 1], AgentEvent::TurnEnded { .. }), "{name}");
            }
        }
        assert_eq!(count(&events, |e| matches!(e, AgentEvent::Exited { .. })), 0, "{name}: Exited comes from the process layer");
    }
    assert!(seen >= 8, "expected the captured fixtures, found {seen}");
}

#[test]
fn oneshot_pong_maps_to_the_exact_event_sequence() {
    let (events, _) = parse(&fixture("oneshot-pong"));
    assert_eq!(
        events,
        vec![
            AgentEvent::SessionStarted { native_id: "d74a8bc3-a92f-4aff-9e1c-167c777be7eb".into(), model: "claude-haiku-5-5".into() },
            AgentEvent::TurnStarted,
            AgentEvent::TextDelta { block: 0, text: "PONG".into() },
            AgentEvent::Message { blocks: vec![Block::Text { text: "PONG".into() }] },
            AgentEvent::RateLimit { status: "allowed".into(), resets_at: Some(1795956000), five_hour: Some(0.02), seven_day: Some(0.06), five_hour_resets_at: Some(1795956000), seven_day_resets_at: Some(1796328000) },
            AgentEvent::Usage(loom_engine::TurnUsage {
                input: 2,
                output: 5,
                cache_read: 649,
                cache_write: 3570,
                cost_total_usd: Some(0.00072319),
                context_window: Some(1_000_000),
                model: Some("claude-haiku-5-5".into()),
            }),
            AgentEvent::TurnEnded { reason: EndReason::Completed, final_text: "PONG".into(), structured: None },
        ]
    );
}

#[test]
fn json_schema_turn_streams_structured_deltas_and_hides_the_tool() {
    let (events, _) = parse(&fixture("oneshot-schema"));
    let streamed: String = events.iter().filter_map(|e| if let AgentEvent::StructuredDelta { partial_json } = e { Some(partial_json.as_str()) } else { None }).collect();
    assert!(streamed.starts_with("{\"say\": \"2"), "say streams first: {streamed}");
    let expected = json!({"say": "2 + 2 equals 4.", "actions": []});
    assert_eq!(serde_json::from_str::<Value>(&streamed).unwrap(), expected);
    assert_eq!(ends(&events), vec![(EndReason::Completed, "{\"say\":\"2 + 2 equals 4.\",\"actions\":[]}".to_string(), Some(expected.clone()))]);
    // StructuredOutput is plumbing: present in the authoritative message, never a tool pill.
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::ToolStarted { .. } | AgentEvent::ToolFinished { .. })), 0);
    assert!(events.contains(&AgentEvent::Message { blocks: vec![Block::ToolUse { id: "toolu_017wVh6ML3HrwinqhDHXCR1T".into(), name: "StructuredOutput".into(), input: expected }] }));
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::TextDelta { .. })), 0);
}

#[test]
fn permission_round_trip_two_turns_one_process() {
    let (events, _) = parse(&fixture("permission-allow-session"));
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::SessionStarted { .. })), 1, "one process, one SessionStarted");
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::TurnStarted)), 2);
    let perms: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::PermissionRequested { req, tool, input, description, session_rule } => Some((req, tool, input, description, session_rule)),
            _ => None,
        })
        .collect();
    assert_eq!(perms.len(), 2);
    let (req, tool, input, description, rule) = &perms[0];
    assert_eq!(req.as_str(), "021b94d1-10af-45d2-976a-e94dc2b33b28");
    assert_eq!(tool.as_str(), "Bash");
    assert_eq!(input["command"], "echo hello-probe > probe.txt");
    assert_eq!(description.as_str(), "Write hello-probe text into probe.txt");
    // The CLI suggested this rule for localSettings; Loom re-targets it at the session.
    assert_eq!(
        (**rule).clone().unwrap(),
        json!({"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "echo hello-probe *"}], "behavior": "allow", "destination": "session"})
    );
    let started: Vec<_> = events.iter().filter_map(|e| if let AgentEvent::ToolStarted { id, name, .. } = e { Some((id.clone(), name.clone())) } else { None }).collect();
    assert_eq!(started.len(), 2);
    assert!(started.iter().all(|(_, name)| name == "Bash"));
    let finished: Vec<_> = events.iter().filter_map(|e| if let AgentEvent::ToolFinished { id, is_error, excerpt } = e { Some((id.clone(), *is_error, excerpt.clone())) } else { None }).collect();
    assert_eq!(finished.iter().map(|f| f.0.clone()).collect::<Vec<_>>(), started.iter().map(|s| s.0.clone()).collect::<Vec<_>>());
    assert!(finished.iter().all(|(_, is_error, excerpt)| !is_error && excerpt == "(Bash completed with no output)"));
    // Order within turn 1: tool call, prompt, tool result, answer.
    let pos = |pred: &dyn Fn(&AgentEvent) -> bool| events.iter().position(pred).unwrap();
    let (a, b, c) = (
        pos(&|e| matches!(e, AgentEvent::ToolStarted { .. })),
        pos(&|e| matches!(e, AgentEvent::PermissionRequested { .. })),
        pos(&|e| matches!(e, AgentEvent::ToolFinished { .. })),
    );
    assert!(a < b && b < c);
    assert_eq!(ends(&events).iter().map(|e| (e.0.clone(), e.1.as_str())).collect::<Vec<_>>(), vec![(EndReason::Completed, "DONE"), (EndReason::Completed, "DONE2")]);
    // A2: per-turn tokens, cumulative cost exactly as reported (never a delta).
    let u = usages(&events);
    assert_eq!((u[0].input, u[0].output, u[0].cache_read, u[0].cache_write), (4, 98, 11722, 907));
    assert_eq!((u[1].input, u[1].output, u[1].cache_read, u[1].cache_write), (4, 94, 12928, 243));
    assert_eq!((u[0].cost_total_usd, u[1].cost_total_usd), (Some(0.00034802), Some(0.000704)));
}

#[test]
fn auto_denied_tool_calls_surface_as_permission_denied() {
    let (events, _) = parse(&fixture("permission-denied"));
    let denied: Vec<_> = events.iter().filter_map(|e| if let AgentEvent::PermissionDenied { tool, detail } = e { Some((tool.as_str(), detail.as_str())) } else { None }).collect();
    assert_eq!(denied.len(), 2);
    assert!(denied.iter().all(|(tool, detail)| *tool == "Bash" && detail.contains("needs approval")));
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::PermissionRequested { .. })), 0);
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::ToolFinished { is_error: true, .. })), 2);
    // Empty thinking deltas / blocks carry nothing and are dropped.
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::ThinkingDelta { .. })), 0);
    assert!(events.iter().all(|e| !matches!(e, AgentEvent::Message { blocks } if blocks.is_empty())));
    assert_eq!(ends(&events).len(), 2);
    assert!(ends(&events).iter().all(|e| e.0 == EndReason::Completed));
}

#[test]
fn interrupted_turn_is_interrupted_not_an_error() {
    let (events, mut parser) = parse(&fixture("interrupt"));
    assert!(count(&events, |e| matches!(e, AgentEvent::TextDelta { .. })) >= 1);
    let end = ends(&events);
    assert_eq!(end.len(), 1);
    assert_eq!(end[0].0, EndReason::Interrupted, "is_error + error_during_execution, but terminal_reason says aborted");
    assert!(end[0].1.starts_with("1\n2\n3"), "partial text is kept as the final text: {:?}", end[0].1);
    let u = usages(&events);
    assert_eq!((u[0].input, u[0].output), (0, 0), "an aborted turn reports no tokens of its own");
    assert_eq!(u[0].cost_total_usd, Some(0.00070239), "but the cumulative cost still moved");
    // The process exits 1 afterwards; that must not synthesize another turn end.
    assert!(parser.finish(Some(1), &[], false).is_empty());
}

#[test]
fn resumed_process_reports_the_same_session_and_a_growing_cost() {
    let (first, _) = parse(&fixture("permission-allow-session"));
    let (events, _) = parse(&fixture("resume-second-process"));
    assert_eq!(events[0], AgentEvent::SessionStarted { native_id: "67abde39-123c-4005-8e49-b3790b1cfff4".into(), model: "claude-haiku-5-5".into() });
    assert!(matches!(&first[0], AgentEvent::SessionStarted { native_id, .. } if native_id == "67abde39-123c-4005-8e49-b3790b1cfff4"));
    assert_eq!(ends(&events), vec![(EndReason::Completed, "probe.txt".to_string(), None)]);
    let before = usages(&first).last().unwrap().cost_total_usd.unwrap();
    let after = usages(&events)[0].cost_total_usd.unwrap();
    assert_eq!(after, 0.00155359);
    assert!(after > before, "total_cost_usd keeps growing across --resume ({before} -> {after})");
}

#[test]
fn ask_user_question_arrives_as_a_permission_request_without_a_rule() {
    let (events, _) = parse(&fixture("s7-askuserquestion"));
    let asked: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::PermissionRequested { tool, input, session_rule, .. } => Some((tool.as_str(), input, session_rule)),
            _ => None,
        })
        .collect();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, "AskUserQuestion");
    assert_eq!(asked[0].1["questions"][0]["options"][1]["label"], "Blue");
    assert_eq!(*asked[0].2, None);
    assert_eq!(ends(&events)[0].1, "CHOICE=Blue");
}

#[test]
fn auto_mode_capture_has_tools_but_no_prompts() {
    let (events, _) = parse(&fixture("s6-auto-mode"));
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::PermissionRequested { .. } | AgentEvent::PermissionDenied { .. })), 0);
    let names: Vec<_> = events.iter().filter_map(|e| if let AgentEvent::ToolStarted { name, .. } = e { Some(name.as_str()) } else { None }).collect();
    assert_eq!(names, vec!["Write", "Bash", "Bash"]);
    assert_eq!(count(&events, |e| matches!(e, AgentEvent::ToolFinished { is_error: false, .. })), 3);
}

// ---- shapes written by hand -------------------------------------------------------------------

fn feed(parser: &mut ClaudeParser, v: Value) -> Vec<AgentEvent> {
    parser.feed_line(&v.to_string())
}

fn init() -> Value {
    json!({"type": "system", "subtype": "init", "session_id": "s", "model": "claude-haiku-5-5"})
}

#[test]
fn failed_resume_ends_the_turn_with_the_cli_error_and_no_usage() {
    // Captured from `claude --resume <unknown id>` (no init line, exit 1).
    let line = r#"{"type":"result","subtype":"error_during_execution","duration_ms":0,"duration_api_ms":0,"is_error":true,"num_turns":0,"stop_reason":null,"session_id":"11111111-2222-4333-8444-555555555555","total_cost_usd":0,"usage":{"input_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":0},"modelUsage":{},"permission_denials":[],"errors":["No conversation found with session ID: 11111111-2222-4333-8444-555555555555"],"result_index":0}"#;
    let mut p = ClaudeParser::new();
    assert_eq!(
        p.feed_line(line),
        vec![AgentEvent::TurnEnded {
            reason: EndReason::Error("No conversation found with session ID: 11111111-2222-4333-8444-555555555555".into()),
            final_text: String::new(),
            structured: None
        }]
    );
}

#[test]
fn is_error_beats_subtype_success() {
    let mut p = ClaudeParser::new();
    feed(&mut p, init());
    let ev = feed(&mut p, json!({"type": "result", "subtype": "success", "is_error": true, "result": "API Error: 500", "terminal_reason": "model_error",
        "total_cost_usd": 0.01, "usage": {"input_tokens": 1, "output_tokens": 0}, "modelUsage": {"claude-haiku-5-5": {"contextWindow": 200000, "costUSD": 0.01}}}));
    assert!(matches!(&ev[0], AgentEvent::Usage(u) if u.cost_total_usd == Some(0.01) && u.context_window == Some(200000)));
    assert_eq!(ev[1], AgentEvent::TurnEnded { reason: EndReason::Error("API Error: 500".into()), final_text: "API Error: 500".into(), structured: None });
}

#[test]
fn a_real_mid_turn_steer_is_one_turn_with_the_message_taken_inside_it() {
    // Captured 2026-11-29 from claude 2.1.326 with `--replay-user-messages`: a second message
    // was written while `sleep 6` ran; the CLI took it after that tool's result and the reply
    // ("Done. BANANA") obeyed it. One `result`, so one turn.
    let (events, parser) = parse(&fixture("replay-steer"));
    let taken: Vec<bool> = events.iter().filter_map(|e| if let AgentEvent::MessageTaken { mid_turn } = e { Some(*mid_turn) } else { None }).collect();
    assert_eq!(taken, [false, true], "the first message starts the turn; the second is folded into it");
    let tool_done = events.iter().position(|e| matches!(e, AgentEvent::ToolFinished { .. })).unwrap();
    let steer = events.iter().position(|e| matches!(e, AgentEvent::MessageTaken { mid_turn: true })).unwrap();
    assert!(steer > tool_done, "taken at the tool boundary");
    let ended = ends(&events);
    assert_eq!(ended.len(), 1);
    assert!(matches!(&ended[0], (EndReason::Completed, final_text, _) if final_text.contains("BANANA")), "{:?}", ended[0]);
    assert_eq!(parser.turns_ended(), 1);
}

#[test]
fn a_replayed_user_message_says_whether_it_was_taken_mid_turn() {
    // Shapes from a live run of 2.1.326 with `--replay-user-messages` (phase 2 spike): the echo
    // of the message that starts a turn arrives before any output; the echo of a message sent
    // mid-turn arrives after a tool result, inside the same turn, and no `result` follows it.
    let replay = |text: &str| json!({"type": "user", "isReplay": true, "parent_tool_use_id": null, "message": {"role": "user", "content": [{"type": "text", "text": text}]}});
    let mut p = ClaudeParser::new();
    feed(&mut p, init());
    assert_eq!(feed(&mut p, replay("start the task")), vec![AgentEvent::MessageTaken { mid_turn: false }]);
    feed(&mut p, json!({"type": "assistant", "message": {"id": "m1", "role": "assistant", "content": [{"type": "tool_use", "id": "tu1", "name": "Bash", "input": {"command": "sleep 12"}}]}}));
    feed(&mut p, json!({"type": "user", "parent_tool_use_id": null, "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "tu1", "content": "ok", "is_error": false}]}}));
    assert_eq!(feed(&mut p, replay("also say BANANA")), vec![AgentEvent::MessageTaken { mid_turn: true }]);
    feed(&mut p, json!({"type": "result", "subtype": "success", "is_error": false, "result": "Done. BANANA"}));
    // After the turn ended, the next echo is the start of a new turn again.
    feed(&mut p, init());
    assert_eq!(feed(&mut p, replay("next")), vec![AgentEvent::MessageTaken { mid_turn: false }]);
}

#[test]
fn usage_limit_is_detected_from_the_rate_limit_event_or_the_text() {
    let mut p = ClaudeParser::new();
    feed(&mut p, init());
    let rl = feed(&mut p, json!({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected", "resetsAt": 1800000000i64,
        "unifiedWindows": {"five_hour": {"utilization": 1.0}, "seven_day": {"utilization": 0.4}}}}));
    assert_eq!(rl, vec![AgentEvent::RateLimit { status: "rejected".into(), resets_at: Some(1800000000), five_hour: Some(1.0), seven_day: Some(0.4), five_hour_resets_at: None, seven_day_resets_at: None }]);
    let ev = feed(&mut p, json!({"type": "result", "subtype": "success", "is_error": true, "result": "something went wrong", "total_cost_usd": 0.5}));
    assert!(matches!(ev.last().unwrap(), AgentEvent::TurnEnded { reason: EndReason::UsageLimit { resets_at: Some(1800000000) }, .. }));

    // No event at all: the text alone, including the legacy `|<epoch>` suffix.
    let mut p = ClaudeParser::new();
    let ev = feed(&mut p, json!({"type": "result", "subtype": "success", "is_error": true, "result": "Claude AI usage limit reached|1799999999", "total_cost_usd": 0.5}));
    assert!(matches!(ev.last().unwrap(), AgentEvent::TurnEnded { reason: EndReason::UsageLimit { resets_at: Some(1799999999) }, .. }));
    let mut p = ClaudeParser::new();
    let ev = feed(&mut p, json!({"type": "result", "subtype": "success", "is_error": true, "result": "You've hit your limit", "api_error_status": 429, "total_cost_usd": 0.5}));
    assert!(matches!(ev.last().unwrap(), AgentEvent::TurnEnded { reason: EndReason::UsageLimit { resets_at: None }, .. }));

    // An `allowed` event followed by an unrelated error, or transient API throttling, is just an error.
    for text in ["API Error: 500", "API Error: 429 rate limit exceeded, retry shortly"] {
        let mut p = ClaudeParser::new();
        feed(&mut p, json!({"type": "rate_limit_event", "rate_limit_info": {"status": "allowed", "resetsAt": 1}}));
        let ev = feed(&mut p, json!({"type": "result", "subtype": "success", "is_error": true, "result": text, "api_error_status": 429, "total_cost_usd": 0.5}));
        assert!(matches!(ev.last().unwrap(), AgentEvent::TurnEnded { reason: EndReason::Error(_), .. }), "{text}");
    }
}

#[test]
fn max_turns_and_other_error_subtypes() {
    let mut p = ClaudeParser::new();
    let ev = feed(&mut p, json!({"type": "result", "subtype": "error_max_turns", "is_error": true, "total_cost_usd": 0.1}));
    assert!(matches!(ev.last().unwrap(), AgentEvent::TurnEnded { reason: EndReason::MaxTurns, .. }));
    let ev = feed(&mut p, json!({"type": "result", "subtype": "error_max_budget_usd", "is_error": false, "total_cost_usd": 0.25}));
    assert!(matches!(ev.last().unwrap(), AgentEvent::TurnEnded { reason: EndReason::Error(t), .. } if t == "error_max_budget_usd"));
}

#[test]
fn unknown_and_malformed_lines_become_raw() {
    let mut p = ClaudeParser::new();
    for line in ["not json at all", "{\"type\":\"brand_new_thing\",\"x\":1}", "{\"no_type\":true}", "[1,2,3]", "{\"type\":\"system\",\"subtype\":\"compact_boundary\"}"] {
        assert_eq!(p.feed_line(line), vec![AgentEvent::Raw { line: line.to_string() }], "{line}");
    }
    // Control traffic that is not a tool prompt is left for the session layer.
    let other = json!({"type": "control_request", "request_id": "r", "request": {"subtype": "hook_callback"}}).to_string();
    assert_eq!(p.feed_line(&other), vec![AgentEvent::Raw { line: other.clone() }]);
    let cancel = json!({"type": "control_cancel_request", "request_id": "r"}).to_string();
    assert_eq!(p.feed_line(&cancel), vec![AgentEvent::Raw { line: cancel.clone() }]);
    // Successful acknowledgements are dropped, failures are kept for the log.
    assert!(feed(&mut p, json!({"type": "control_response", "response": {"subtype": "success", "request_id": "int-1"}})).is_empty());
    assert_eq!(feed(&mut p, json!({"type": "control_response", "response": {"subtype": "error", "request_id": "x", "error": "nope"}})).len(), 1);
}

#[test]
fn bookkeeping_lines_of_a_non_isolated_session_are_dropped_quietly() {
    // Seen from real thread sessions (user settings loaded), several times per session.
    let mut p = ClaudeParser::new();
    for line in [
        json!({"type": "system", "subtype": "session_title_changed", "title": "loom smoke", "session_id": "s"}),
        json!({"type": "system", "subtype": "commands_changed", "commands": [{"name": "find-skills", "description": "..."}]}),
        json!({"type": "system", "subtype": "status", "status": "requesting"}),
        json!({"type": "system", "subtype": "thinking_tokens", "estimated_tokens": 50}),
    ] {
        assert!(feed(&mut p, line.clone()).is_empty(), "{line}");
    }
}

#[test]
fn subagent_traffic_is_not_mixed_into_the_transcript() {
    let mut p = ClaudeParser::new();
    feed(&mut p, init());
    let delta = json!({"type": "stream_event", "parent_tool_use_id": "toolu_1", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "inner"}}});
    assert!(feed(&mut p, delta).is_empty());
    let msg = json!({"type": "assistant", "parent_tool_use_id": "toolu_1", "message": {"id": "m", "content": [{"type": "text", "text": "inner"}]}});
    assert!(feed(&mut p, msg).is_empty());
}

#[test]
fn tool_results_with_part_lists_and_long_output() {
    let mut p = ClaudeParser::new();
    feed(&mut p, init());
    let long = "x".repeat(5000);
    let ev = feed(&mut p, json!({"type": "user", "message": {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "line one"}, {"type": "image"}, {"type": "text", "text": "line two"}]},
        {"type": "tool_result", "tool_use_id": "t2", "is_error": true, "content": long},
        {"type": "text", "text": "[Request interrupted by user]"}
    ]}}));
    assert_eq!(ev.len(), 2);
    assert_eq!(ev[0], AgentEvent::ToolFinished { id: "t1".into(), is_error: false, excerpt: "line one\n[image]\nline two".into() });
    assert!(matches!(&ev[1], AgentEvent::ToolFinished { id, is_error: true, excerpt } if id == "t2" && excerpt.chars().count() == 1201 && excerpt.ends_with('…')));
}

#[test]
fn text_and_thinking_blocks_of_one_message_arrive_as_separate_lines() {
    let mut p = ClaudeParser::new();
    feed(&mut p, init());
    let think = feed(&mut p, json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "hmm"}}}));
    assert_eq!(think, vec![AgentEvent::ThinkingDelta { block: 0, text: "hmm".into() }]);
    let a = feed(&mut p, json!({"type": "assistant", "message": {"id": "m1", "content": [{"type": "thinking", "thinking": "hmm"}]}}));
    assert_eq!(a, vec![AgentEvent::Message { blocks: vec![Block::Thinking { text: "hmm".into() }] }]);
    feed(&mut p, json!({"type": "assistant", "message": {"id": "m1", "content": [{"type": "text", "text": "part one. "}]}}));
    feed(&mut p, json!({"type": "assistant", "message": {"id": "m1", "content": [{"type": "text", "text": "part two."}]}}));
    // No `result` text: the final text falls back to the last message's text.
    let ev = feed(&mut p, json!({"type": "result", "subtype": "success", "is_error": false, "total_cost_usd": 0.1}));
    assert_eq!(ev.last().unwrap(), &AgentEvent::TurnEnded { reason: EndReason::Completed, final_text: "part one. part two.".into(), structured: None });
}

#[test]
fn session_started_is_emitted_once_per_process_turn_started_every_turn() {
    let mut p = ClaudeParser::new();
    assert_eq!(feed(&mut p, init()).len(), 2);
    feed(&mut p, json!({"type": "result", "subtype": "success", "is_error": false, "result": "a", "total_cost_usd": 0.1}));
    assert_eq!(feed(&mut p, init()), vec![AgentEvent::TurnStarted]);
    // A changed model (e.g. a fallback) is announced again.
    let changed = feed(&mut p, json!({"type": "system", "subtype": "init", "session_id": "s", "model": "claude-sonnet-5-5"}));
    assert_eq!(changed[0], AgentEvent::SessionStarted { native_id: "s".into(), model: "claude-sonnet-5-5".into() });
}

#[test]
fn process_death_mid_turn_synthesizes_exactly_one_error_end() {
    let mut p = ClaudeParser::new();
    feed(&mut p, init());
    feed(&mut p, json!({"type": "assistant", "message": {"id": "m1", "content": [{"type": "text", "text": "half an answer"}]}}));
    let ev = p.finish(Some(3), &["warming up".into(), "fatal: boom".into(), "  ".into()], false);
    assert_eq!(
        ev,
        vec![AgentEvent::TurnEnded {
            reason: EndReason::Error("process exited (code 3) before the turn finished: fatal: boom".into()),
            final_text: "half an answer".into(),
            structured: None
        }]
    );
    assert!(p.finish(Some(3), &[], false).is_empty(), "only once");
    // Killed by a signal, and a message that was sent but never even started a turn.
    let mut p = ClaudeParser::new();
    let ev = p.finish(None, &[], true);
    assert!(matches!(&ev[0], AgentEvent::TurnEnded { reason: EndReason::Error(t), .. } if t == "process exited (killed by a signal) before the turn finished"));
}
