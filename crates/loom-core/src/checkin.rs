//! Check-in noise rules on top of Loom's report batching.
//!
//! When a report batch flushes to the Coordinator, every queued report is judged against live
//! thread facts right then (not when it was queued):
//! - Per-thread dedup: at most one pending entry per thread (latest replaces older).
//! - Stale drop: a `Done` report for a thread now working/queued again, a `NeedsYou` report for
//!   a thread no longer waiting on you, or a `Failed` report for a thread no longer failed is
//!   dropped silently.
//! - Quiet threads: non-failure updates from threads marked `quiet` go into a quiet-notes buffer
//!   prepended to the next Coordinator event of any kind instead of waking the Coordinator.
//! - Same-failure merge + 30-minute coalescing: identical failures across several threads merge
//!   into one line (`Threads t-0001 "A" and t-0002 "B" failed: …`), and repeating the same
//!   signature within 30 minutes becomes a quiet note instead of waking the Coordinator again.

use crate::model::StateKind;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Coalescing window for repeated failures with the same signature (30 minutes).
pub const SAME_FAILURE_QUIET_SECS: i64 = 30 * 60;

/// Maximum characters of a thread summary quoted in a Coordinator report line.
pub const REPORT_SUMMARY_MAX: usize = 600;

/// What kind of thread event a pending report represents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    Done,
    NeedsYou,
    Failed,
    Stalled,
    Other,
}

/// One queued check-in item for a thread, persisted in `coordinator/pending_reports.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingReport {
    #[serde(default)]
    pub tid: String,
    #[serde(default)]
    pub title: String,
    pub kind: ReportKind,
    pub line: String,
    /// Raw error string for `Failed` reports (used to compute `failure_signature`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(default)]
    pub at: i64,
}

impl PendingReport {
    /// A line with no thread behind it.
    pub fn other(line: String) -> Self {
        Self { tid: String::new(), title: String::new(), kind: ReportKind::Other, line, error: String::new(), at: 0 }
    }
}

/// Live thread facts read at flush time to decide whether a queued report is still true.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadFacts {
    pub state: StateKind,
    pub holds_slot: bool,
    pub quiet: bool,
}

/// Outcome of judging a pending batch at flush time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settled {
    /// Lines that warrant waking the Coordinator now (empty ⇒ send no turn).
    pub lines: Vec<String>,
    /// Quiet notes `(tid, line)` to attach to the next Coordinator event instead of waking it now.
    pub notes: Vec<(String, String)>,
    /// Failure signatures that were included in `lines` (record their timestamp only if sent).
    pub told_signatures: Vec<String>,
}

/// True when `err` looks like an auth / sign-in failure (grouped under one `"sign-in"` signature).
pub fn is_sign_in_failure(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    if [
        "apikeyhelper",
        "authentication_error",
        "authentication_failed",
        "invalid x-api-key",
        "oauth token",
        "re-authenticate",
    ]
    .iter()
    .any(|k| lower.contains(k))
    {
        return true;
    }
    has_word(&lower, "401") || has_slash_cmd(&lower, "/login")
}

fn has_word(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let n = needle.len();
    let mut at = 0;
    while let Some(rel) = haystack[at..].find(needle) {
        let s = at + rel;
        let e = s + n;
        let left_ok = s == 0 || !bytes[s - 1].is_ascii_alphanumeric();
        let right_ok = e == bytes.len() || !bytes[e].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        at = s + 1;
    }
    false
}

fn has_slash_cmd(haystack: &str, cmd: &str) -> bool {
    let bytes = haystack.as_bytes();
    let n = cmd.len();
    let mut at = 0;
    while let Some(rel) = haystack[at..].find(cmd) {
        let s = at + rel;
        let e = s + n;
        let right_ok = e == bytes.len() || !bytes[e].is_ascii_alphanumeric();
        if right_ok {
            return true;
        }
        at = s + 1;
    }
    false
}

/// Canonical grouping key for a failure message: `"sign-in"` for auth errors, else the trimmed
/// lower-cased first non-empty line. `None` when empty.
pub fn failure_signature(err: &str) -> Option<String> {
    let trimmed = err.trim();
    if trimmed.is_empty() {
        return None;
    }
    if is_sign_in_failure(trimmed) {
        return Some("sign-in".into());
    }
    trimmed.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_ascii_lowercase)
}

/// Clip `s` to at most `max_chars` on a word boundary, appending `" …"` when cut.
pub fn clip_word(s: &str, max_chars: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let cut: String = s.chars().take(max_chars).collect();
    let trimmed = match cut.rfind(char::is_whitespace) {
        Some(pos) if pos > cut.len() / 2 => cut[..pos].trim_end(),
        _ => cut.trim_end(),
    };
    format!("{trimmed} …")
}

/// Insert `item` into `pending`, replacing any earlier lifecycle entry for the same non-empty
/// `tid`. `ReportKind::Other` notices (such as PR attention or merged/closed updates) never
/// overwrite a thread's pending `Done`/`NeedsYou`/`Failed`/`Stalled` report, and vice versa.
pub fn push_dedup(pending: &mut Vec<PendingReport>, item: PendingReport) {
    if !item.tid.is_empty() && item.kind != ReportKind::Other {
        pending.retain(|p| p.tid != item.tid || p.kind == ReportKind::Other);
    }
    pending.push(item);
}

