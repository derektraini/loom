//! The worker report contract. Every thread turn should end with one fenced `loom-report` JSON
//! block; this module finds it, strips it from the text shown to the user, and degrades honestly
//! when it is missing or malformed.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    #[default]
    Done,
    NeedsInput,
    Blocked,
    InProgress,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RememberItem {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub kind: crate::memory::MemoryKind,
    #[serde(default)]
    pub content: String,
    /// Optional path globs scoping when this memory is injected into future worker briefs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// Optional short notes of alternatives considered and ruled out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected_alternatives: Vec<String>,
    /// Optional provenance thread id; Hub defaults this to the reporting thread when omitted.
    #[serde(default, alias = "source_thread", skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Optional provenance turn number; Hub stamps the reporting turn when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_turn: Option<u32>,
    /// Optional trigger condition describing when this memory applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue: Option<String>,
    /// Optional observed proof backing this memory entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    /// Optional confidence level (`low`, `medium`, `high`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<crate::memory::MemoryConfidence>,
    /// Optional verification stamp (`YYYY-MM-DD` or short git commit OID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<String>,
    /// The user asked this thread to remember it: applied immediately, not curated.
    #[serde(default)]
    pub explicit: bool,
}

/// One answer on a turn report's decision card. Shares `label`, `description` (alias
/// `consequence`), and `destructive` with [`crate::questions::QOption`], and optionally carries a
/// self-contained `follow_up` thread spec for decision-gated research threads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    #[serde(default)]
    pub label: String,
    #[serde(default, alias = "consequence")]
    pub description: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive: bool,
    /// Optional follow-up thread spawned (or staged) when the user picks this option.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<crate::model::Suggestion>,
}

pub const LABEL_LIMIT: usize = 40;
pub const CONSEQUENCE_LIMIT: usize = 200;

/// A message for another thread of the same project, delivered when the turn ends.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThreadMessage {
    /// The other thread's id (`t-0003`) or its exact title.
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub text: String,
    /// The sender's own work is not final until the receiver answers: it is held off Ready to
    /// land (`crate::readiness::Hold::Waiting`) until then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait: bool,
}

/// At most this many thread messages are taken from one report; the rest are dropped.
pub const MAX_MESSAGES: usize = 3;
/// A thread message longer than this is clipped.
pub const MESSAGE_LIMIT: usize = 2000;

/// One harness, tool, or sandbox friction item reported by a worker thread.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessIssue {
    #[serde(default)]
    pub what: String,
    #[serde(default)]
    pub evidence: String,
}

/// At most this many harness issues are taken from one report; the rest are dropped.
pub const MAX_HARNESS_ISSUES: usize = 8;
/// At most this many visual verification artifact names are taken from one report; the rest are dropped.
pub const MAX_ARTIFACTS: usize = 32;
/// Maximum character length of a harness issue's `what` summary.
pub const HARNESS_ISSUE_WHAT_LIMIT: usize = 300;
/// Maximum character length of a harness issue's `evidence` detail.
pub const HARNESS_ISSUE_EVIDENCE_LIMIT: usize = 500;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[expect(clippy::struct_excessive_bools, reason = "persisted loom-report JSON contract")]
pub struct Report {
    #[serde(default)]
    pub status: ReportStatus,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub question: Option<String>,
    /// A decision card: 2 to 4 answers to `question`. Anything else is dropped at parse time and
    /// the question stays a plain one that takes a typed answer.
    #[serde(default)]
    pub options: Vec<Choice>,
    /// True when the user may select more than one option on this decision card.
    #[serde(default, alias = "multiSelect", skip_serializing_if = "std::ops::Not::not")]
    pub multi_select: bool,
    /// 0-based index into `options` of the answer the worker recommends.
    #[serde(default)]
    pub recommended: Option<usize>,
    #[serde(default)]
    pub verify: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    /// Optional visual verification artifacts (screenshots, diagrams) written to `$LOOM_OUTBOX`.
    /// Items are decoded one by one, so a bad item never fails the report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<String>,
    #[serde(default)]
    pub remember: Vec<RememberItem>,
    /// Messages to other threads of this project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<ThreadMessage>,
    /// Threads this report suggests starting. Loom shows them as a suggestions card; only the
    /// user's press starts one. Items are decoded one by one, so a bad item never fails the report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggest_threads: Vec<crate::model::Suggestion>,
    /// Threads (ids or exact titles) this thread's work builds on: it lands after them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    /// What this turn did to the thread's safeguards (`checks::apply` takes them at turn end).
    /// Items are decoded one by one, so a bad item never fails the report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub safeguards: Vec<crate::checks::Reported>,
    /// Optional harness, tool, or sandbox friction items hit during this turn.
    /// Items are decoded one by one, so a bad item never fails the report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harness_issues: Vec<HarnessIssue>,
    /// Explicit signal from a scheduled run that it found something actionable for the user to
    /// review (advisory, regression, warning, or follow-up), even when `status == done` with no
    /// git changes. Defaults to `false`; unstructured scheduled reports fail-safe to actionable.
    #[serde(default, alias = "actionable", skip_serializing_if = "std::ops::Not::not")]
    pub findings: bool,
    /// False when the worker sent no valid block and this report was inferred from its text.
    #[serde(default = "yes", skip_deserializing)]
    pub structured: bool,
}

