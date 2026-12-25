//! Native read-only prompt improvement ("Depth Slip", Option A from t-0329).
//!
//! Runs Felix Rieseberg's 4-question Depth prompt in a stateless Hub-enforced read-only one-shot
//! using the active composer's model and effort, streaming live
//! phase words and tool receipts back to the UI without touching `conversation.jsonl`,
//! `dispatch.jsonl`, or any thread transcript.

use crate::coordinator::envelope::json_from_text;
use crate::model::{Item, Project, Settings, ThreadMeta, TranscriptItem};
use serde_json::Value;

/// Maximum read-only tool-use turns for a prompt-improvement run when confined to one root.
pub const MAX_TOOL_TURNS: u32 = 12;

/// Maximum recent tool receipts retained in live UI updates.
pub const MAX_RECEIPTS: usize = 4;

/// Fallback task text when `/better` is invoked with an empty prompt on an active conversation/thread.
pub const ACTIVE_TASK_FALLBACK: &str = "The task we are working on now, including my feedback so far in this chat.";

/// System prompt for the read-only Depth prompt-improvement helper (Felix Rieseberg's 4-question Depth prompt).
pub const DEPTH_SYSTEM: &str = r###"You are Loom's read-only prompt-improvement helper (`/better`).
You are strictly read-only: use only your read-only inspection tools (Read, Glob, Grep, ls). Never edit or write files, never commit, never execute the prompt, and never launch agents, servers, or apps.

First, without asking the user anything, find and read the real code, files, docs, and logs that the prompt touches so your answers rest on verified facts.
The user wants a deeper version of their task/plan request, not a bigger one.
Before rewriting it, answer these 4 Depth questions in 1–2 crisp lines each using concrete facts (exact file paths, symbols, counts, commands, and tools that exist in this repo):
1. What a top professional in this field would do here that the user is not asking for.
2. The rawest material they would start from instead of what has already been digested.
3. The specific methods and tools they would use.
4. What, other than you or the user, would show the result is right.

Then rewrite the user's prompt to ask for exactly that: the deeper version, not a bigger one. Keep the user's goal and voice, put the concrete facts in, and state what proves the result is right. Write it as the user's own request, ready to send as is.

Never carry out the prompt. Reply once by calling `loom_respond` with:
- `findings`: an array of 4 concise strings (one per Depth question, in order 1–4).
- `improved_prompt`: the rewritten prompt ready for the user to review, edit, and send."###;

/// Strict JSON schema for structured prompt-improvement replies via `loom_respond`.
pub const SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "findings": {
      "type": "array",
      "items": {"type": "string"},
      "minItems": 1,
      "maxItems": 4,
      "description": "Concise answers to the 4 Depth questions in order: (1) top-pro gap, (2) rawest material, (3) specific methods and tools, (4) external proof."
    },
    "improved_prompt": {
      "type": "string",
      "description": "The rewritten prompt, written in the user's voice and ready to review, edit, and send."
    }
  },
  "required": ["findings", "improved_prompt"],
  "additionalProperties": false
}"#;

/// Execution state of one read-only tool receipt in the Depth Slip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum ReceiptState {
    Running,
    Ok,
    Error,
}

/// One concise read-only tool receipt shown while the Depth helper runs.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ToolReceipt {
    pub id: String,
    pub tool: String,
    pub detail: String,
    pub state: ReceiptState,
}

/// Lifecycle state emitted from Hub to UI for a composer's Depth Slip.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub enum ImprovePhase {
    Running {
        phase: String,
        elapsed_secs: u64,
        tool_count: usize,
        receipts: Vec<ToolReceipt>,
    },
    Ready {
        improved: String,
        findings: Vec<String>,
        elapsed_secs: u64,
        tool_count: usize,
    },
    Failed {
        error: String,
    },
    Cleared,
}

/// Parsed outcome of a prompt-improvement one-shot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImproveResult {
    pub findings: Vec<String>,
    pub improved_prompt: String,
}

/// Parse a structured `loom_respond` prompt-improvement payload.
pub fn parse_result(v: &Value) -> Option<ImproveResult> {
    let obj = v.as_object()?;
    let improved = obj.get("improved_prompt")?.as_str()?.trim();
    if improved.is_empty() {
        return None;
    }
    let findings = obj
        .get("findings")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .take(4)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Some(ImproveResult { findings, improved_prompt: improved.to_owned() })
}

