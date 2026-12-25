//! Post-failure "What was missing?" diagnostic matcher, optional 1-shot AI schema, and
//! idempotent 1-click fix / atomic undo payloads (Option 1A from t-0418).
//!
//! Runs a deterministic local matcher (< 5 ms, $0) over `setup.log`, failed tool stderr,
//! stall cause, and `harness_issues` (`friction.jsonl`), returning at most 2 top fixes.
//! Every fix (`setup_cmd`, `instructions.md`, `memory/pitfalls.md`, `principles.json`) is
//! idempotent on repeat application and carries an exact atomic `DiagnosticUndo` snapshot.

use crate::model::{FrictionEntry, INSTRUCTIONS_LIMIT, Project, Repo, ThreadMeta, TranscriptItem};
use crate::principles::{PrincipleSource, PrinciplesRegistry, discover_repo_candidates, extract_digest};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

/// Cap on fixes rendered in `thread-notices` so the failure surface stays scannable (Safeguard #1).
pub const MAX_FIXES: usize = 2;

/// Maximum bytes read from `setup.log` or failed tool stderr for local matching / AI prompt.
pub const MAX_LOG_SCAN_BYTES: usize = 8_192;

/// System prompt for the optional 1-shot AI post-failure diagnosis.
pub const DIAGNOSTIC_SYSTEM: &str = r###"You are Loom's post-failure context diagnostic helper ("What was missing?").
Given a failed or stalled worker thread's failure reason, setup.log excerpt, failed tool stderr, stall cause, and harness issues, identify at most 2 concrete project-level fixes that prevent this failure from recurring in future threads.

Only propose fixes from these 4 structured targets:
- `setup_cmd`: add a missing dependency/bootstrap command to a repository's worktree `setup_cmd` (e.g. `npm ci`, `uv sync`, `bundle install`).
- `instructions_append`: add one crisp standing operational rule to `instructions.md`.
- `memory_pitfall`: record a reusable pitfall in `memory/pitfalls.md` (with title, content, and optional path globs).
- `link_principle`: link an existing constitutional repo doc (e.g. `DESIGN.md`, `THREAT_MODEL.md`) into Lasting Principles.

Keep every explanation under 2 sentences, every `rail_hint` under 56 characters, and never invent file paths or repo names not present in the context. Return valid JSON matching the schema."###;

/// Strict JSON schema for 1-shot AI diagnosis replies.
pub const DIAGNOSTIC_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "fixes": {
      "type": "array",
      "maxItems": 2,
      "items": {
        "type": "object",
        "properties": {
          "kind": { "type": "string", "enum": ["setup_cmd", "instructions_append", "memory_pitfall", "link_principle"] },
          "headline": { "type": "string" },
          "explanation": { "type": "string" },
          "rail_hint": { "type": "string" },
          "repo": { "type": "string" },
          "command": { "type": "string" },
          "rule": { "type": "string" },
          "title": { "type": "string" },
          "content": { "type": "string" },
          "paths": { "type": "array", "items": { "type": "string" } },
          "rel_path": { "type": "string" }
        },
        "required": ["kind", "headline", "explanation", "rail_hint"],
        "additionalProperties": false
      }
    }
  },
  "required": ["fixes"],
  "additionalProperties": false
}"#;

/// Whether a diagnostic came from the deterministic local matcher (< 5 ms) or optional 1-shot AI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticTier {
    Local,
    Ai,
}

/// Structured mutation payload applied by 1-click Apply / Apply & Resume.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FixTarget {
    SetupCmd { repo: String, command: String },
    InstructionsAppend { rule: String },
    MemoryPitfall { title: String, content: String, paths: Vec<String> },
    LinkPrinciple { repo: String, rel_path: String, title: String },
}

/// One actionable post-failure fix rendered in `thread-notices`, Right Rail, or Tooling notes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticFix {
    pub id: String,
    pub headline: String,
    pub explanation: String,
    pub target_badge: String,
    pub patch_location: String,
    pub patch_preview: String,
    pub apply_resume_label: String,
    pub rail_hint: String,
    pub target: FixTarget,
}

/// Per-thread diagnostic state sent to the UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadDiagnostic {
    pub tid: String,
    pub tier: DiagnosticTier,
    pub elapsed_ms: u64,
    pub fixes: Vec<DiagnosticFix>,
    #[serde(default)]
    pub ai_pending: bool,
    #[serde(default)]
    pub ai_error: Option<String>,
    pub failure_sig: String,
}

/// Surgical Undo payload enabling instant 1-click Undo from the toast without clobbering
/// unrelated writes made after Apply (Safeguards #2 & #5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiagnosticUndo {
    SetupCmd {
        repo: String,
        added_command: String,
        #[serde(default)]
        prev_setup: String,
    },
    Instructions { added_line: String },
    MemoryPitfall { title: String, added_section: String, created_file: bool },
    Principles { expected: Box<crate::principles::PrincipleEntry> },
    /// No target mutation to revert (used when restoring only a dismissed tooling note).
    None,
}

/// Diagnostic commands grouped under `Command::Diagnostic`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiagnosticOp {
    /// Apply a 1-click fix idempotently (optionally resuming `tid` and/or dismissing `friction_entry`).
    Apply {
        tid: Option<String>,
        fix: Box<DiagnosticFix>,
        resume: bool,
        friction_entry: Option<FrictionEntry>,
    },
    /// Atomically undo a previously applied fix (and optionally restore a dismissed tooling note
    /// and clear any Apply-created dismissal on `tid`).
    Undo {
        #[serde(default)]
        tid: Option<String>,
        undo: Box<DiagnosticUndo>,
        restore_friction: Option<FrictionEntry>,
    },
    /// Dismiss the diagnostic card for `tid` for its current `failure_sig`.
    Dismiss {
        tid: String,
        failure_sig: String,
    },
    /// Trigger an optional 1-shot AI diagnosis for a failed or stalled thread.
    RunAi {
        tid: String,
    },
}

/// Inputs to the deterministic local matcher.
pub struct DiagnosticInput<'a> {
    pub project: &'a Project,
    pub thread: &'a ThreadMeta,
    pub setup_log: &'a str,
    pub failed_tool_stderr: &'a str,
    pub stall: Option<&'a crate::stall::Stall>,
    pub stall_cause: Option<&'a str>,
    pub friction: &'a [FrictionEntry],
    pub instructions: &'a str,
    pub principles: &'a PrinciplesRegistry,
    pub memory_pitfalls: &'a str,
}

/// Compute a stable signature for a thread's current failure/stall state so dismissals and AI
/// diagnoses stay pinned across timer ticks until a genuinely new failure or stall episode occurs
/// (Safeguard #10: built strictly from stable stall `kind` and `since`, never elapsed age).
pub fn failure_signature(t: &ThreadMeta, stall: Option<&crate::stall::Stall>) -> String {
    match stall {
        Some(st) => format!("{:?}|{}|{:?}@{}", t.state.kind(), t.reason(), st.kind, st.since),
        None => format!("{:?}|{}|", t.state.kind(), t.reason()),
    }
}