fn yes() -> bool {
    true
}

pub const SUMMARY_LIMIT: usize = 600;

/// Text appended to every thread brief.
pub const CONTRACT: &str = r#"End every turn with exactly one block as the last thing you write:
```loom-report
{"status":"done|needs_input|blocked|in_progress","summary":"<=600 chars: what you did and the result","question":null,
 "options":[],"multi_select":false,"recommended":null,
 "verify":"commands you ran and their result line, or null","files":["names you wrote to $LOOM_OUTBOX"],"artifacts":["screenshots written to $LOOM_OUTBOX"],
 "remember":[{"title":"...","kind":"decision|requirement|pitfall|preference|reference","content":"...","paths":["optional/glob/**"],"rejected_alternatives":["optional rejected option"],"explicit":false}],
 "messages":[], "suggest_threads":[], "safeguards":[], "harness_issues":[]}
```
Use "needs_input" with a "question" when you need a user decision. Use "blocked" when you cannot proceed.
When the question is a choice, provide 2 to 4 "options", each {"label":"<=40 chars","description":"one line: what happens if picked","destructive":false,"follow_up":null}. Set "multi_select": true when the user may choose more than one option. Set "recommended" to the 0-based index of your preferred option. Set "destructive": true on any option that deletes data or is hard to undo. Loom never pre-selects a destructive option as recommended. The user can still answer in their own words.
In research threads with options to choose before closing, attach an optional self-contained "follow_up": {"title":"...","prompt":"...","repo":null,"base":null,"kind":"code|research","effort":null,"done_when":[],"after":[]} to each option. Do not duplicate those options into "suggest_threads". The thread stays Waiting on you until the user chooses or closes it.
List only items in "remember" that future project threads need. Set "explicit": true only when the user asked you to remember it. Add optional "paths" globs when an entry applies to specific files or folders. Add "rejected_alternatives" for approaches you considered and ruled out.
If your work builds on another thread's unlanded branch or interface, add "after": ["<its id>"] so Loom lands that thread first.
To tell another project thread what it needs (a changed interface, a file to wait for, or a reply), add {"to":"<its id, e.g. t-0003>","text":"..."} to "messages". Loom delivers each message when your turn ends. Send at most 3 messages per turn. Never message yourself. Leave "messages" empty otherwise.
Add "wait": true to a message when your work is not final until that thread answers. Loom holds your thread off Ready to land until it replies.
To propose follow-up work as new threads, add up to 8 items to "suggest_threads", each {"title":"...","prompt":"...","repo":null,"base":null,"kind":null,"effort":null}. Loom shows them as a Start card. Nothing starts until the user presses Start. Write each "prompt" so it is self-contained. The new thread sees only that text, not your conversation. Suggest only work outside your own task. Leave "suggest_threads" empty otherwise.
Report on your safeguards (see "Safeguards" in your brief) in "safeguards". To update one, pass its id: {"id":2,"status":"verified|failed|needs_you","evidence":"the command and its result line, a file:line, or a snapshot path"}. To add a safeguard, omit "id": {"text":"the risk to prove","why":"one line"}. Include "status" and "evidence" if you already checked it. Add at most 3 new safeguards per turn. Use {"id":N,"status":"removed"} only for a safeguard you added. Only the user can confirm a safeguard.
If you hit harness, tool, or sandbox friction (broken command, stale rule, flaky check), report it in "harness_issues": [{"what":"...","evidence":"..."}]. Omit or leave it empty otherwise."#;

/// Extra contract appended to scheduled-job thread briefs so read-only Research runs explicitly
/// distinguish clean runs (`"findings": false`) from actionable findings (`"findings": true`).
pub const SCHEDULED_CONTRACT: &str = "\n## Scheduled run contract\n\
This is a scheduled recurring job. Set `\"findings\": true` in your `loom-report` JSON whenever you find anything actionable — a security advisory, test failure, regression, stale blocker, or anything the user should review — even in a read-only Research run with no file changes. Leave `\"findings\": false` ONLY when everything is clean and nothing needs attention (clean runs auto-resolve into Coordinator's quiet away digest).";

/// At most this many suggested threads are taken from one report (the same cap as the
/// coordinator's `suggest_threads`).
pub const MAX_SUGGESTIONS: usize = 8;

/// Split a turn's final text into the parsed report and the text to display.
pub fn parse(final_text: &str) -> (Report, String) {
    if let Some((start, end, body)) = find_block(final_text)
        && let Some((mut r, sugg, guards, issues, artifacts)) = decode(body.trim()) {
            r.structured = true;
            r.summary = crate::model::clip(r.summary.trim(), SUMMARY_LIMIT);
            r.question = r.question.filter(|q| !q.trim().is_empty());
            tidy_options(&mut r);
            r.suggest_threads = sugg;
            r.safeguards = guards;
            r.harness_issues = issues;
            r.artifacts = artifacts;
            r.messages.retain(|m| !m.to.trim().is_empty() && !m.text.trim().is_empty());
            r.messages.truncate(MAX_MESSAGES);
            for m in &mut r.messages {
                m.to = m.to.trim().to_owned();
                m.text = crate::model::clip(m.text.trim(), MESSAGE_LIMIT);
            }
            let mut shown = String::new();
            shown.push_str(final_text[..start].trim_end());
            let tail = final_text[end..].trim();
            if !tail.is_empty() {
                shown.push_str("\n\n");
                shown.push_str(tail);
            }
            if r.summary.is_empty() {
                r.summary = tail_summary(&shown);
            }
            return (r, shown);
        }
    (infer(final_text), final_text.trim_end().to_owned())
}