fn join_thread_names(items: &[&PendingReport]) -> String {
    let names: Vec<String> = items
        .iter()
        .map(|r| if r.title.is_empty() { r.tid.clone() } else { format!("{} \"{}\"", r.tid, r.title) })
        .collect();
    match names.as_slice() {
        [] => String::new(),
        [a] => format!("Thread {a}"),
        [a, b] => format!("Threads {a} and {b}"),
        many => format!("Threads {}, and {}", many[..many.len() - 1].join(", "), many[many.len() - 1]),
    }
}

fn is_stale_report(kind: ReportKind, f: ThreadFacts) -> bool {
    match kind {
        ReportKind::Done => matches!(f.state, StateKind::Working | StateKind::Queued | StateKind::Landing) || f.holds_slot,
        ReportKind::NeedsYou => f.state != StateKind::WaitingOnYou,
        ReportKind::Failed => f.state != StateKind::Failed || f.holds_slot,
        ReportKind::Stalled => f.state != StateKind::Working && !f.holds_slot,
        ReportKind::Other => false,
    }
}

fn format_failed_group(sig: &str, group: &[PendingReport]) -> String {
    let first_err = group[0].error.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(group[0].error.trim());
    let refs: Vec<&PendingReport> = group.iter().collect();
    if sig == "sign-in" {
        format!("{} cannot sign in to the API: {first_err}", join_thread_names(&refs))
    } else if group.len() > 1 {
        format!("{} failed: {first_err}", join_thread_names(&refs))
    } else {
        group[0].line.clone()
    }
}

/// Judge every queued report against current `facts` when the batch window closes.
pub fn settle(
    pending: Vec<PendingReport>,
    facts: &HashMap<String, ThreadFacts>,
    failures_told: &HashMap<String, i64>,
    now: i64,
) -> Settled {
    let mut deduped: Vec<PendingReport> = Vec::with_capacity(pending.len());
    for item in pending {
        push_dedup(&mut deduped, item);
    }
    let mut out = Settled::default();
    let mut failed_groups: BTreeMap<String, Vec<PendingReport>> = BTreeMap::new();
    let mut ungrouped_failed: Vec<PendingReport> = Vec::new();
    let mut turn_notes: Vec<(String, String)> = Vec::new();

    for r in deduped {
        let f = (!r.tid.is_empty()).then(|| facts.get(&r.tid)).flatten().copied();
        if let Some(f) = f {
            if is_stale_report(r.kind, f) {
                continue;
            }
            if f.quiet && r.kind != ReportKind::Failed {
                turn_notes.push((r.tid, r.line));
                continue;
            }
        }
        if r.kind == ReportKind::Failed {
            match failure_signature(&r.error) {
                Some(sig) => failed_groups.entry(sig).or_default().push(r),
                None => ungrouped_failed.push(r),
            }
            continue;
        }
        out.lines.push(r.line);
    }

    for r in ungrouped_failed {
        out.lines.push(r.line);
    }
    for (sig, mut group) in failed_groups {
        group.sort_by(|a, b| a.tid.cmp(&b.tid));
        let recently_told = failures_told.get(&sig).is_some_and(|&at| now - at < SAME_FAILURE_QUIET_SECS);
        let line = format_failed_group(&sig, &group);
        if recently_told {
            let key = group.first().map(|r| r.tid.clone()).unwrap_or_default();
            turn_notes.push((key, line));
        } else {
            out.lines.push(line);
            out.told_signatures.push(sig);
        }
    }

    if out.lines.is_empty() {
        out.notes = turn_notes;
    } else {
        out.lines.extend(turn_notes.into_iter().map(|(_, note)| note));
    }
    out
}

/// Upsert one quiet note per thread (newest line per `tid`).
pub fn push_quiet_note(notes: &mut Vec<(String, String)>, tid: String, line: String) {
    if !tid.is_empty() {
        notes.retain(|(k, _)| k != &tid);
    }
    notes.push((tid, line));
}