/// Extract recent failed tool stderr / error snippets from a thread's transcript (bounded).
pub fn extract_failed_stderr(items: &[TranscriptItem]) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let mut total = 0usize;
    for item in items.iter().rev() {
        let chunks: [&str; 2] = match &item.body {
            crate::model::Item::Tool(tc)
                if tc.status == crate::model::ToolStatus::Error || tc.exit_code.is_some_and(|c| c != 0) =>
            {
                [tc.text.as_str(), tc.detail.as_str()]
            }
            crate::model::Item::System { text, .. } => [text.as_str(), ""],
            crate::model::Item::Tool(_)
            | crate::model::Item::User { .. }
            | crate::model::Item::Assistant { .. }
            | crate::model::Item::Permission(_)
            | crate::model::Item::Report(_)
            | crate::model::Item::Handoff { .. }
            | crate::model::Item::Local { .. }
            | crate::model::Item::Unknown(_) => continue,
        };
        for chunk in chunks {
            let trimmed = chunk.trim();
            if trimmed.is_empty() {
                continue;
            }
            if total + trimmed.len() > MAX_LOG_SCAN_BYTES {
                let take = MAX_LOG_SCAN_BYTES.saturating_sub(total);
                if take > 0 {
                    let mut end = take.min(trimmed.len());
                    while end > 0 && !trimmed.is_char_boundary(end) {
                        end -= 1;
                    }
                    parts.push(&trimmed[..end]);
                }
                return parts.into_iter().rev().collect::<Vec<_>>().join("\n");
            }
            parts.push(trimmed);
            total += trimmed.len() + 1;
        }
    }
    parts.into_iter().rev().collect::<Vec<_>>().join("\n")
}

fn split_clauses(line: &str) -> Vec<&str> {
    line.split("&&").map(str::trim).filter(|s| !s.is_empty()).collect()
}

fn split_nonempty_lines(s: &str) -> Vec<&str> {
    s.lines().map(str::trim).filter(|l| !l.is_empty()).collect()
}

/// Check idempotently whether `command` (single, compound `&&`, or multi-line) is already present
/// in `setup_cmd` as an exact contiguous clause or line sequence (Safeguard #8).
pub fn setup_cmd_contains(setup_cmd: &str, command: &str) -> bool {
    let needle_lines = split_nonempty_lines(command);
    if needle_lines.is_empty() {
        return true;
    }
    if needle_lines.len() > 1 {
        let existing_lines = split_nonempty_lines(setup_cmd);
        return existing_lines.windows(needle_lines.len()).any(|w| w == needle_lines.as_slice());
    }
    let needle_clauses = split_clauses(needle_lines[0]);
    if needle_clauses.is_empty() {
        return true;
    }
    setup_cmd.lines().any(|line| {
        let clauses = split_clauses(line);
        clauses.windows(needle_clauses.len()).any(|w| w == needle_clauses.as_slice())
    })
}

/// Idempotently append `command` (single, compound `&&`, or multi-line) to `setup_cmd`.
/// When `setup_cmd` is non-empty, runs each part in its own standalone newline-delimited subshell
/// separated by an explicit exit-status guard (`_s=$?; [ "$_s" -eq 0 ] || exit "$_s"`). Keeping
/// `<existing>` off the LHS of `&&`/`||` preserves `set -e` (errexit) inside existing scripts,
/// while the subshells isolate `cd`, trailing `# comments`, and trailing `;`. Returns `(new_cmd, changed)`.
pub fn append_setup_cmd(setup_cmd: &str, command: &str) -> (String, bool) {
    let needle = command.trim();
    if needle.is_empty() || setup_cmd_contains(setup_cmd, needle) {
        return (setup_cmd.to_owned(), false);
    }
    let existing = setup_cmd.trim();
    let next = if existing.is_empty() {
        needle.to_owned()
    } else {
        format!("(\n{existing}\n)\n_s=$?; [ \"$_s\" -eq 0 ] || exit \"$_s\"\n(\n{needle}\n)")
    };
    (next, true)
}

/// Surgically remove only `added_command` (single, compound `&&`, or multi-line) when the
/// post-Apply prefix is still intact, preserving unrelated commands appended *after* Apply and
/// refusing if `added_command` was edited or wrapped (e.g. `npm ci` -> `cd web && npm ci`)
/// (Safeguards #5, #8, #13, #20).
pub fn remove_setup_cmd(setup_cmd: &str, added_command: &str, prev_setup: &str) -> Option<String> {
    let (post, changed) = append_setup_cmd(prev_setup, added_command);
    if !changed {
        return None;
    }
    if setup_cmd.trim() == post.trim() {
        return Some(prev_setup.to_owned());
    }
    let post_lines = split_nonempty_lines(&post);
    let cur_nonempty: Vec<&str> = setup_cmd.lines().filter(|l| !l.trim().is_empty()).collect();
    if cur_nonempty.len() < post_lines.len() {
        return None;
    }
    if post_lines.len() == 1 {
        let post_clauses = split_clauses(post_lines[0]);
        let line0_clauses = split_clauses(cur_nonempty[0]);
        if line0_clauses.len() < post_clauses.len() || line0_clauses[..post_clauses.len()] != post_clauses[..] {
            return None;
        }
        let mut kept_clauses = split_clauses(prev_setup.trim());
        kept_clauses.extend_from_slice(&line0_clauses[post_clauses.len()..]);
        let mut out_lines: Vec<String> = Vec::new();
        if !kept_clauses.is_empty() {
            out_lines.push(kept_clauses.join(" && "));
        }
        out_lines.extend(cur_nonempty[1..].iter().map(|s| (*s).to_owned()));
        return Some(out_lines.join("\n"));
    }
    let prev_lines = split_nonempty_lines(prev_setup);
    let last_idx = post_lines.len() - 1;
    for i in 0..last_idx {
        if cur_nonempty[i].trim() != post_lines[i] {
            return None;
        }
    }
    let last_post_clauses = split_clauses(post_lines[last_idx]);
    let last_cur_clauses = split_clauses(cur_nonempty[last_idx]);
    if last_cur_clauses.len() < last_post_clauses.len() || last_cur_clauses[..last_post_clauses.len()] != last_post_clauses[..] {
        return None;
    }
    let mut out_lines: Vec<String> = prev_lines.into_iter().map(str::to_owned).collect();
    let extra_clauses = &last_cur_clauses[last_post_clauses.len()..];
    if !extra_clauses.is_empty() {
        out_lines.push(extra_clauses.join(" && "));
    }
    out_lines.extend(cur_nonempty[post_lines.len()..].iter().map(|s| (*s).to_owned()));
    Some(out_lines.join("\n"))
}

/// Format the canonical bullet line inserted into `instructions.md` for `rule`.
pub fn format_instruction_line(rule: &str) -> String {
    let clean = rule.trim();
    if clean.starts_with("- ") || clean.starts_with("* ") {
        clean.to_owned()
    } else {
        format!("- {clean}")
    }
}

/// Check idempotently whether `rule` is already present in `instructions.md` (case-insensitive normalized line).
pub fn instructions_contains(instructions: &str, rule: &str) -> bool {
    let needle = normalize_line(rule);
    if needle.is_empty() {
        return true;
    }
    instructions.lines().any(|l| normalize_line(l) == needle) || normalize_line(instructions).contains(&needle)
}

/// Idempotently append `rule` to `instructions.md`. Returns `Ok((next, changed))`.
pub fn append_instruction(instructions: &str, rule: &str) -> anyhow::Result<(String, bool)> {
    let clean = rule.trim();
    if clean.is_empty() || instructions_contains(instructions, clean) {
        return Ok((instructions.to_owned(), false));
    }
    let line = format_instruction_line(clean);
    let next = if instructions.trim().is_empty() {
        format!("{line}\n")
    } else if instructions.ends_with('\n') {
        format!("{instructions}{line}\n")
    } else {
        format!("{instructions}\n{line}\n")
    };
    anyhow::ensure!(
        next.chars().count() <= INSTRUCTIONS_LIMIT,
        "instructions would exceed {INSTRUCTIONS_LIMIT} characters"
    );
    Ok((next, true))
}