/// Decode a block's JSON. `suggest_threads`, `safeguards`, `harness_issues`, and `artifacts` are
/// taken out first so a malformed item never fails the report. A `ui` key is ignored.
type Decoded = (Report, Vec<crate::model::Suggestion>, Vec<crate::checks::Reported>, Vec<HarnessIssue>, Vec<String>);

fn decode(body: &str) -> Option<Decoded> {
    let mut v: serde_json::Value = serde_json::from_str(body).ok()?;
    let guards = match v.as_object_mut().and_then(|o| o.remove("safeguards")) {
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(safeguard).collect(),
        _ => Vec::new(),
    };
    let issues = match v.as_object_mut().and_then(|o| o.remove("harness_issues")) {
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(harness_issue).take(MAX_HARNESS_ISSUES).collect(),
        _ => Vec::new(),
    };
    let artifacts = match v.as_object_mut().and_then(|o| o.remove("artifacts")) {
        Some(serde_json::Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned))
            .take(MAX_ARTIFACTS)
            .collect(),
        _ => Vec::new(),
    };
    let sugg = match v.as_object_mut().and_then(|o| o.remove("suggest_threads")) {
        Some(serde_json::Value::Array(a)) => a
            .into_iter()
            .filter_map(|i| serde_json::from_value::<crate::model::Suggestion>(i).ok())
            .map(|i| crate::model::Suggestion { title: i.title.trim().to_owned(), prompt: i.prompt.trim().to_owned(), started: None, ..i })
            .collect(),
        _ => Vec::new(),
    };
    let r = serde_json::from_value::<Report>(v).ok()?;
    Some((r, sugg, guards, issues, artifacts))
}

/// One `harness_issues` item, read leniently: strings are trimmed and bounded, and an item
/// without a non-empty `what` is dropped.
fn harness_issue(v: &serde_json::Value) -> Option<HarnessIssue> {
    let o = v.as_object()?;
    let s = |k: &str| o.get(k).and_then(|x| x.as_str()).map(|x| x.trim()).unwrap_or("");
    let what = crate::model::clip(s("what"), HARNESS_ISSUE_WHAT_LIMIT);
    if what.is_empty() {
        return None;
    }
    let evidence = crate::model::clip(s("evidence"), HARNESS_ISSUE_EVIDENCE_LIMIT);
    Some(HarnessIssue { what, evidence })
}

/// One `safeguards` item, read leniently: an id may be a number or a string (`"2"`, `"[2]"`),
/// strings are trimmed. An item with neither an id nor text is dropped.
fn safeguard(v: &serde_json::Value) -> Option<crate::checks::Reported> {
    let o = v.as_object()?;
    let s = |k: &str| o.get(k).and_then(|x| x.as_str()).map(|x| x.trim().to_owned()).unwrap_or_default();
    let id = match o.get("id") {
        Some(serde_json::Value::Number(n)) => n.as_u64(),
        Some(serde_json::Value::String(t)) => t.trim().trim_matches(|c| c == '[' || c == ']').parse().ok(),
        _ => None,
    };
    let item = crate::checks::Reported { id, text: s("text"), why: s("why"), status: s("status"), evidence: s("evidence") };
    (item.id.is_some() || !item.text.is_empty()).then_some(item)
}

/// Keep a decision card only when it is a real one: a question to answer, 2 to 4 options with
/// labels, each bounded. A recommendation that points nowhere is dropped, not guessed.
fn tidy_options(r: &mut Report) {
    let mut opts: Vec<Choice> = std::mem::take(&mut r.options)
        .into_iter()
        .map(|c| {
            let follow_up = c.follow_up.and_then(|mut s| {
                s.title = s.title.trim().to_owned();
                s.prompt = s.prompt.trim().to_owned();
                s.started = None;
                (!s.title.is_empty() && !s.prompt.is_empty()).then_some(s)
            });
            Choice {
                label: crate::model::clip(c.label.trim(), LABEL_LIMIT),
                description: crate::model::clip(c.description.trim(), CONSEQUENCE_LIMIT),
                destructive: c.destructive,
                follow_up,
            }
        })
        .collect();
    let valid = r.question.is_some() && (2..=4).contains(&opts.len()) && opts.iter().all(|c| !c.label.is_empty());
    if !valid {
        opts.clear();
        r.multi_select = false;
    }
    r.recommended = r.recommended.filter(|&i| i < opts.len() && !opts[i].destructive);
    r.options = opts;
}