/// Fallback parser when a provider emits JSON or `<improved-prompt>` tags as plain text.
pub fn extract_from_text(text: &str) -> Option<ImproveResult> {
    if let Some(res) = json_from_text(text).as_ref().and_then(parse_result) {
        return Some(res);
    }
    let open = "<improved-prompt>";
    let close = "</improved-prompt>";
    let start = text.find(open)? + open.len();
    let end = text[start..].find(close)? + start;
    let improved = text[start..end].trim();
    if improved.is_empty() {
        return None;
    }
    let findings = extract_numbered_findings(&text[..start - open.len()]);
    Some(ImproveResult { findings, improved_prompt: improved.to_owned() })
}

fn extract_numbered_findings(preamble: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in preamble.lines() {
        let t = line.trim();
        let stripped = t
            .strip_prefix("1.")
            .or_else(|| t.strip_prefix("2."))
            .or_else(|| t.strip_prefix("3."))
            .or_else(|| t.strip_prefix("4."))
            .or_else(|| t.strip_prefix("(1)"))
            .or_else(|| t.strip_prefix("(2)"))
            .or_else(|| t.strip_prefix("(3)"))
            .or_else(|| t.strip_prefix("(4)"));
        if let Some(rest) = stripped {
            let item = rest.trim();
            if !item.is_empty() {
                out.push(item.to_owned());
            }
        }
        if out.len() >= 4 {
            break;
        }
    }
    out
}

/// Live plain-language phase words paired with the Depth Slip's Strand bar.
pub fn phase_words(tool_count: usize, writing: bool) -> &'static str {
    if writing {
        "Writing your improved prompt"
    } else if tool_count == 0 {
        "Reading project context"
    } else if tool_count <= 3 {
        "Reading your code and files"
    } else {
        "Answering the 4 Depth questions"
    }
}