/// Surgically remove only the exact `added_line` from `instructions.md`, preserving any lines added
/// before or after Apply. Returns `None` if the line was edited or removed since Apply (Safeguard #13).
pub fn remove_instruction_line(instructions: &str, added_line: &str) -> Option<String> {
    let needle = added_line.trim();
    if needle.is_empty() {
        return None;
    }
    let mut removed = false;
    let mut kept: Vec<&str> = Vec::new();
    for line in instructions.lines() {
        if !removed && line.trim() == needle {
            removed = true;
            continue;
        }
        kept.push(line);
    }
    if !removed {
        return None;
    }
    if kept.is_empty() {
        Some(String::new())
    } else {
        let mut out = kept.join("\n");
        if instructions.ends_with('\n') {
            out.push('\n');
        }
        Some(out)
    }
}

/// Extract the exact trimmed markdown text of the `## <title>` section in `pitfalls.md`,
/// stopping at the next top-level (`# `) or section (`## `) heading outside fenced code blocks.
pub fn extract_pitfall_section(pitfalls_md: &str, title: &str) -> Option<String> {
    let needle = normalize_line(title);
    if needle.is_empty() {
        return None;
    }
    let mut collecting = false;
    let mut in_fence = false;
    let mut lines: Vec<&str> = Vec::new();
    for line in pitfalls_md.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
        } else if !in_fence {
            if let Some(h) = trimmed.strip_prefix("## ") {
                if collecting {
                    break;
                }
                if normalize_line(h) == needle {
                    collecting = true;
                }
            } else if collecting && trimmed.starts_with("# ") {
                break;
            }
        }
        if collecting {
            lines.push(line);
        }
    }
    collecting.then(|| lines.join("\n").trim().to_owned())
}

/// Surgically remove only the `## <title>` section from `memory/pitfalls.md` when its current text
/// still exactly matches `expected_section` (Safeguards #13 & #17). Preserves all other content
/// written before or after Apply, including text outside `## ` sections. Returns `None` if missing
/// or edited since Apply, or `Some((new_text, has_meaningful_remaining_content))`.
pub fn remove_pitfall_section(pitfalls_md: &str, title: &str, expected_section: &str) -> Option<(String, bool)> {
    let current = extract_pitfall_section(pitfalls_md, title)?;
    if current.trim() != expected_section.trim() {
        return None;
    }
    let needle = normalize_line(title);
    let mut removed = false;
    let mut skipping = false;
    let mut in_fence = false;
    let mut kept: Vec<&str> = Vec::new();
    for line in pitfalls_md.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
        } else if !in_fence {
            if let Some(h) = trimmed.strip_prefix("## ") {
                if !removed && normalize_line(h) == needle {
                    removed = true;
                    skipping = true;
                    continue;
                }
                skipping = false;
            } else if skipping && trimmed.starts_with("# ") {
                skipping = false;
            }
        }
        if !skipping {
            kept.push(line);
        }
    }
    if !removed {
        return None;
    }
    let trimmed_end = kept.join("\n").trim_end().to_owned();
    let meaningful = trimmed_end.trim();
    let has_remaining = !meaningful.is_empty() && meaningful != "# Pitfalls";
    let out = if trimmed_end.is_empty() { String::new() } else { format!("{trimmed_end}\n") };
    Some((out, has_remaining))
}

/// Check whether a pitfall title is already present in `memory/pitfalls.md`.
pub fn pitfalls_contains(pitfalls_md: &str, title: &str) -> bool {
    let needle = normalize_line(title);
    if needle.is_empty() {
        return true;
    }
    pitfalls_md.lines().any(|l| {
        l.trim_start()
            .strip_prefix("## ")
            .is_some_and(|h| normalize_line(h) == needle)
    })
}

fn normalize_line(s: &str) -> String {
    s.trim()
        .trim_start_matches(['-', '*', '#', ' '])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn target_repo_name(project: &Project, thread: Option<&ThreadMeta>) -> Option<String> {
    if let Some(t) = thread
        && let Some(r) = t.repo()
        && project.repos.iter().any(|x| x.name == r)
    {
        return Some(r.to_owned());
    }
    if project.repos.len() == 1 {
        return project.repos.first().map(|r| r.name.clone());
    }
    None
}

fn repo_by_name<'a>(project: &'a Project, name: &str) -> Option<&'a Repo> {
    project.repos.iter().find(|r| r.name == name)
}

fn build_setup_fix(repo: &str, command: &str, why: &str) -> DiagnosticFix {
    DiagnosticFix {
        id: format!("setup:{repo}:{}", crate::model::slugify(command, 24)),
        headline: "What was missing: Repository setup command".into(),
        explanation: why.to_owned(),
        target_badge: "Repo · setup_cmd".into(),
        patch_location: format!("Project Settings › Repositories › {repo} › setup_cmd"),
        patch_preview: format!("+ {command}"),
        apply_resume_label: "Add to setup_cmd & Resume".into(),
        rail_hint: format!("Missing: {command} in setup_cmd"),
        target: FixTarget::SetupCmd { repo: repo.to_owned(), command: command.to_owned() },
    }
}

/// Format the full untruncated pitfall preview shown to the user before Apply (Safeguard #16).
pub fn format_pitfall_preview(title: &str, content: &str, paths: &[String]) -> String {
    let mut out = format!("+ ## {}", title.trim());
    if !paths.is_empty() {
        out.push_str(&format!("\n+ paths: {}", paths.join(", ")));
    }
    for line in content.trim().lines() {
        if line.is_empty() {
            out.push_str("\n+");
        } else {
            out.push_str("\n+ ");
            out.push_str(line);
        }
    }
    out
}

fn build_pitfall_fix(title: &str, content: &str, paths: Vec<String>, why: &str, rail_hint: &str) -> DiagnosticFix {
    let path_note = if paths.is_empty() {
        "memory/pitfalls.md".to_owned()
    } else {
        format!("memory/pitfalls.md · paths: {}", paths.join(", "))
    };
    let preview = format_pitfall_preview(title, content, &paths);
    DiagnosticFix {
        id: format!("pitfall:{}", crate::model::slugify(title, 32)),
        headline: format!("What was missing: Pitfall rule — {title}"),
        explanation: why.to_owned(),
        target_badge: "Memory · pitfalls.md".into(),
        patch_location: path_note,
        patch_preview: preview,
        apply_resume_label: "Save pitfall & Resume".into(),
        rail_hint: rail_hint.to_owned(),
        target: FixTarget::MemoryPitfall {
            title: title.to_owned(),
            content: content.to_owned(),
            paths,
        },
    }
}

fn build_instruction_fix(headline: &str, rule: &str, why: &str, rail_hint: &str) -> DiagnosticFix {
    DiagnosticFix {
        id: format!("instr:{}", crate::model::slugify(rule, 32)),
        headline: format!("What was missing: {headline}"),
        explanation: why.to_owned(),
        target_badge: "Instructions".into(),
        patch_location: "Project Settings › General › Instructions".into(),
        patch_preview: format!("+ - {rule}"),
        apply_resume_label: "Add instruction & Resume".into(),
        rail_hint: rail_hint.to_owned(),
        target: FixTarget::InstructionsAppend { rule: rule.to_owned() },
    }
}

fn build_principle_fix(repo: &str, rel_path: &str, title: &str, digest_bytes: usize, why: &str) -> DiagnosticFix {
    let digest_note = if digest_bytes > 0 {
        format!(" ({digest_bytes} B digest in static brief prefix)")
    } else {
        " (bounded digest in static brief prefix)".to_owned()
    };
    DiagnosticFix {
        id: format!("principle:{repo}:{}", crate::model::slugify(rel_path, 32)),
        headline: format!("What was missing: {rel_path} not linked as a Lasting Principle"),
        explanation: why.to_owned(),
        target_badge: "Principles · repo link".into(),
        patch_location: "Project Settings › Lasting principles › Link repo file".into(),
        patch_preview: format!("+ Link {repo}/{rel_path}{digest_note}"),
        apply_resume_label: format!("Link {rel_path} & Resume"),
        rail_hint: format!("Missing: {rel_path} principle link"),
        target: FixTarget::LinkPrinciple {
            repo: repo.to_owned(),
            rel_path: rel_path.to_owned(),
            title: title.to_owned(),
        },
    }
}