/// No valid block: infer the least-surprising report. A trailing question means the worker is
/// waiting on the user; anything else counts as done so the thread never looks stuck "working".
fn infer(text: &str) -> Report {
    let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let asks = last.ends_with('?');
    Report {
        status: if asks { ReportStatus::NeedsInput } else { ReportStatus::Done },
        summary: tail_summary(text),
        question: asks.then(|| last.to_owned()),
        structured: false,
        ..Report::default()
    }
}

fn tail_summary(text: &str) -> String {
    let t = text.trim();
    let n = t.chars().count();
    if n <= SUMMARY_LIMIT {
        return t.to_owned();
    }
    let tail: String = t.chars().skip(n - (SUMMARY_LIMIT - 1)).collect();
    format!("…{tail}")
}

/// Where the JSON object at `at` ends (`at` when none is there): a code block quoted in one of its
/// strings also has a "```", which closes nothing.
fn json_end(text: &str, at: usize) -> usize {
    let mut values = serde_json::Deserializer::from_str(&text[at..]).into_iter::<serde_json::Value>();
    let object = text[at..].trim_start().starts_with('{') && matches!(values.next(), Some(Ok(_)));
    if object { at + values.byte_offset() } else { at }
}

/// The last fence that opens with `tag` and is not itself inside another fence's JSON.
fn last_open(text: &str, tag: &str) -> Option<usize> {
    let (mut last, mut inside) = (None, 0);
    for (open, _) in text.match_indices("```") {
        if open >= inside {
            last = if text[open..].starts_with(tag) { Some(open) } else { last };
            inside = text[open..].find('\n').map_or(0, |nl| json_end(text, open + nl + 1));
        }
    }
    last
}