/// Render accumulated quiet notes to prepend to the Coordinator's next prompt.
pub fn format_quiet_notes(notes: &[(String, String)]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "[Loom] Changes in your project's threads since your last turn (none needed a reply of its own):\n",
    );
    for (_, line) in notes {
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(entries: &[(&str, StateKind, bool, bool)]) -> HashMap<String, ThreadFacts> {
        entries.iter().map(|&(id, state, holds_slot, quiet)| (id.to_owned(), ThreadFacts { state, holds_slot, quiet })).collect()
    }

    fn rep(tid: &str, title: &str, kind: ReportKind, line: &str, error: &str) -> PendingReport {
        PendingReport { tid: tid.into(), title: title.into(), kind, line: line.into(), error: error.into(), at: 100 }
    }

    #[test]
    fn stale_events_are_dropped_at_flush_time() {
        let pending = vec![
            rep("t-0001", "A", ReportKind::Done, "Thread t-0001 ended its turn", ""),
            rep("t-0002", "B", ReportKind::NeedsYou, "Thread t-0002 asks", ""),
            rep("t-0003", "C", ReportKind::Failed, "Thread t-0003 failed: boom", "boom"),
            rep("t-0004", "D", ReportKind::Done, "Thread t-0004 ended its turn", ""),
        ];
        // t-0001 is Working again, t-0002 is no longer WaitingOnYou, t-0003 was retried (Working), only t-0004 is still Idle.
        let f = facts(&[
            ("t-0001", StateKind::Working, true, false),
            ("t-0002", StateKind::Working, true, false),
            ("t-0003", StateKind::Working, true, false),
            ("t-0004", StateKind::Idle, false, false),
        ]);
        let s = settle(pending, &f, &HashMap::new(), 200);
        assert_eq!(s.lines, ["Thread t-0004 ended its turn"]);
        assert!(s.notes.is_empty());
    }

    #[test]
    fn identical_failures_merge_into_one_line_and_coalesce_within_thirty_minutes() {
        let pending = vec![
            rep("t-0001", "Alpha", ReportKind::Failed, "Thread t-0001 failed", "API Error: 502 Bad Gateway\nstack..."),
            rep("t-0002", "Beta", ReportKind::Failed, "Thread t-0002 failed", "API Error: 502 Bad Gateway\nother"),
            rep("t-0003", "Gamma", ReportKind::Failed, "Thread t-0003 failed", "401 invalid x-api-key"),
            rep("t-0004", "Delta", ReportKind::Failed, "Thread t-0004 failed", "authentication_failed: run /login"),
        ];
        let f = facts(&[
            ("t-0001", StateKind::Failed, false, false),
            ("t-0002", StateKind::Failed, false, false),
            ("t-0003", StateKind::Failed, false, false),
            ("t-0004", StateKind::Failed, false, false),
        ]);
        let s = settle(pending, &f, &HashMap::new(), 1_000);
        assert_eq!(s.lines.len(), 2, "{:?}", s.lines);
        assert!(s.lines.iter().any(|l| l == "Threads t-0001 \"Alpha\" and t-0002 \"Beta\" failed: API Error: 502 Bad Gateway"), "{:?}", s.lines);
        assert!(s.lines.iter().any(|l| l.starts_with("Threads t-0003 \"Gamma\" and t-0004 \"Delta\" cannot sign in to the API:")), "{:?}", s.lines);

        // Same signature within 30 minutes becomes a quiet note instead of waking the Coordinator.
        let mut told = HashMap::new();
        for sig in s.told_signatures {
            told.insert(sig, 1_000);
        }
        let later = vec![rep("t-0005", "Eps", ReportKind::Failed, "Thread t-0005 failed", "API Error: 502 Bad Gateway")];
        let f2 = facts(&[("t-0005", StateKind::Failed, false, false)]);
        let s2 = settle(later, &f2, &told, 1_000 + 600);
        assert!(s2.lines.is_empty(), "coalesced within 30m: {:?}", s2.lines);
        assert_eq!(s2.notes.len(), 1);
    }

    #[test]
    fn quiet_threads_defer_non_failure_reports_to_notes_but_still_wake_on_failure() {
        let f = facts(&[("t-0001", StateKind::Idle, false, true)]);
        let s = settle(vec![rep("t-0001", "Poller", ReportKind::Done, "Thread t-0001 ended its turn", "")], &f, &HashMap::new(), 500);
        assert!(s.lines.is_empty(), "quiet done does not wake coordinator");
        assert_eq!(s.notes.len(), 1);

        let f_fail = facts(&[("t-0001", StateKind::Failed, false, true)]);
        let s2 = settle(vec![rep("t-0001", "Poller", ReportKind::Failed, "Thread t-0001 failed: disk full", "disk full")], &f_fail, &HashMap::new(), 500);
        assert_eq!(s2.lines, ["Thread t-0001 failed: disk full"]);
    }

    #[test]
    fn word_clip_keeps_whole_words() {
        let clipped = clip_word("one two three four five", 12);
        assert_eq!(clipped, "one two …");
    }

    #[test]
    fn other_notice_does_not_overwrite_pending_lifecycle_report_for_same_thread() {
        let mut pending = Vec::new();
        push_dedup(&mut pending, rep("t-0001", "Auth", ReportKind::Done, "Thread t-0001 finished work", ""));
        push_dedup(&mut pending, rep("t-0001", "Auth", ReportKind::Other, "Thread t-0001 \"Auth\": PR #42 was merged on GitHub.", ""));
        assert_eq!(pending.len(), 2, "ReportKind::Other must not clobber a pending Done report");

        let f = facts(&[("t-0001", StateKind::ReadyForReview, false, false)]);
        let s = settle(pending, &f, &HashMap::new(), 500);
        assert_eq!(s.lines.len(), 2, "{:?}", s.lines);
        assert!(s.lines.iter().any(|l| l.contains("finished work")));
        assert!(s.lines.iter().any(|l| l.contains("PR #42 was merged")));
    }
}