fn collect_signal_text(input: &DiagnosticInput<'_>, thread_friction: &[&FrictionEntry]) -> String {
    let reason = input.thread.reason();
    let friction_text: String = thread_friction.iter().map(|f| format!("{} {}", f.what, f.evidence)).collect::<Vec<_>>().join("\n");
    let mut combined = String::with_capacity(
        reason.len() + input.setup_log.len().min(MAX_LOG_SCAN_BYTES) + input.failed_tool_stderr.len().min(MAX_LOG_SCAN_BYTES) + friction_text.len() + 64,
    );
    combined.push_str(&reason);
    combined.push('\n');
    if !input.setup_log.is_empty() { combined.push_str(tail_slice(input.setup_log, MAX_LOG_SCAN_BYTES)); combined.push('\n'); }
    if !input.failed_tool_stderr.is_empty() { combined.push_str(tail_slice(input.failed_tool_stderr, MAX_LOG_SCAN_BYTES)); combined.push('\n'); }
    if let Some(stall) = input.stall_cause { combined.push_str(stall); combined.push('\n'); }
    combined.push_str(&friction_text);
    combined.to_ascii_lowercase()
}

/// Fast deterministic local matcher (< 5 ms, $0) over `setup.log`, failed tool stderr, stall cause,
/// and `harness_issues`. Returns `Some(ThreadDiagnostic)` with 1–2 top fixes when a concrete fix
/// matches, or `None` when nothing matched locally.
pub fn diagnose_local(input: &DiagnosticInput<'_>) -> Option<ThreadDiagnostic> {
    let started = Instant::now();
    let sig = failure_signature(input.thread, input.stall);
    let thread_friction: Vec<&FrictionEntry> = input.friction.iter().filter(|f| f.thread == input.thread.id).collect();
    let low = collect_signal_text(input, &thread_friction);
    let repo_name = target_repo_name(input.project, Some(input.thread));
    let mut fixes: Vec<DiagnosticFix> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut push_fix = |fix: DiagnosticFix| {
        if fixes.len() < MAX_FIXES && seen_ids.insert(fix.id.clone()) {
            fixes.push(fix);
        }
    };

    if let Some(ref repo) = repo_name {
        let repo_meta = repo_by_name(input.project, repo);
        let current_setup = repo_meta.map_or("", |r| r.setup_cmd.as_str());
        let repo_root = repo_meta.map(|r| Path::new(r.path.as_str()));
        if let Some((cmd, why)) = match_missing_setup(&low, input.thread.setup_failed(), repo_root)
            && !setup_cmd_contains(current_setup, cmd)
        {
            push_fix(build_setup_fix(repo, cmd, why));
        }
    }
    if let Some(fix) = match_pitfall_signal(&low, input.memory_pitfalls) { push_fix(fix); }
    if let Some(fix) = match_missing_principle(&low, input.project, input.principles) { push_fix(fix); }
    if let Some(fix) = match_instruction_signal(&low, input.stall_cause, input.instructions) { push_fix(fix); }
    drop(push_fix);
    if fixes.is_empty()
        && let Some(first) = thread_friction.last()
        && let Some(fix) = match_friction_entry(input.project, Some(input.thread), first, input.instructions, input.principles, input.memory_pitfalls)
        && seen_ids.insert(fix.id.clone())
    {
        fixes.push(fix);
    }
    if fixes.is_empty() {
        return None;
    }
    Some(ThreadDiagnostic {
        tid: input.thread.id.clone(),
        tier: DiagnosticTier::Local,
        elapsed_ms: started.elapsed().as_millis() as u64,
        fixes,
        ai_pending: false,
        ai_error: None,
        failure_sig: sig,
    })
}

/// Match one `FrictionEntry` in Overview › Tooling notes (or the `diagnose_local` friction
/// fallback) into a concrete 1-click fix, targeting `reporting_thread`'s repository for
/// `setup_cmd` fixes (Safeguard #21).
pub fn match_friction_entry(
    project: &Project,
    reporting_thread: Option<&ThreadMeta>,
    entry: &FrictionEntry,
    instructions: &str,
    principles: &PrinciplesRegistry,
    memory_pitfalls: &str,
) -> Option<DiagnosticFix> {
    let combined = format!("{}\n{}", entry.what, entry.evidence);
    let low = combined.to_ascii_lowercase();
    if let Some(repo) = target_repo_name(project, reporting_thread) {
        let repo_meta = repo_by_name(project, &repo);
        let current_setup = repo_meta.map_or("", |r| r.setup_cmd.as_str());
        let repo_root = repo_meta.map(|r| Path::new(r.path.as_str()));
        if let Some((cmd, why)) = match_missing_setup(&low, false, repo_root)
            && !setup_cmd_contains(current_setup, cmd)
        {
            return Some(build_setup_fix(&repo, cmd, why));
        }
    }
    if let Some(fix) = match_pitfall_signal(&low, memory_pitfalls) {
        return Some(fix);
    }
    if let Some(fix) = match_missing_principle(&low, project, principles) {
        return Some(fix);
    }
    if let Some(fix) = match_instruction_signal(&low, None, instructions) {
        return Some(fix);
    }
    // Generic fallback: save the reported harness snag directly as a reusable memory pitfall.
    let raw_title = entry.what.trim();
    if raw_title.is_empty() {
        return None;
    }
    let title = crate::principles::truncate_utf8(raw_title, 72);
    if pitfalls_contains(memory_pitfalls, &title) {
        return None;
    }
    let content = if entry.evidence.trim().is_empty() {
        format!("Reported by {} (turn {}): {}", entry.thread, entry.turn, raw_title)
    } else {
        format!("{raw_title}\n\nEvidence: {}", entry.evidence.trim())
    };
    Some(build_pitfall_fix(
        &title,
        &content,
        Vec::new(),
        "Saving this tooling snag to pitfalls.md warns future threads before they hit the same block.",
        &format!("Pitfall: {}", crate::principles::truncate_utf8(&title, 44)),
    ))
}

/// Return true when `low` contains a missing *package* (not relative `./` or `../` or `/`) module error.
fn has_missing_node_package(low: &str) -> bool {
    const CLI_MISSING: [&str; 12] = [
        "vitest: command not found", "jest: command not found", "tsc: command not found",
        "eslint: command not found", "next: command not found", "vite: command not found",
        "sh: vitest: not found", "sh: jest: not found", "sh: tsc: not found",
        "sh: eslint: not found", "sh: vite: not found", "node_modules missing",
    ];
    if CLI_MISSING.iter().any(|p| low.contains(p)) {
        return true;
    }
    for marker in ["cannot find module '", "cannot find module \"", "cannot find package '", "cannot find package \""] {
        let mut rest = low;
        while let Some(pos) = rest.find(marker) {
            let after = &rest[pos + marker.len()..];
            if !after.starts_with("./") && !after.starts_with("../") && !after.starts_with('/') {
                return true;
            }
            rest = after;
        }
    }
    false
}