/// Byte range of the last report block (including its fences, and a label line before it) and its
/// body. Models write it three ways, all taken: a ```` ```loom-report ```` fence (as asked); a line
/// that says `loom-report` (bold or with a colon, too) right before a ```` ```json ```` or bare
/// fence (seen from haiku in the real r23 check); and a ```` ```json ```` fence that ends the
/// message and holds a `status`. The latest of them wins.
fn find_block(text: &str) -> Option<(usize, usize, &str)> {
    let fenced = |open: usize| -> Option<(usize, usize, &str)> {
        let body_start = open + text[open..].find('\n')? + 1;
        let from = json_end(text, body_start);
        let (body_end, end) = match text[from..].find("```") {
            Some(rel) => (from + rel, from + rel + 3),
            // An unterminated fence at the very end still counts.
            None => (text.len(), text.len()),
        };
        Some((open, end, &text[body_start..body_end]))
    };
    let mut found: Vec<(usize, usize, &str)> = Vec::new();
    if let Some(open) = last_open(text, "```loom-report") {
        found.extend(fenced(open));
    }
    // A label line, then a plain or json fence.
    let mut line_start = 0;
    // A fence line whose info string is empty or json (trailing spaces and CRLF allowed).
    let plain_fence = |at: usize| -> bool {
        let line = text[at..].split('\n').next().unwrap_or("").trim_end();
        line.strip_prefix("```").is_some_and(|info| matches!(info.trim(), "" | "json"))
    };
    for line in text.split_inclusive('\n') {
        let label = line.trim().trim_matches(|c| c == '*' || c == '`' || c == ':' || c == ' ').eq_ignore_ascii_case("loom-report");
        if label {
            let after = line_start + line.len();
            let rest = &text[after..];
            let skipped = rest.len() - rest.trim_start_matches(['\n', ' ', '\r']).len();
            let fence = after + skipped;
            if plain_fence(fence)
                && let Some((_, end, body)) = fenced(fence) {
                    found.push((line_start, end, body));
                }
        }
        line_start += line.len();
    }
    // A json fence that ends the message and reads as a report: one of the report's own statuses
    // and its summary or question, so an API example that ends an answer is left alone.
    if let Some(open) = last_open(text, "```json")
        && let Some((s, e, body)) = fenced(open)
        && text[e..].trim().is_empty()
        && serde_json::from_str::<serde_json::Value>(body).is_ok_and(|v| {
            let status = v.get("status").and_then(|s| s.as_str()).unwrap_or("");
            let words = ["summary", "question"].iter().any(|k| v.get(*k).is_some_and(|s| s.is_string()));
            matches!(status, "done" | "needs_input" | "blocked" | "in_progress") && words
        })
    {
        found.push((s, e, body));
    }
    found.into_iter().max_by_key(|(s, _, _)| *s).map(|(s, e, b)| {
        // A label line just before a json fence goes with it.
        let before = text[..s].trim_end_matches(['\n', ' ']);
        let label_at = before.rfind('\n').map_or(0, |i| i + 1);
        let is_label = before[label_at..].trim().trim_matches(|c| c == '*' || c == '`' || c == ':' || c == ' ').eq_ignore_ascii_case("loom-report");
        (if is_label && !text[s..].starts_with("```loom-report") { label_at } else { s }, e, b)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_found_however_the_model_fenced_it() {
        // As haiku wrote it in the real r23 check: the label on its own line, then a json fence.
        let text = "Which language: English or French?\n\n1. **English (recommended)**\n2. **French**\n\nloom-report\n```json\n{\"status\":\"needs_input\",\"summary\":\"Asked\",\"question\":\"English or French?\",\"options\":[{\"label\":\"English\"},{\"label\":\"French\"}],\"recommended\":0}\n```";
        let (r, shown) = parse(text);
        assert_eq!(r.status, ReportStatus::NeedsInput);
        assert_eq!(r.options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["English", "French"]);
        assert_eq!(r.recommended, Some(0));
        assert!(!shown.contains("loom-report") && !shown.contains("needs_input"), "the block and its label are not shown: {shown}");
        assert!(shown.ends_with("2. **French**"));
        for label in ["**loom-report**", "loom-report:", "`loom-report`"] {
            let (r, _) = parse(&format!("ok\n{label}\n```\n{{\"status\":\"blocked\",\"summary\":\"s\"}}\n```"));
            assert_eq!(r.status, ReportStatus::Blocked, "{label}");
        }
        // A json fence that ends the message and reads as a report.
        let (r, shown) = parse("Done.\n```json\n{\"status\":\"done\",\"summary\":\"Fixed it\"}\n```\n");
        assert_eq!((r.status, r.summary.as_str(), shown.as_str()), (ReportStatus::Done, "Fixed it", "Done."));
        // Ordinary json in the middle of an answer is not a report, nor is an API example that
        // ends one.
        let (_, shown) = parse("Here is the config:\n```json\n{\"status\":\"on\"}\n```\nThat is all.");
        assert!(shown.contains("\"status\":\"on\""));
        let (_, shown) = parse("The API answers:\n```json\n{\"status\": \"ok\", \"code\": 200}\n```");
        assert!(shown.contains("\"code\": 200"), "{shown}");
        // A code block quoted in a string neither ends the report nor starts another one.
        for tag in ["```loom-report", "loom-report\n```json", "```json"] {
            for quoted in [r"Run:\n```sh\nmake\n```\nThen push.", r"```loom-report\n{}\n```", r"```json\n{}\n```"] {
                let (r, shown) = parse(&format!("Done.\n{tag}\n{{\"status\":\"needs_input\",\"summary\":\"{quoted}\",\"question\":\"Go?\"}}\n```"));
                assert_eq!((r.status, shown.as_str()), (ReportStatus::NeedsInput, "Done."), "{tag} {quoted}");
                assert!(r.summary.contains("```"), "{tag} {quoted}: {}", r.summary);
            }
        }
        // Named in a sentence first, then written.
        let (r, _) = parse("I will end with a ```loom-report block.\n```loom-report\n{\"status\":\"blocked\",\"summary\":\"s\"}\n```");
        assert_eq!(r.status, ReportStatus::Blocked);
        // A label before a fence with trailing spaces and CRLF still counts.
        let (r, _) = parse("ok\r\nloom-report\r\n```   \r\n{\"status\":\"blocked\",\"summary\":\"s\"}\r\n```");
        assert_eq!(r.status, ReportStatus::Blocked);
    }

    #[test]
    fn thread_messages_are_trimmed_capped_and_need_a_target_and_text() {
        let text = "ok\n```loom-report\n{\"status\":\"done\",\"summary\":\"s\",\"messages\":[{\"to\":\" t-0002 \",\"text\":\" API renamed \"},{\"to\":\"\",\"text\":\"x\"},{\"to\":\"t-0003\",\"text\":\"  \"},{\"to\":\"a\",\"text\":\"1\"},{\"to\":\"b\",\"text\":\"2\"},{\"to\":\"c\",\"text\":\"3\"}]}\n```";
        let (r, _) = parse(text);
        assert_eq!(r.messages.len(), MAX_MESSAGES);
        assert_eq!(r.messages[0], ThreadMessage { to: "t-0002".into(), text: "API renamed".into(), wait: false });
        assert_eq!(r.messages[2].to, "b");
        let (r, _) = parse("```loom-report\n{\"status\":\"done\",\"summary\":\"s\",\"messages\":[{\"to\":\"t-0002\",\"text\":\"Which name?\",\"wait\":true}]}\n```");
        assert!(r.messages[0].wait, "a message can ask the sender to wait for the answer");
        assert!(CONTRACT.contains("\"wait\": true"));
        // A report without the field has none, and does not write an empty list back out.
        let (r, _) = parse("```loom-report\n{\"status\":\"done\",\"summary\":\"s\"}\n```");
        assert!(r.messages.is_empty());
        assert!(!serde_json::to_string(&r).unwrap().contains("messages"));
    }

    #[test]
    fn parses_a_block_and_strips_it_from_the_shown_text() {
        let text = "I fixed the test.\n\n```loom-report\n{\"status\":\"done\",\"summary\":\"Fixed\",\"question\":null,\"verify\":\"cargo test: ok\",\"files\":[\"notes.md\"],\"remember\":[{\"title\":\"TZ\",\"kind\":\"pitfall\",\"content\":\"needs UTC\",\"paths\":[\"crates/loom-core/src/memory.rs\"],\"rejected_alternatives\":[\"Local timezone\"]}]}\n```\n";
        let (r, shown) = parse(text);
        assert!(r.structured);
        assert_eq!(r.status, ReportStatus::Done);
        assert_eq!(r.summary, "Fixed");
        assert_eq!(r.files, vec!["notes.md"]);
        assert_eq!(r.remember[0].title, "TZ");
        assert_eq!(r.remember[0].paths, vec!["crates/loom-core/src/memory.rs"]);
        assert_eq!(r.remember[0].rejected_alternatives, vec!["Local timezone"]);
        assert!(!r.remember[0].explicit);
        assert_eq!(shown, "I fixed the test.");
    }

    #[test]
    fn needs_input_keeps_the_question() {
        let (r, _) = parse("x\n```loom-report\n{\"status\":\"needs_input\",\"summary\":\"s\",\"question\":\"Which DB?\"}\n```");
        assert_eq!(r.status, ReportStatus::NeedsInput);
        assert_eq!(r.question.as_deref(), Some("Which DB?"));
    }

    #[test]
    fn a_decision_card_keeps_its_options_and_recommendation() {
        let (r, _) = parse("x\n```loom-report\n{\"status\":\"needs_input\",\"summary\":\"s\",\"question\":\"Which DB?\",\"options\":[{\"label\":\"Postgres\",\"consequence\":\"Needs a server\"},{\"label\":\"SQLite\",\"consequence\":\"One file, no server\"}],\"recommended\":1}\n```");
        assert_eq!(r.options.len(), 2);
        assert_eq!(r.options[1].label, "SQLite");
        assert_eq!(r.recommended, Some(1));
    }

    #[test]
    fn a_destructive_option_is_never_recommended() {
        let (r, _) = parse("x\n```loom-report\n{\"status\":\"needs_input\",\"summary\":\"s\",\"question\":\"Reset cache?\",\"options\":[{\"label\":\"Archive\",\"consequence\":\"Keeps backup\"},{\"label\":\"Delete\",\"consequence\":\"Permanent\",\"destructive\":true}],\"recommended\":1}\n```");
        assert_eq!(r.options.len(), 2);
        assert!(!r.options[0].destructive);
        assert!(r.options[1].destructive);
        assert_eq!(r.recommended, None);
        // Recommending a non-destructive option alongside a destructive one still works.
        let (r2, _) = parse("x\n```loom-report\n{\"status\":\"needs_input\",\"summary\":\"s\",\"question\":\"Reset cache?\",\"options\":[{\"label\":\"Archive\",\"consequence\":\"Keeps backup\"},{\"label\":\"Delete\",\"consequence\":\"Permanent\",\"destructive\":true}],\"recommended\":0}\n```");
        assert_eq!(r2.recommended, Some(0));
    }

    #[test]
    fn a_bad_decision_card_degrades_to_a_plain_question() {
        // One option is not a choice; a recommendation out of range is dropped.
        let (r, _) = parse("```loom-report\n{\"status\":\"needs_input\",\"summary\":\"s\",\"question\":\"Q?\",\"options\":[{\"label\":\"A\"}],\"recommended\":0}\n```");
        assert!(r.options.is_empty());
        assert_eq!(r.recommended, None);
        assert_eq!(r.question.as_deref(), Some("Q?"));
        let (r, _) = parse("```loom-report\n{\"status\":\"needs_input\",\"summary\":\"s\",\"question\":\"Q?\",\"options\":[{\"label\":\"A\"},{\"label\":\"B\"}],\"recommended\":5}\n```");
        assert_eq!(r.options.len(), 2);
        assert_eq!(r.recommended, None);
        // No question, no card; empty labels, no card.
        let (r, _) = parse("```loom-report\n{\"status\":\"done\",\"summary\":\"s\",\"options\":[{\"label\":\"A\"},{\"label\":\"B\"}]}\n```");
        assert!(r.options.is_empty());
        let (r, _) = parse("```loom-report\n{\"status\":\"needs_input\",\"summary\":\"s\",\"question\":\"Q?\",\"options\":[{\"label\":\" \"},{\"label\":\"B\"}]}\n```");
        assert!(r.options.is_empty());
    }

    #[test]
    fn a_missing_block_is_inferred_not_invented() {
        let (r, shown) = parse("All done, tests pass.");
        assert!(!r.structured);
        assert_eq!(r.status, ReportStatus::Done);
        assert_eq!(shown, "All done, tests pass.");
        let (q, _) = parse("I can do A or B.\nWhich one do you want?");
        assert_eq!(q.status, ReportStatus::NeedsInput);
        assert_eq!(q.question.as_deref(), Some("Which one do you want?"));
    }

    #[test]
    fn malformed_json_falls_back_and_keeps_the_text() {
        let text = "Did it.\n```loom-report\n{not json}\n```";
        let (r, shown) = parse(text);
        assert!(!r.structured);
        assert!(shown.contains("{not json}"));
    }

    #[test]
    fn the_last_block_wins_and_long_summaries_are_bounded() {
        let long = "y".repeat(2000);
        let text = format!("```loom-report\n{{\"status\":\"blocked\",\"summary\":\"old\"}}\n```\nmore\n```loom-report\n{{\"status\":\"done\",\"summary\":\"{long}\"}}\n```");
        let (r, shown) = parse(&text);
        assert_eq!(r.status, ReportStatus::Done);
        assert_eq!(r.summary.chars().count(), SUMMARY_LIMIT);
        assert!(shown.contains("old"));
    }

    #[test]
    fn an_unterminated_fence_at_the_end_still_parses() {
        let (r, shown) = parse("ok\n```loom-report\n{\"status\":\"done\",\"summary\":\"s\"}");
        assert!(r.structured);
        assert_eq!(shown, "ok");
    }

    #[test]
    fn a_ui_key_in_a_report_is_ignored_and_never_fails_it() {
        let (r, shown) = parse("ok\n```loom-report\n{\"status\":\"in_progress\",\"summary\":\"s\",\"ui\":[{\"kind\":\"progress\",\"steps\":[]}]}\n```");
        assert!(r.structured);
        assert_eq!(r.status, ReportStatus::InProgress);
        assert_eq!(shown, "ok");
        assert!(!serde_json::to_string(&r).unwrap().contains("\"ui\""));
    }

    #[test]
    fn suggested_threads_are_decoded_item_by_item() {
        let text = "ok\n```loom-report\n{\"status\":\"done\",\"summary\":\"s\",\"suggest_threads\":[{\"title\":\" Add docs \",\"prompt\":\" Write docs/x.md \",\"repo\":\"loom\",\"base\":\"main\",\"effort\":\"low\",\"started\":\"t-0009\"},{\"title\":7},\"junk\"]}\n```";
        let (r, _) = parse(text);
        assert!(r.structured, "a bad item never fails the report");
        assert_eq!(r.suggest_threads.len(), 1);
        let s = &r.suggest_threads[0];
        assert_eq!((s.title.as_str(), s.prompt.as_str(), s.repo.as_deref(), s.base.as_deref(), s.effort.as_deref()), ("Add docs", "Write docs/x.md", Some("loom"), Some("main"), Some("low")));
        assert_eq!(s.started, None, "a report cannot mark its own suggestion started");
        // Old reports have no field and write none back.
        let (r, _) = parse("```loom-report\n{\"status\":\"done\",\"summary\":\"s\"}\n```");
        assert!(r.structured && r.suggest_threads.is_empty());
        assert!(!serde_json::to_string(&r).unwrap().contains("suggest_threads"));
        assert!(CONTRACT.contains("\"suggest_threads\"") && CONTRACT.contains("presses Start") && CONTRACT.contains("self-contained"));
    }

    #[test]
    fn safeguards_are_decoded_item_by_item() {
        let text = "ok\n```loom-report\n{\"status\":\"done\",\"summary\":\"s\",\"safeguards\":[{\"id\":2,\"status\":\" verified \",\"evidence\":\"cargo test: ok\"},{\"id\":\"[3]\",\"status\":\"needs_you\"},{\"text\":\" Old file loads \",\"why\":\"users have lists\"},{\"why\":\"no id, no text\"},\"junk\",7]}\n```";
        let (r, _) = parse(text);
        assert!(r.structured, "a bad item never fails the report");
        assert_eq!(r.safeguards.len(), 3);
        assert_eq!((r.safeguards[0].id, r.safeguards[0].status.as_str(), r.safeguards[0].evidence.as_str()), (Some(2), "verified", "cargo test: ok"));
        assert_eq!(r.safeguards[1].id, Some(3));
        assert_eq!((r.safeguards[2].id, r.safeguards[2].text.as_str(), r.safeguards[2].why.as_str()), (None, "Old file loads", "users have lists"));
        // Stored and read back, they stay; a report without them writes none.
        let back: Report = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back.safeguards, r.safeguards);
        let (r, _) = parse("```loom-report\n{\"status\":\"done\",\"summary\":\"s\",\"safeguards\":\"none\"}\n```");
        assert!(r.structured && r.safeguards.is_empty());
        assert!(!serde_json::to_string(&r).unwrap().contains("safeguards"));
        assert!(CONTRACT.contains("\"safeguards\":[]") && CONTRACT.contains("\"status\":\"removed\"") && CONTRACT.contains("Only the user can confirm"));
    }

    #[test]
    fn harness_issues_are_decoded_item_by_item_and_bounded() {
        let long_what = "w".repeat(HARNESS_ISSUE_WHAT_LIMIT + 50);
        let long_ev = "e".repeat(HARNESS_ISSUE_EVIDENCE_LIMIT + 50);
        let text = format!(
            "ok\n```loom-report\n{{\"status\":\"done\",\"summary\":\"s\",\"harness_issues\":[{{\"what\":\" git hook failed \",\"evidence\":\" exit 1 \"}},{{\"what\":\"{long_what}\",\"evidence\":\"{long_ev}\"}},{{\"what\":\"  \",\"evidence\":\"ignored\"}},{{\"evidence\":\"no what\"}},\"junk\",7]}}\n```"
        );
        let (r, _) = parse(&text);
        assert!(r.structured, "a bad item never fails the report");
        assert_eq!(r.harness_issues.len(), 2);
        assert_eq!(r.harness_issues[0], HarnessIssue { what: "git hook failed".into(), evidence: "exit 1".into() });
        assert_eq!(r.harness_issues[1].what.chars().count(), HARNESS_ISSUE_WHAT_LIMIT);
        assert_eq!(r.harness_issues[1].evidence.chars().count(), HARNESS_ISSUE_EVIDENCE_LIMIT);
        // Stored and read back, they stay; a report without them writes none.
        let back: Report = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back.harness_issues, r.harness_issues);
        let (r, _) = parse("```loom-report\n{\"status\":\"done\",\"summary\":\"s\",\"harness_issues\":\"none\"}\n```");
        assert!(r.structured && r.harness_issues.is_empty());
        assert!(!serde_json::to_string(&r).unwrap().contains("harness_issues"));
        // Capped at MAX_HARNESS_ISSUES.
        let many: Vec<serde_json::Value> = (0..MAX_HARNESS_ISSUES + 4)
            .map(|i| serde_json::json!({"what": format!("issue {i}"), "evidence": "ev"}))
            .collect();
        let (r, _) = parse(&format!("```loom-report\n{{\"status\":\"done\",\"summary\":\"s\",\"harness_issues\":{}}}\n```", serde_json::Value::Array(many)));
        assert_eq!(r.harness_issues.len(), MAX_HARNESS_ISSUES);
        assert!(CONTRACT.contains("\"harness_issues\":[]") && CONTRACT.contains("{\"what\":\"...\",\"evidence\":\"...\"}"));
    }

    #[test]
    fn artifacts_are_decoded_leniently_capped_and_round_trip() {
        let text = "ok\n```loom-report\n{\"status\":\"done\",\"summary\":\"s\",\"artifacts\":[\" shot-dark.png \",\"  \",42,null,{\"a\":1},\"diagram.svg\"]}\n```";
        let (r, _) = parse(text);
        assert!(r.structured, "a bad artifact item never fails the report");
        assert_eq!(r.artifacts, vec!["shot-dark.png", "diagram.svg"]);
        let json = serde_json::to_string(&r).unwrap();
        let back: Report = serde_json::from_str(&json).unwrap();
        assert_eq!(back.artifacts, r.artifacts);

        // Non-array artifacts field degrades cleanly and omits when empty.
        let (r, _) = parse("```loom-report\n{\"status\":\"done\",\"summary\":\"s\",\"artifacts\":\"none\"}\n```");
        assert!(r.structured && r.artifacts.is_empty());
        assert!(!serde_json::to_string(&r).unwrap().contains("artifacts"));

        // Capped at MAX_ARTIFACTS.
        let many: Vec<serde_json::Value> = (0..MAX_ARTIFACTS + 5).map(|i| serde_json::Value::String(format!("snap-{i}.png"))).collect();
        let (r, _) = parse(&format!("```loom-report\n{{\"status\":\"done\",\"summary\":\"s\",\"artifacts\":{}}}\n```", serde_json::Value::Array(many)));
        assert_eq!(r.artifacts.len(), MAX_ARTIFACTS);
        assert!(CONTRACT.contains("\"artifacts\":[\"screenshots written to $LOOM_OUTBOX\"]"));
    }

    #[test]
    fn multi_select_and_follow_up_options_parse_and_sanitize() {
        let text = "Prototyped options.\n```loom-report\n{\"status\":\"done\",\"summary\":\"3 options\",\"question\":\"Which to build?\",\"multiSelect\":true,\"recommended\":1,\"options\":[{\"label\":\"Option A\",\"description\":\"Dots\",\"follow_up\":{\"title\":\" Build A \",\"prompt\":\" Impl A \",\"repo\":\"loom\",\"kind\":\"code\"}},{\"label\":\"Option B\",\"description\":\"Edge\",\"follow_up\":{\"title\":\"  \",\"prompt\":\"missing title\"}},{\"label\":\"Option C\",\"description\":\"Popover\",\"follow_up\":{\"title\":\"Build C\",\"prompt\":\"Impl C\",\"kind\":\"research\"}}]}\n```";
        let (r, _) = parse(text);
        assert!(r.multi_select);
        assert_eq!(r.recommended, Some(1));
        assert_eq!(r.options.len(), 3);
        let fa = r.options[0].follow_up.as_ref().expect("valid follow_up");
        assert_eq!((fa.title.as_str(), fa.prompt.as_str(), fa.repo.as_deref()), ("Build A", "Impl A", Some("loom")));
        assert!(r.options[1].follow_up.is_none(), "empty title follow_up dropped");
        assert_eq!(r.options[2].follow_up.as_ref().unwrap().kind.as_deref(), Some("research"));

        // Invalid options clear multi_select as well.
        let (bad, _) = parse("```loom-report\n{\"status\":\"done\",\"summary\":\"s\",\"question\":\"Q?\",\"multi_select\":true,\"options\":[{\"label\":\"Only one\"}]}\n```");
        assert!(bad.options.is_empty());
        assert!(!bad.multi_select);
    }

    #[test]
    fn the_contract_leaves_cards_to_openui() {
        // Cards are openui fences in the reply.
        assert!(!CONTRACT.contains("\"ui\"") && !CONTRACT.contains("at most 30 steps"));
    }
}
