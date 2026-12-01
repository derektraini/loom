//! The worker report contract. Every thread turn should end with one fenced `loom-report` JSON
//! block; this module finds it, strips it from the text shown to the user, and degrades honestly
//! when it is missing or malformed.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    pub kind: String,
    #[serde(default)]
    pub content: String,
    /// The user asked this thread to remember it: applied immediately, not curated.
    #[serde(default)]
    pub explicit: bool,
}

/// A decision card's answers share the question card's option type (label + description).
pub use crate::questions::QOption as Choice;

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
}

/// At most this many thread messages are taken from one report; the rest are dropped.
pub const MAX_MESSAGES: usize = 3;
/// A thread message longer than this is clipped.
pub const MESSAGE_LIMIT: usize = 2000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
    /// 0-based index into `options` of the answer the worker recommends.
    #[serde(default)]
    pub recommended: Option<usize>,
    #[serde(default)]
    pub verify: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub remember: Vec<RememberItem>,
    /// Messages to other threads of this project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<ThreadMessage>,
    /// False when the worker sent no valid block and this report was inferred from its text.
    #[serde(default = "yes", skip_deserializing)]
    pub structured: bool,
}

fn yes() -> bool {
    true
}

pub const SUMMARY_LIMIT: usize = 600;

/// Text appended to every thread brief.
pub const CONTRACT: &str = r#"End every turn with exactly one block, as the last thing you write:
```loom-report
{"status":"done|needs_input|blocked|in_progress","summary":"<=600 chars: what you did and the result","question":null,
 "options":[],"recommended":null,
 "verify":"commands you ran and their result line, or null","files":["names you wrote to $LOOM_OUTBOX"],
 "remember":[{"title":"...","kind":"decision|requirement|pitfall|preference|reference","content":"...","explicit":false}],
 "messages":[]}
```
Use "needs_input" with a "question" when you need the user to decide something, "blocked" when you cannot proceed.
When the question is a choice, also give 2 to 4 "options", each {"label":"<=40 chars","description":"one line: what happens if picked"},
and "recommended": the 0-based index of the one you would pick. The user can still answer in their own words.
Only list things in "remember" that future threads of this project would need; set "explicit" to true only when the user asked you to remember it.
To tell another thread of this project something it needs (an interface you changed, a file it should wait for, an answer to its message), add {"to":"<its id, e.g. t-0003>","text":"..."} to "messages"; it is delivered to that thread when your turn ends. At most 3 per turn; never message yourself; leave it empty otherwise."#;

/// Split a turn's final text into the parsed report and the text to display.
pub fn parse(final_text: &str) -> (Report, String) {
    if let Some((start, end, body)) = find_block(final_text) {
        if let Ok(mut r) = serde_json::from_str::<Report>(body.trim()) {
            r.structured = true;
            r.summary = crate::model::clip(r.summary.trim(), SUMMARY_LIMIT);
            r.question = r.question.filter(|q| !q.trim().is_empty());
            tidy_options(&mut r);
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
    }
    (infer(final_text), final_text.trim_end().to_owned())
}

/// Keep a decision card only when it is a real one: a question to answer, 2 to 4 options with
/// labels, each bounded. A recommendation that points nowhere is dropped, not guessed.
fn tidy_options(r: &mut Report) {
    let mut opts: Vec<Choice> = std::mem::take(&mut r.options)
        .into_iter()
        .map(|c| Choice { label: crate::model::clip(c.label.trim(), LABEL_LIMIT), description: crate::model::clip(c.description.trim(), CONSEQUENCE_LIMIT) })
        .collect();
    let valid = r.question.is_some() && (2..=4).contains(&opts.len()) && opts.iter().all(|c| !c.label.is_empty());
    if !valid {
        opts.clear();
    }
    r.recommended = r.recommended.filter(|&i| i < opts.len());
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

/// Byte range of the last ```` ```loom-report ```` fence (including the fences) and its body.
fn find_block(text: &str) -> Option<(usize, usize, &str)> {
    let open = text.rfind("```loom-report")?;
    let body_start = open + text[open..].find('\n')? + 1;
    let (body_end, end) = match text[body_start..].find("```") {
        Some(rel) => (body_start + rel, body_start + rel + 3),
        // An unterminated fence at the very end still counts.
        None => (text.len(), text.len()),
    };
    Some((open, end, &text[body_start..body_end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_messages_are_trimmed_capped_and_need_a_target_and_text() {
        let text = "ok\n```loom-report\n{\"status\":\"done\",\"summary\":\"s\",\"messages\":[{\"to\":\" t-0002 \",\"text\":\" API renamed \"},{\"to\":\"\",\"text\":\"x\"},{\"to\":\"t-0003\",\"text\":\"  \"},{\"to\":\"a\",\"text\":\"1\"},{\"to\":\"b\",\"text\":\"2\"},{\"to\":\"c\",\"text\":\"3\"}]}\n```";
        let (r, _) = parse(text);
        assert_eq!(r.messages.len(), MAX_MESSAGES);
        assert_eq!(r.messages[0], ThreadMessage { to: "t-0002".into(), text: "API renamed".into() });
        assert_eq!(r.messages[2].to, "b");
        // A report without the field has none, and does not write an empty list back out.
        let (r, _) = parse("```loom-report\n{\"status\":\"done\",\"summary\":\"s\"}\n```");
        assert!(r.messages.is_empty());
        assert!(!serde_json::to_string(&r).unwrap().contains("messages"));
    }

    #[test]
    fn parses_a_block_and_strips_it_from_the_shown_text() {
        let text = "I fixed the test.\n\n```loom-report\n{\"status\":\"done\",\"summary\":\"Fixed\",\"question\":null,\"verify\":\"cargo test: ok\",\"files\":[\"notes.md\"],\"remember\":[{\"title\":\"TZ\",\"kind\":\"pitfall\",\"content\":\"needs UTC\"}]}\n```\n";
        let (r, shown) = parse(text);
        assert!(r.structured);
        assert_eq!(r.status, ReportStatus::Done);
        assert_eq!(r.summary, "Fixed");
        assert_eq!(r.files, vec!["notes.md"]);
        assert_eq!(r.remember[0].title, "TZ");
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
}