fn match_node_setup(low: &str, root: Option<&Path>) -> Option<(&'static str, &'static str)> {
    if !has_missing_node_package(low) {
        return None;
    }
    let real_dir = root.filter(|p| p.is_dir());
    if let Some(dir) = real_dir {
        if !dir.join("package.json").is_file() {
            return None;
        }
        if dir.join("pnpm-lock.yaml").is_file() {
            return Some(("pnpm install --frozen-lockfile", "Worktree started without node_modules. Adding pnpm install --frozen-lockfile fixes this thread and all future worktrees."));
        }
        if dir.join("yarn.lock").is_file() {
            return Some(("yarn install --frozen-lockfile", "Worktree started without node_modules. Adding yarn install --frozen-lockfile fixes this thread and all future worktrees."));
        }
        if dir.join("package-lock.json").is_file() || dir.join("npm-shrinkwrap.json").is_file() {
            return Some(("npm ci", "Worktree started without node_modules. Adding npm ci fixes this thread and all future worktrees."));
        }
        return Some(("npm install", "Worktree started without node_modules. Adding npm install fixes this thread and all future worktrees."));
    }
    if low.contains("pnpm") {
        return Some(("pnpm install --frozen-lockfile", "Worktree started without node_modules. Adding pnpm install --frozen-lockfile fixes this thread and all future worktrees."));
    }
    if low.contains("yarn") {
        return Some(("yarn install --frozen-lockfile", "Worktree started without node_modules. Adding yarn install --frozen-lockfile fixes this thread and all future worktrees."));
    }
    Some(("npm ci", "Worktree started without node_modules. Adding npm ci fixes this thread and all future worktrees."))
}

fn match_missing_setup(low: &str, setup_failed: bool, repo_root: Option<&Path>) -> Option<(&'static str, &'static str)> {
    if let Some(hit) = match_node_setup(low, repo_root) {
        return Some(hit);
    }
    let real_dir = repo_root.filter(|p| p.is_dir());
    let py_cli = low.contains("pytest: command not found") || low.contains("ruff: command not found") || low.contains("mypy: command not found");
    let py_venv = low.contains(".venv") && (low.contains("not found") || low.contains("no such file"));
    let py_mod = setup_failed && (low.contains("modulenotfounderror") || low.contains("no module named"));
    if py_cli || py_venv || py_mod {
        let has_uv = real_dir.is_some_and(|d| d.join("uv.lock").is_file() || d.join("pyproject.toml").is_file());
        let has_req = real_dir.is_some_and(|d| d.join("requirements.txt").is_file());
        if real_dir.is_some() && !has_uv && !has_req {
            return None;
        }
        if has_uv || (real_dir.is_none() && (low.contains("uv ") || low.contains("uv:"))) {
            return Some(("uv sync", "Worktree started without its Python environment. Adding uv sync prepares dependencies for this and future worktrees."));
        }
        if has_req || real_dir.is_none() {
            return Some(("pip install -r requirements.txt", "Worktree started without Python dependencies installed. Adding pip install -r requirements.txt fixes future worktrees."));
        }
    }
    if (low.contains("bundle: command not found") || low.contains("could not find gem") || (low.contains("bundler") && low.contains("not found")))
        && real_dir.is_none_or(|d| d.join("Gemfile").is_file())
    {
        return Some(("bundle install", "Worktree started without Ruby gems installed. Adding bundle install fixes this thread and future worktrees."));
    }
    if setup_failed && low.contains("direnv") && real_dir.is_none_or(|d| d.join(".envrc").is_file()) {
        return Some(("direnv allow", "Worktree setup failed because direnv was not allowed. Adding direnv allow prepares each new worktree automatically."));
    }
    None
}

fn match_pitfall_signal(low: &str, memory_pitfalls: &str) -> Option<DiagnosticFix> {
    if (low.contains("cargo_target_dir") || low.contains("blocking waiting for file lock") || (low.contains("target") && low.contains("sandbox") && low.contains("cargo")))
        && !pitfalls_contains(memory_pitfalls, "Isolate CARGO_TARGET_DIR per worktree")
    {
        return Some(build_pitfall_fix(
            "Isolate CARGO_TARGET_DIR per worktree",
            "Workers hit shared target directory locks or sandbox write blocks when building in parallel worktrees. Set a worktree-local `CARGO_TARGET_DIR` (or source `scripts/env.sh`) instead of sharing the root `target/`.",
            vec!["crates/**".into()],
            "Workers keep hitting the shared target lock or sandbox write block. Saving this pitfall to pitfalls.md warns every future code thread.",
            "Missing: worktree CARGO_TARGET_DIR pitfall",
        ));
    }
    if (low.contains("gpg failed to sign") || (low.contains("commit.gpgsign") && low.contains("test")))
        && !pitfalls_contains(memory_pitfalls, "Disable GPG signing in test git commits")
    {
        return Some(build_pitfall_fix(
            "Disable GPG signing in test git commits",
            "Test harnesses that run `git commit` trigger signing dialogs or fail in the sandbox unless isolated with `GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1`.",
            Vec::new(),
            "Test commits hit GPG signing inside the sandbox. Saving this pitfall warns future threads to isolate test git configs.",
            "Missing: test git commit signing pitfall",
        ));
    }
    if (low.contains("operation not permitted") || low.contains("sandbox blocks") || low.contains("sandbox blocked") || low.contains("eperm"))
        && !pitfalls_contains(memory_pitfalls, "Avoid sandbox-blocked host calls")
    {
        return Some(build_pitfall_fix(
            "Avoid sandbox-blocked host calls",
            "A tool call hit a macOS sandbox permission error (EPERM / Operation not permitted). Stay within the worktree and project tools instead of calling blocked sockets, network hosts, or host daemons.",
            Vec::new(),
            "The thread hit a sandbox permission block. Saving a pitfall warns future workers before they retry the blocked call.",
            "Missing: sandbox permission pitfall",
        ));
    }
    None
}

fn match_missing_principle(low: &str, project: &Project, principles: &PrinciplesRegistry) -> Option<DiagnosticFix> {
    let design_cue = low.contains("design.md")
        || low.contains("five inks")
        || low.contains("state_tile")
        || low.contains("vertical edge bar")
        || low.contains("contrast button")
        || low.contains("one filled button")
        || low.contains("mix 2");
    let threat_cue = low.contains("threat_model") || low.contains("threat model") || low.contains("security.md") || low.contains("untrusted");
    let arch_cue = low.contains("architecture.md") || low.contains("import boundary") || low.contains("layer violation");
    // The Tooling notes list calls this for every card on every frame, so read the repositories
    // only when the note names a rule that a document could match.
    if !(design_cue || threat_cue || arch_cue) {
        return None;
    }

    for (repo, rel_path, title) in discover_repo_candidates(&project.repos, principles) {
        let rel_low = rel_path.to_ascii_lowercase();
        let matched = (design_cue && rel_low.contains("design"))
            || (threat_cue && (rel_low.contains("threat") || rel_low.contains("security")))
            || (arch_cue && rel_low.contains("architecture"));
        if matched {
            let digest_bytes = repo_by_name(project, &repo)
                .and_then(|r| crate::principles::resolve_contained_repo_file(Path::new(&r.path), &rel_path).ok())
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|s| extract_digest(&s, crate::principles::ENTRY_DIGEST_MAX_BYTES).len())
                .unwrap_or(0);
            let why = format!("Worker hit a rule documented in {rel_path}. Linking it as a Lasting Principle injects a compact static-prefix digest into every worker brief.");
            return Some(build_principle_fix(&repo, &rel_path, &title, digest_bytes, &why));
        }
    }
    None
}