/// Concise human-readable detail for one read-only tool receipt (e.g. `compose.rs`, `send_mode`).
pub fn tool_detail(tool: &str, input: &Value) -> String {
    let raw = input
        .get("path")
        .or_else(|| input.get("file_path"))
        .or_else(|| input.get("pattern"))
        .or_else(|| input.get("query"))
        .or_else(|| input.get("dir"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(raw) = raw else {
        return tool.to_ascii_lowercase();
    };
    let short = if raw.contains('/') {
        raw.rsplit('/').find(|seg| !seg.is_empty()).unwrap_or(raw)
    } else {
        raw
    };
    if short.chars().count() > 32 {
        let head: String = short.chars().take(31).collect();
        format!("{head}…")
    } else {
        short.to_owned()
    }
}

/// Short lowercase tool label for Depth Slip receipts (`read`, `grep`, `find`, `ls`).
pub fn short_tool_name(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "glob" | "find" => "find".into(),
        other => other.to_owned(),
    }
}

/// Assemble a read-only Thread prompt-improvement packet from thread metadata and recent transcript.
pub fn assemble_thread_body(
    project: &Project,
    _settings: &Settings,
    instructions: &str,
    thread: &ThreadMeta,
    transcript: &[TranscriptItem],
    draft: &str,
) -> String {
    let mut out = String::with_capacity(4_096);
    out.push_str(&format!("<project name=\"{}\" goal=\"{}\"/>\n", esc_attr(&project.name), esc_attr(&project.goal)));
    if !instructions.trim().is_empty() {
        out.push_str(&format!("<instructions>\n{}\n</instructions>\n", instructions.trim()));
    }
    out.push_str(&format!(
        "<thread id=\"{}\" title=\"{}\" state=\"{}\" cwd=\"{}\"/>\n",
        esc_attr(&thread.id),
        esc_attr(&thread.title),
        esc_attr(thread.display_state().label()),
        esc_attr(&thread.cwd),
    ));
    out.push_str("<recent_transcript>\n");
    let mut lines: Vec<String> = Vec::new();
    let mut budget = 6_000usize;
    for item in transcript.iter().rev().take(24) {
        let line = match &item.body {
            Item::User { text, .. } => format!("user: {}", clip_line(text, 600)),
            Item::Assistant { text } => format!("assistant: {}", clip_line(text, 600)),
            Item::Tool(tc) => format!("[tool {}: {}]", tc.tool, clip_line(&tc.detail, 120)),
            Item::Report(r) => format!("[report {:?}: {}]", r.status, clip_line(&r.text, 300)),
            Item::System { text, .. } => format!("[system: {}]", clip_line(text, 240)),
            Item::Permission(_) | Item::Handoff { .. } | Item::Local { .. } | Item::Unknown(_) => continue,
        };
        if !lines.is_empty() && line.len() > budget {
            break;
        }
        budget = budget.saturating_sub(line.len());
        lines.push(line);
    }
    for line in lines.into_iter().rev() {
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("</recent_transcript>\n");
    let task = if draft.trim().is_empty() { ACTIVE_TASK_FALLBACK } else { draft.trim() };
    out.push_str(&format!("<prompt_to_improve>\n{task}\n</prompt_to_improve>\n"));
    out
}

fn esc_attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

fn clip_line(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        let head: String = trimmed.chars().take(max_chars).collect();
        format!("{head}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_result_handles_structured_json_and_rejects_empty_prompt() {
        let ok = parse_result(&json!({
            "findings": ["Gap 1", "Raw 2", "Method 3", "Proof 4"],
            "improved_prompt": "Check compose.rs directly."
        }))
        .unwrap();
        assert_eq!(ok.findings.len(), 4);
        assert_eq!(ok.improved_prompt, "Check compose.rs directly.");

        assert!(parse_result(&json!({"findings": ["x"], "improved_prompt": "   "})).is_none());
        assert!(parse_result(&json!({"findings": ["x"]})).is_none());
    }

    #[test]
    fn extract_from_text_falls_back_to_improved_prompt_tags() {
        let raw = "1. Check runtime errors\n2. Read compose.rs\n3. Run headless tests\n4. cargo test -p loom-app\n\n<improved-prompt>\nMake composer errors name the cause and next step.\n</improved-prompt>";
        let res = extract_from_text(raw).unwrap();
        assert_eq!(res.findings.len(), 4);
        assert_eq!(res.findings[0], "Check runtime errors");
        assert_eq!(res.improved_prompt, "Make composer errors name the cause and next step.");
    }

    #[test]
    fn phase_words_progress_from_context_to_files_to_depth_to_writing() {
        assert_eq!(phase_words(0, false), "Reading project context");
        assert_eq!(phase_words(1, false), "Reading your code and files");
        assert_eq!(phase_words(3, false), "Reading your code and files");
        assert_eq!(phase_words(4, false), "Answering the 4 Depth questions");
        assert_eq!(phase_words(4, true), "Writing your improved prompt");
        assert_eq!(phase_words(0, true), "Writing your improved prompt");
    }

    #[test]
    fn tool_detail_extracts_basename_and_clips_long_queries() {
        assert_eq!(tool_detail("Read", &json!({"path": "crates/loom-app/src/compose.rs"})), "compose.rs");
        assert_eq!(tool_detail("Grep", &json!({"pattern": "send_mode"})), "send_mode");
        let long = "a".repeat(40);
        let detail = tool_detail("Grep", &json!({"pattern": long}));
        assert!(detail.ends_with('…') && detail.chars().count() == 32);
        assert_eq!(tool_detail("Ls", &json!({})), "ls");
    }

    #[test]
    fn assemble_thread_body_includes_transcript_and_empty_draft_fallback() {
        let project = Project { name: "Loom".into(), goal: "Build Loom".into(), ..Project::default() };
        let settings = Settings::default();
        let thread = ThreadMeta { id: "t-0001".into(), title: "Fix errors".into(), cwd: "/tmp/wt".into(), ..ThreadMeta::default() };
        let transcript = vec![TranscriptItem {
            n: 1,
            ts: 1,
            body: Item::Assistant { text: "Checked compose.rs".into() },
        }];
        let with_draft = assemble_thread_body(&project, &settings, "Stay concise", &thread, &transcript, "tighten copy");
        assert!(with_draft.contains("Checked compose.rs") && with_draft.contains("tighten copy"));
        let fallback = assemble_thread_body(&project, &settings, "", &thread, &transcript, "   ");
        assert!(fallback.contains(ACTIVE_TASK_FALLBACK));
    }
}