fn match_instruction_signal(low: &str, stall_cause: Option<&str>, instructions: &str) -> Option<DiagnosticFix> {
    if low.contains("cargo fmt") && (low.contains("diff") || low.contains("check") || low.contains("rejected") || low.contains("rustfmt")) {
        let rule = "Do not run `cargo fmt`; format modified Rust lines by hand to match surrounding style.";
        if !instructions_contains(instructions, rule) {
            return Some(build_instruction_fix(
                "Standing formatting instruction",
                rule,
                "Running cargo fmt reformats unrelated code when no rustfmt.toml is configured. Adding this rule to Project Instructions prevents repeat diffs.",
                "Missing: cargo fmt instruction",
            ));
        }
    }
    let interactive_stall = stall_cause.is_some()
        && (low.contains("[y/n]")
            || low.contains("(y/n)")
            || low.contains("password:")
            || low.contains("enter passphrase")
            || low.contains("sudo:"));
    if interactive_stall {
        let rule = "Always pass non-interactive flags (`--yes`, `-y`, `CI=1`) and never run interactive prompts inside worker commands.";
        if !instructions_contains(instructions, rule) {
            return Some(build_instruction_fix(
                "Non-interactive command instruction",
                rule,
                "The thread stalled waiting on an interactive prompt. Adding a standing non-interactive rule prevents future worker hangs.",
                "Missing: non-interactive flags instruction",
            ));
        }
    }
    None
}

fn tail_slice(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut start = s.len() - max_bytes;
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    &s[start..]
}

/// Build a bounded user prompt for the optional 1-shot AI post-failure diagnosis.
pub fn build_ai_prompt(input: &DiagnosticInput<'_>) -> String {
    let mut out = format!(
        "Project: {}\nThread: {} ({})\nState: {:?}\nFailure reason: {}\n",
        input.project.name,
        input.thread.title,
        input.thread.id,
        input.thread.state.kind(),
        input.thread.reason()
    );
    if !input.project.repos.is_empty() {
        out.push_str("\nRepositories:\n");
        for r in &input.project.repos {
            out.push_str(&format!("- {} (setup_cmd: {:?})\n", r.name, r.setup_cmd));
        }
    }
    let unlinked = discover_repo_candidates(&input.project.repos, input.principles);
    if !unlinked.is_empty() {
        out.push_str("\nUnlinked constitutional repo docs:\n");
        for (repo, rel, title) in unlinked {
            out.push_str(&format!("- {repo}/{rel} ({title})\n"));
        }
    }
    if let Some(stall) = input.stall_cause {
        out.push_str(&format!("\nStall cause: {stall}\n"));
    }
    if !input.setup_log.trim().is_empty() {
        out.push_str(&format!("\nsetup.log (tail):\n```\n{}\n```\n", tail_slice(input.setup_log.trim(), 2_000)));
    }
    if !input.failed_tool_stderr.trim().is_empty() {
        out.push_str(&format!("\nFailed tool output (tail):\n```\n{}\n```\n", tail_slice(input.failed_tool_stderr.trim(), 2_000)));
    }
    let thread_friction: Vec<&FrictionEntry> = input.friction.iter().filter(|f| f.thread == input.thread.id).collect();
    if !thread_friction.is_empty() {
        out.push_str("\nHarness issues:\n");
        for f in thread_friction.iter().take(5) {
            out.push_str(&format!("- {} (evidence: {})\n", f.what, f.evidence));
        }
    }
    out
}

fn parse_one_ai_fix(obj: &serde_json::Map<String, Value>, project: &Project, thread: Option<&ThreadMeta>, principles: &PrinciplesRegistry) -> Option<DiagnosticFix> {
    let kind = obj.get("kind").and_then(Value::as_str).unwrap_or("");
    let headline = obj.get("headline").and_then(Value::as_str).unwrap_or("").trim();
    let explanation = obj.get("explanation").and_then(Value::as_str).unwrap_or("").trim();
    let rail_hint = crate::principles::truncate_utf8(obj.get("rail_hint").and_then(Value::as_str).unwrap_or("").trim(), 64);
    if headline.is_empty() || explanation.is_empty() || rail_hint.is_empty() {
        return None;
    }
    let mut fix = match kind {
        "setup_cmd" => {
            let repo = obj.get("repo").and_then(Value::as_str).map(str::trim).filter(|r| repo_by_name(project, r).is_some())
                .map(str::to_owned).or_else(|| target_repo_name(project, thread))?;
            let cmd = obj.get("command").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
            build_setup_fix(&repo, cmd, explanation)
        }
        "instructions_append" => {
            let rule = obj.get("rule").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
            build_instruction_fix(headline, rule, explanation, &rail_hint)
        }
        "memory_pitfall" => {
            let title = obj.get("title").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
            let content = obj.get("content").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?;
            let paths = obj.get("paths").and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect())
                .unwrap_or_default();
            build_pitfall_fix(title, content, paths, explanation, &rail_hint)
        }
        "link_principle" => {
            let repo = obj.get("repo").and_then(Value::as_str).map(str::trim)?;
            let rel_path = obj.get("rel_path").and_then(Value::as_str).map(str::trim)?;
            let title = obj.get("title").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                .map(str::to_owned).unwrap_or_else(|| crate::principles::default_title_for_path(rel_path));
            let exists = repo_by_name(project, repo)
                .is_some_and(|r| crate::principles::resolve_contained_repo_file(Path::new(&r.path), rel_path).is_ok());
            let already = principles.entries.iter().any(|e| matches!(&e.source, PrincipleSource::RepoFile { repo: r, rel_path: p } if r == repo && p.eq_ignore_ascii_case(rel_path)));
            if !exists || already { return None; }
            build_principle_fix(repo, rel_path, &title, 0, explanation)
        }
        _ => return None,
    };
    fix.headline = headline.to_owned();
    fix.rail_hint = rail_hint;
    Some(fix)
}

/// Parse structured JSON from the optional 1-shot AI diagnosis into validated `DiagnosticFix` items.
pub fn parse_ai_fixes(v: &Value, project: &Project, thread: Option<&ThreadMeta>, principles: &PrinciplesRegistry) -> Vec<DiagnosticFix> {
    let Some(arr) = v.get("fixes").and_then(Value::as_array) else { return Vec::new() };
    arr.iter().take(MAX_FIXES).filter_map(|item| parse_one_ai_fix(item.as_object()?, project, thread, principles)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ThreadState, Workspace};

    fn demo_project() -> Project {
        Project {
            id: "p1".into(),
            slug: "demo".into(),
            name: "Demo".into(),
            repos: vec![Repo {
                name: "storefront".into(),
                path: "/tmp/storefront".into(),
                base: "main".into(),
                use_worktree: true,
                setup_cmd: String::new(),
                teardown_cmd: String::new(),
            }],
            ..Default::default()
        }
    }

    fn failed_thread(reason: &str, setup_failed: bool) -> ThreadMeta {
        ThreadMeta {
            id: "t-0001".into(),
            title: "Add WebSocket reconnect backoff".into(),
            state: ThreadState::Failed {
                why: if setup_failed { format!("{} {reason}", crate::model::SETUP_FAILED) } else { reason.into() },
                retry: None,
            },
            prepared: !setup_failed,
            workspace: Workspace::Worktree { repo: "storefront".into(), branch: "feat/ws".into(), base: "main".into(), base_oid: None },
            ..Default::default()
        }
    }

    #[test]
    fn local_matcher_detects_missing_setup_cmd_under_5ms() {
        let p = demo_project();
        let t = failed_thread("Setup command failed: vitest: command not found", true);
        let input = DiagnosticInput {
            project: &p,
            thread: &t,
            setup_log: "sh: vitest: command not found\nCannot find module 'vitest'",
            failed_tool_stderr: "",
            stall: None,
            stall_cause: None,
            friction: &[],
            instructions: "",
            principles: &PrinciplesRegistry::default(),
            memory_pitfalls: "",
        };
        let t0 = Instant::now();
        let diag = diagnose_local(&input).expect("expected diagnostic");
        assert!(t0.elapsed().as_millis() < 5, "matcher took {:?}", t0.elapsed());
        assert_eq!(diag.tier, DiagnosticTier::Local);
        assert_eq!(diag.fixes.len(), 1);
        assert_eq!(diag.fixes[0].target, FixTarget::SetupCmd { repo: "storefront".into(), command: "npm ci".into() });
        assert!(diag.fixes[0].rail_hint.contains("npm ci"));
    }

    #[test]
    fn append_setup_cmd_and_instructions_are_idempotent() {
        let (s1, c1) = append_setup_cmd("", "npm ci");
        assert!(c1 && s1 == "npm ci");
        let (s2, c2) = append_setup_cmd(&s1, "npm ci");
        assert!(!c2 && s2 == "npm ci");

        let (i1, ic1) = append_instruction("", "Never run cargo fmt").unwrap();
        assert!(ic1 && i1.contains("Never run cargo fmt"));
        let (i2, ic2) = append_instruction(&i1, "Never run cargo fmt").unwrap();
        assert!(!ic2 && i2 == i1);
    }

    #[test]
    fn compound_and_multiline_setup_cmd_are_idempotent_and_surgically_undoable() {
        let (a1, c1) = append_setup_cmd("", "cd web && npm ci");
        assert!(c1 && a1 == "cd web && npm ci");
        let (a2, c2) = append_setup_cmd(&a1, "cd web && npm ci");
        assert!(!c2 && a2 == "cd web && npm ci");
        // Appending onto existing setup_cmd isolates cwd via subshells and undoes back to `a2`.
        let (with_extra, c3) = append_setup_cmd(&a2, "cargo check");
        assert!(c3 && with_extra == "(\ncd web && npm ci\n)\n_s=$?; [ \"$_s\" -eq 0 ] || exit \"$_s\"\n(\ncargo check\n)");
        assert_eq!(remove_setup_cmd(&with_extra, "cargo check", &a2).as_deref(), Some("cd web && npm ci"));
        // Manually appended trailing clause on a single-line post-Apply setup_cmd still removes only the added command.
        assert_eq!(remove_setup_cmd("cd web && npm ci && cargo check", "cd web && npm ci", "").as_deref(), Some("cargo check"));

        let multi = "cd web\nnpm ci";
        let (m1, mc1) = append_setup_cmd("echo hi", multi);
        assert!(mc1 && m1 == "(\necho hi\n)\n_s=$?; [ \"$_s\" -eq 0 ] || exit \"$_s\"\n(\ncd web\nnpm ci\n)");
        let (m2, mc2) = append_setup_cmd(&m1, multi);
        assert!(!mc2 && m2 == m1);
        assert_eq!(remove_setup_cmd(&m2, multi, "echo hi").as_deref(), Some("echo hi"));
    }

    #[test]
    fn setup_cmd_undo_refuses_when_added_command_was_edited_or_wrapped() {
        // Apply `npm ci` to empty setup_cmd, then wrap/edit -> Undo MUST refuse (Safeguard #20).
        assert_eq!(remove_setup_cmd("cd web && npm ci", "npm ci", ""), None);
        assert_eq!(remove_setup_cmd("cd web\nnpm ci", "npm ci", ""), None);
        assert_eq!(remove_setup_cmd("NODE_ENV=test npm ci", "npm ci", ""), None);
        assert_eq!(remove_setup_cmd("npm ci --prefer-offline", "npm ci", ""), None);
        let (post_sub, _) = append_setup_cmd("echo hi", "npm ci");
        assert_eq!(remove_setup_cmd(&post_sub.replace("npm ci", "cd web && npm ci"), "npm ci", "echo hi"), None);
        // Unrelated command appended AFTER Apply still removes ONLY `npm ci`.
        assert_eq!(remove_setup_cmd("npm ci && cargo check", "npm ci", "").as_deref(), Some("cargo check"));
        assert_eq!(remove_setup_cmd(&format!("{post_sub}\ncargo check"), "npm ci", "echo hi").as_deref(), Some("echo hi\ncargo check"));
    }

    #[test]
    fn append_setup_cmd_isolates_cwd_comments_and_semicolons_in_posix_sh() {
        let dir = std::env::temp_dir().join(format!("loom-diag-sh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("web")).unwrap();
        let run_sh = |cmd: &str| std::process::Command::new("/bin/sh").arg("-c").arg(cmd).current_dir(&dir).output().unwrap();

        // 1. Existing `cd web && true` must NOT shift cwd for the appended root-level command.
        let (c_cd, changed) = append_setup_cmd("cd web && true", "pwd > root_pwd.txt");
        assert!(changed);
        assert!(run_sh(&c_cd).status.success(), "cd subshell cmd failed: {c_cd}");
        let recorded = std::fs::canonicalize(std::fs::read_to_string(dir.join("root_pwd.txt")).unwrap().trim()).unwrap();
        assert_eq!(recorded, std::fs::canonicalize(&dir).unwrap(), "appended cmd must run at repo root, not web/");
        assert_eq!(remove_setup_cmd(&c_cd, "pwd > root_pwd.txt", "cd web && true").as_deref(), Some("cd web && true"));

        // 2. Trailing `# comment` must NOT comment out the appended command.
        let (c_hash, _) = append_setup_cmd("true # local comment", "touch ran_comment.txt");
        assert!(run_sh(&c_hash).status.success() && dir.join("ran_comment.txt").exists(), "trailing comment swallowed cmd: {c_hash}");

        // 3. Trailing `;` must NOT cause a `foo; && bar` syntax error, and failures must still abort.
        let (c_semi, _) = append_setup_cmd("true;", "touch ran_semi.txt");
        assert!(run_sh(&c_semi).status.success() && dir.join("ran_semi.txt").exists(), "trailing semicolon broke sh: {c_semi}");
        let (c_fail, _) = append_setup_cmd("false;", "touch must_not_exist.txt");
        assert!(!run_sh(&c_fail).status.success() && !dir.join("must_not_exist.txt").exists(), "prior failure must stop appended cmd");

        // 4. Existing `set -e` script MUST keep errexit active (NOT disabled by `&&` LHS).
        let (c_errexit, _) = append_setup_cmd("set -e\nfalse\ntouch after_false.txt", "touch after_errexit.txt");
        let out_e = run_sh(&c_errexit);
        assert!(!out_e.status.success(), "set -e failure must fail setup: {c_errexit}");
        assert!(!dir.join("after_false.txt").exists(), "set -e must abort before subsequent lines inside existing script");
        assert!(!dir.join("after_errexit.txt").exists(), "appended command must not run after set -e abort");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_note_links_a_repo_document_only_when_it_names_a_rule() {
        let dir = std::env::temp_dir().join(format!("loom-diag-cues-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let docs = [("DESIGN.md", "It broke the five inks rule"), ("THREAT_MODEL.md", "It read untrusted input"), ("ARCHITECTURE.md", "It crossed an import boundary")];
        for (doc, _) in docs {
            std::fs::write(dir.join(doc), "# Rules\n\nOne rule.\n").unwrap();
        }
        let p = Project {
            id: "p1".into(), slug: "demo".into(), name: "Demo".into(),
            repos: vec![Repo { name: "app".into(), path: dir.to_string_lossy().into_owned(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() }],
            ..Default::default()
        };
        let reg = PrinciplesRegistry::default();
        assert_eq!(discover_repo_candidates(&p.repos, &reg).len(), docs.len());
        for (doc, said) in docs {
            let fix = match_missing_principle(&said.to_ascii_lowercase(), &p, &reg).unwrap_or_else(|| panic!("{said:?} links {doc}"));
            assert_eq!(fix.id, build_principle_fix("app", doc, "", 0, "").id);
        }
        assert!(match_missing_principle("the browser helper lost its window", &p, &reg).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_repo_friction_and_fallback_target_reporting_threads_repo() {
        let dir = std::env::temp_dir().join(format!("loom-diag-tworepo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let api_dir = dir.join("api");
        let web_dir = dir.join("web");
        std::fs::create_dir_all(&api_dir).unwrap();
        std::fs::create_dir_all(&web_dir).unwrap();
        std::fs::write(web_dir.join("package.json"), "{}").unwrap();
        std::fs::write(web_dir.join("package-lock.json"), "{}").unwrap();

        let p = Project {
            id: "p1".into(), slug: "demo".into(), name: "Demo".into(),
            repos: vec![
                Repo { name: "api".into(), path: api_dir.to_string_lossy().into_owned(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() },
                Repo { name: "web".into(), path: web_dir.to_string_lossy().into_owned(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() },
            ],
            ..Default::default()
        };
        let t_web = ThreadMeta {
            id: "t-0002".into(), title: "Fix checkout button".into(),
            state: ThreadState::Failed { why: "tests failed".into(), retry: None },
            prepared: true,
            workspace: Workspace::Worktree { repo: "web".into(), branch: "b".into(), base: "main".into(), base_oid: None },
            ..Default::default()
        };
        let note = FrictionEntry { ts: 10, thread: "t-0002".into(), turn: 1, what: "vitest: command not found".into(), evidence: "node_modules missing".into() };

        // 1. Overview › Tooling notes matcher targets `web` (reporting thread's repo), NOT `api`.
        let fix = match_friction_entry(&p, Some(&t_web), &note, "", &PrinciplesRegistry::default(), "").expect("expected setup fix");
        assert_eq!(fix.target, FixTarget::SetupCmd { repo: "web".into(), command: "npm ci".into() });

        // 2. When thread is unknown in a two-repo project, do NOT blindly mutate `api`'s setup_cmd.
        let ambig = match_friction_entry(&p, None, &note, "", &PrinciplesRegistry::default(), "").expect("fallback pitfall");
        assert!(!matches!(ambig.target, FixTarget::SetupCmd { .. }), "ambiguous multi-repo note must not guess repos[0]: {ambig:?}");

        // 3. `diagnose_local` friction fallback also targets `web`.
        let input = DiagnosticInput {
            project: &p, thread: &t_web, setup_log: "", failed_tool_stderr: "", stall: None, stall_cause: None,
            friction: std::slice::from_ref(&note), instructions: "", principles: &PrinciplesRegistry::default(), memory_pitfalls: "",
        };
        let diag = diagnose_local(&input).expect("expected diagnostic");
        assert_eq!(diag.fixes[0].target, FixTarget::SetupCmd { repo: "web".into(), command: "npm ci".into() });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_matcher_caps_at_two_fixes_and_detects_sandbox_pitfall() {
        let p = demo_project();
        let t = failed_thread("cargo test failed in worktree", false);
        let input = DiagnosticInput {
            project: &p,
            thread: &t,
            setup_log: "vitest: command not found",
            failed_tool_stderr: "error: Blocking waiting for file lock on build directory; CARGO_TARGET_DIR blocked by sandbox\ncargo fmt check diff rejected",
            stall: None,
            stall_cause: None,
            friction: &[],
            instructions: "",
            principles: &PrinciplesRegistry::default(),
            memory_pitfalls: "",
        };
        let diag = diagnose_local(&input).expect("expected diagnostic");
        assert!(diag.fixes.len() <= MAX_FIXES);
        assert!(diag.fixes.iter().any(|f| matches!(f.target, FixTarget::MemoryPitfall { .. })));
    }

    #[test]
    fn match_missing_setup_rejects_stack_traces_relative_imports_and_missing_manifests() {
        let dir = std::env::temp_dir().join(format!("loom-diag-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let no_pkg = dir.join("rust-only");
        let with_pkg = dir.join("js-app");
        std::fs::create_dir_all(&no_pkg).unwrap();
        std::fs::create_dir_all(&with_pkg).unwrap();
        std::fs::write(with_pkg.join("package.json"), "{}").unwrap();
        std::fs::write(with_pkg.join("package-lock.json"), "{}").unwrap();

        // Ordinary JS stack trace mentioning node_modules/ must NOT suggest npm ci.
        assert!(match_missing_setup("at Object.<anonymous> (/app/node_modules/vitest/dist/index.js:12:4)", false, Some(&with_pkg)).is_none());
        // Bad relative import must NOT suggest npm ci.
        assert!(match_missing_setup("error: cannot find module './missing-helper'", false, Some(&with_pkg)).is_none());
        // Repo without package.json must NOT suggest npm ci even on vitest command not found.
        assert!(match_missing_setup("sh: vitest: command not found", true, Some(&no_pkg)).is_none());
        // Repo WITH package.json + package-lock.json + vitest command not found DOES suggest npm ci.
        assert_eq!(match_missing_setup("sh: vitest: command not found", true, Some(&with_pkg)).map(|(c, _)| c), Some("npm ci"));
        // Python non-setup error with no requirements.txt/pyproject.toml must NOT suggest pip install.
        assert!(match_missing_setup("modulenotfounderror: no module named 'my_local_pkg'", false, Some(&no_pkg)).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ai_pitfall_fix_preview_includes_full_content_and_paths() {
        let p = demo_project();
        let body = "Always run `scripts/env.sh` before `cargo test` in worktrees.\nOtherwise parallel builds deadlock on root `target/.cargo-lock`.";
        let raw = serde_json::json!({
            "fixes": [{
                "kind": "memory_pitfall",
                "headline": "Isolate Cargo target dir",
                "explanation": "Worktree hit lock contention.",
                "rail_hint": "Missing: Cargo target pitfall",
                "title": "Isolate Cargo target dir",
                "content": body,
                "paths": ["crates/**"]
            }]
        });
        let fixes = parse_ai_fixes(&raw, &p, None, &PrinciplesRegistry::default());
        assert_eq!(fixes.len(), 1);
        assert!(fixes[0].patch_preview.contains("## Isolate Cargo target dir"));
        assert!(fixes[0].patch_preview.contains("crates/**"));
        assert!(fixes[0].patch_preview.contains("Always run `scripts/env.sh` before `cargo test` in worktrees."));
        assert!(fixes[0].patch_preview.contains("Otherwise parallel builds deadlock on root `target/.cargo-lock`."));
    }

    #[test]
    fn remove_pitfall_section_preserves_text_outside_h2_sections() {
        let added = "## Pitfall A\n<!-- kind=pitfall; hook=Body A -->\n\nBody A";
        // Case 1: preamble text under `# Pitfalls` before `## Pitfall A`.
        let with_preamble = format!("# Pitfalls\n\nGeneral warning outside any h2 section.\n\n{added}\n");
        let (out1, has1) = remove_pitfall_section(&with_preamble, "Pitfall A", added).expect("undo succeeds");
        assert!(has1, "preamble text must mark file as having remaining content");
        assert!(out1.contains("General warning outside any h2 section.") && !out1.contains("Pitfall A"));

        // Case 2: top-level `# Notes` section after `## Pitfall A`.
        let with_h1 = format!("# Pitfalls\n\n{added}\n\n# Extra Notes\nKeep this top-level note.\n");
        let (out2, has2) = remove_pitfall_section(&with_h1, "Pitfall A", added).expect("undo succeeds");
        assert!(has2, "H1 note must mark file as having remaining content");
        assert!(out2.contains("# Extra Notes\nKeep this top-level note.") && !out2.contains("Pitfall A"));

        // Case 3: untouched newly-created file has no remaining content besides `# Pitfalls`.
        let bare = format!("# Pitfalls\n\n{added}\n");
        let (_out3, has3) = remove_pitfall_section(&bare, "Pitfall A", added).expect("undo succeeds");
        assert!(!has3);
    }
}
