//! What the coordinator reads when it asks to read a thread (`read_thread`): header first, so the
//! state, what the thread waits on and where its work is never fall off the end, then its reports
//! and its recent activity. Pure: the hub gathers the inputs.

use crate::checks::{self, Check, Seen};
use crate::model::{Item, PermissionAsk, ReqStatus, ThreadMeta, ToolCall, TranscriptItem, clip, word};

/// Everything the digest is made from.
pub struct Inputs<'a> {
    pub thread: &'a ThreadMeta,
    pub transcript: &'a [TranscriptItem],
    /// Report texts, oldest first.
    pub reports: &'a [String],
    /// A code thread's changed files against its base, or a research thread's newest files.
    pub files: &'a [String],
    /// The thread's safeguards.
    pub safeguards: &'a [Check],
    /// The thread's branch head now, for safeguard staleness (`None` when it has no branch).
    pub head: Option<&'a str>,
    /// Latest Advisor review record for this thread, when present.
    pub advisor: Option<&'a crate::advisor::AdvisorRecord>,
}

/// The most the digest is (the header and lists are kept; the activity gives way first).
pub const DIGEST_CHARS: usize = 8_000;
const REPORT_CHARS: usize = 1_500;
const FILES_SHOWN: usize = 30;
const ACTIVITY_ITEMS: usize = 30;

/// What a thread waits on the user for, in a few words: "allow Bash to run `cargo test`",
/// "answer “Which locales?”", "pick an answer to “Merge now?”". None when it waits on nothing.
pub fn need(items: &[TranscriptItem]) -> Option<String> {
    let open = items.iter().rev().find_map(|i| {
        if let Item::Permission(PermissionAsk { tool, detail, status: ReqStatus::Open, .. }) = &i.body {
            Some((tool, detail))
        } else {
            None
        }
    });
    if let Some((tool, detail)) = open {
        if tool == "AskUserQuestion" {
            let q = serde_json::from_str(detail).ok().map(|v| crate::questions::parse(&v)).and_then(|qs| qs.into_iter().next()).map(|q| q.question).unwrap_or_default();
            return Some(if q.is_empty() { "answer its question".to_owned() } else { format!("answer “{}”", clip(&q, 120)) });
        }
        let detail = detail.lines().next().unwrap_or("").trim();
        return Some(match (tool.as_str(), detail.is_empty()) {
            (_, true) => format!("allow {tool}"),
            ("Bash", false) => format!("allow Bash to run `{}`", clip(detail, 100)),
            (tool, false) => format!("allow {tool} on `{}`", clip(detail, 100)),
        });
    }
    crate::model::open_decision(items).map(|d| {
        // The card's question, set apart from the report's words; older cards carry it in the text.
        let ask = if d.question.trim().is_empty() { d.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("its question").trim() } else { d.question.trim() };
        format!("pick an answer to “{}”", clip(ask, 120))
    })
}

fn format_digest_head(i: &Inputs) -> String {
    let t = i.thread;
    let mut head = format!("# {}\n{} · {}", t.title, t.id, t.display_state().label());
    if !t.reason().is_empty() {
        head.push_str(&format!(" ({})", clip(&t.reason(), 160)));
    }
    head.push('\n');
    if let Some(n) = need(i.transcript) {
        head.push_str(&format!("Waiting on the user: {n}. Only the user can give this, on its card in the Needs you queue or in the thread. Do not relay or paraphrase consent; tell the user once: \"Needs you: {n} in {}\".\n", t.title));
    }
    match (&t.repo(), &t.branch()) {
        (Some(repo), Some(branch)) => {
            let commits = match t.git.ahead {
                0 => "no commits yet".to_owned(),
                1 => "1 commit ahead of its base".to_owned(),
                n => format!("{n} commits ahead of its base"),
            };
            head.push_str(&format!("Branch: {branch} in {repo} · {commits}{}\n", if t.git.dirty { " · uncommitted changes" } else { "" }));
        }
        (Some(repo), None) => head.push_str(&format!("Works directly in the {repo} repository (no worktree).\n")),
        _ => head.push_str("A research thread with a private work folder.\n"),
    }
    head.push_str(&format!("Folder: {}\n", t.cwd));
    if !t.model.is_empty() || !t.effort.is_empty() {
        head.push_str(&format!("Model: {}/{} ({})\n", t.provider, t.model, t.effort));
    }
    if t.autopilot_state.stage != crate::autopilot::AutopilotStage::Idle || t.autopilot_state.paused_by_user {
        let ap = &t.autopilot_state;
        let mut ap_line = format!("Auto-pilot: {}", ap.stage.label());
        if ap.loops > 0 { ap_line.push_str(&format!(" · loop {}", ap.loops)); }
        if ap.paused_by_user { ap_line.push_str(" · paused by user"); }
        if let Some(why) = ap.reason.as_deref().filter(|w| !w.is_empty()) { ap_line.push_str(&format!(" · {}", clip(why, 120))); }
        head.push_str(&format!("{ap_line}\n"));
    }
    if let Some(pr) = &t.pr {
        let mergeable = match pr.mergeable {
            Some(crate::pr::Mergeable::Mergeable) => " · mergeable",
            Some(crate::pr::Mergeable::Conflicting) => " · conflicting",
            Some(crate::pr::Mergeable::Unknown) => " · mergeability unknown",
            None => "",
        };
        let url = if pr.url.is_empty() { String::new() } else { format!(" ({})", pr.url) };
        head.push_str(&format!("PR: {}{mergeable}{url}\n", pr.summary()));
    }
    head
}

fn append_digest_safeguards(lists: &mut String, safeguards: &[checks::Check], head: Option<&str>) {
    if safeguards.is_empty() {
        return;
    }
    let unsettled = checks::unsettled(safeguards, head).len();
    let settled = safeguards.len() - unsettled;
    if unsettled == 0 {
        lists.push_str(&format!("\n## Safeguards ({settled} of {} settled)\n", safeguards.len()));
    } else {
        lists.push_str(&format!("\n## Safeguards ({settled} of {} settled; {unsettled} unsettled — Land blocked)\n", safeguards.len()));
    }
    for c in safeguards {
        let state = match c.state(head) {
            "Verified" => match c.evidence.as_ref().and_then(|e| e.head.as_deref()) {
                Some(h) => format!("Verified at {}", h.chars().take(7).collect::<String>()),
                None => "Verified".to_owned(),
            },
            "Stale" => "Stale (branch moved)".to_owned(),
            other => other.to_owned(),
        };
        let mut line = format!("- [{}] {state} · {}", c.id, clip(&c.text, 160));
        if let Some(ev) = &c.evidence {
            let ev_text = clip(&ev.text, 120);
            if !ev_text.is_empty() {
                line.push_str(&format!(" — {ev_text}"));
                if ev.seen == Seen::NotSeen {
                    line.push_str(" (not seen in turn)");
                }
            }
        }
        lists.push_str(&line);
        lists.push('\n');
    }
}

fn append_digest_advisor(lists: &mut String, advisor: Option<&crate::advisor::AdvisorRecord>) {
    let Some(rec) = advisor else { return };
    let status = match rec.status {
        crate::advisor::ReviewStatus::Running => "running",
        crate::advisor::ReviewStatus::Failed => "failed",
        crate::advisor::ReviewStatus::Done => match rec.verdict {
            crate::advisor::Verdict::Clean => "clean",
            crate::advisor::Verdict::Findings => "findings",
        },
    };
    lists.push_str(&format!("\n## Advisor review ({status})\n"));
    if let Some(err) = rec.error.as_deref().filter(|e| !e.is_empty()) { lists.push_str(&format!("Error: {}\n", clip(err, 160))); }
    for f in &rec.findings { lists.push_str(&format!("- [{}] {} · {}\n", f.severity.label(), clip(&f.location, 80), clip(&f.title, 120))); }
}

fn format_digest_lists(i: &Inputs) -> String {
    let mut lists = String::new();
    append_digest_safeguards(&mut lists, i.safeguards, i.head);
    append_digest_advisor(&mut lists, i.advisor);
    if !i.files.is_empty() {
        let title = if i.thread.branch().is_some() { "Files it changed" } else { "Files in its work folder, newest first" };
        lists.push_str(&format!("\n## {title} ({})\n", i.files.len()));
        for f in i.files.iter().take(FILES_SHOWN) {
            lists.push_str(&format!("- {f}\n"));
        }
        if i.files.len() > FILES_SHOWN {
            lists.push_str(&format!("(+{} more)\n", i.files.len() - FILES_SHOWN));
        }
    }
    if i.reports.is_empty() {
        lists.push_str("\n## Its reports\nIt has not reported yet.\n");
    } else {
        let shown = &i.reports[i.reports.len().saturating_sub(3)..];
        lists.push_str(&format!("\n## Its last {}, oldest first\n", if shown.len() == 1 { "report".to_owned() } else { format!("{} reports", shown.len()) }));
        for r in shown {
            let n = r.chars().count();
            if n > REPORT_CHARS {
                lists.push_str(&format!("{}\n[… cut at {REPORT_CHARS} characters of {n}]\n\n", r.chars().take(REPORT_CHARS).collect::<String>()));
            } else {
                lists.push_str(&format!("{}\n\n", r.trim_end()));
            }
        }
    }
    lists
}

fn collect_recent_activity(transcript: &[TranscriptItem], room: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut used = 0;
    for it in transcript.iter().rev().take(ACTIVITY_ITEMS) {
        let line = match &it.body {
            Item::Tool(ToolCall { tool, status, detail, .. }) => format!("[tool {tool} {}] {}", word(status), clip(detail, 160)),
            Item::Permission(PermissionAsk { tool, status, .. }) => format!("[permission {tool} {}]", word(status)),
            Item::User { text, .. } => format!("user: {}", clip(text, 600)),
            Item::Assistant { text } => format!("thread: {}", clip(text, 600)),
            Item::System { text, .. } => format!("system: {}", clip(text, 300)),
            Item::Handoff { text, .. } => format!("handoff: {}", clip(text, 300)),
            Item::Report(_) | Item::Local { .. } | Item::Unknown(_) => continue,
        };
        let n = line.chars().count() + 1;
        if used + n > room {
            break;
        }
        used += n;
        lines.push(line);
    }
    lines.reverse();
    lines
}

pub fn digest(i: &Inputs) -> String {
    let head = format_digest_head(i);
    let lists = format_digest_lists(i);
    let room = DIGEST_CHARS.saturating_sub(head.chars().count() + lists.chars().count() + 40);
    let lines = collect_recent_activity(i.transcript, room);
    let mut out = head + &lists;
    if !lines.is_empty() {
        out.push_str("\n## Recent activity, oldest first\n");
        out.push_str(&lines.join("\n"));
        out.push('\n');
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{StateKind, ThreadState};

    fn thread(state: ThreadState) -> ThreadMeta {
        serde_json::from_value(serde_json::json!({
            "id":"t-0003","title":"Fix the parser","state":state,"provider":"claude","native_session_id":"s","model":"opus","effort":"medium",
            "kind":"code","repo":"api","branch":"loom/demo/t-0003-fix-the-parser","cwd":"/w/t-0003","origin":"coordinator","created":0,"updated":0,
            "git":{"ahead":2,"dirty":true}
        }))
        .unwrap()
    }

    fn item(body: crate::model::Item) -> TranscriptItem {
        TranscriptItem { n: 0, ts: 0, body }
    }

    fn ask(tool: &str, status: crate::model::ReqStatus, detail: &str) -> TranscriptItem {
        item(crate::model::Item::Permission(crate::model::PermissionAsk { text: String::new(), tool: tool.into(), id: String::new(), status, detail: detail.into(), scope: None, review: None }))
    }

    fn report(text: &str, question: &str) -> TranscriptItem {
        let options = vec![Default::default(), Default::default()];
        item(crate::model::Item::Report(crate::model::TurnReport { text: text.into(), status: crate::report::ReportStatus::Done, question: question.into(), options, multi_select: false, recommended: None, picked: None, decision: None, safeguards: vec![], detail: String::new(), ui: vec![] }))
    }

    #[test]
    fn the_header_says_state_need_branch_and_folder_first() {
        let t = thread(ThreadState::from(StateKind::WaitingOnYou));
        let items = vec![item(crate::model::Item::User { text: "Fix the parser".into(), status: crate::model::Delivery::Sent, steer: None }), ask("Bash", crate::model::ReqStatus::Open, "make test\necho done")];
        let reports = vec!["It drops a trailing comma. Fixed in src/parse.rs.".to_owned()];
        let files = vec!["src/parse.rs".to_owned(), "tests/parse.rs".to_owned()];
        let checks = vec![Check::new(1, "Add a regression test", checks::Origin::Coordinator, 0)];
        let d = digest(&Inputs { thread: &t, transcript: &items, reports: &reports, files: &files, safeguards: &checks, head: Some("abc1234"), advisor: None });
        let lines: Vec<&str> = d.lines().collect();
        assert_eq!(lines[0], "# Fix the parser");
        assert_eq!(lines[1], "t-0003 · Waiting on you");
        assert!(lines[2].starts_with("Waiting on the user: allow Bash to run `make test`. Only the user can give this"), "{}", lines[2]);
        assert!(lines[2].contains("\"Needs you: allow Bash to run `make test` in Fix the parser\""));
        assert_eq!(lines[3], "Branch: loom/demo/t-0003-fix-the-parser in api · 2 commits ahead of its base · uncommitted changes");
        assert_eq!(lines[4], "Folder: /w/t-0003");
        for want in ["## Safeguards (0 of 1 settled; 1 unsettled — Land blocked)\n- [1] Open · Add a regression test", "## Files it changed (2)\n- src/parse.rs", "## Its last report, oldest first\nIt drops a trailing comma.", "## Recent activity, oldest first\nuser: Fix the parser\n[permission Bash open]"] {
            assert!(d.contains(want), "missing {want:?} in\n{d}");
        }
    }

    #[test]
    fn safeguards_in_digest_show_states_evidence_and_land_block() {
        use crate::checks::{Evidence, Origin, Status};
        let t = thread(ThreadState::from(StateKind::ReadyForReview));
        let mut verified = Check::new(1, "Unit tests pass", Origin::Coordinator, 0);
        verified.status = Status::Verified;
        verified.evidence = Some(Evidence { text: "cargo test: ok. 9 passed".into(), turn: 1, head: Some("abc123456789".into()), seen: Seen::Ran, ..Evidence::default() });
        let mut stale = Check::new(2, "Migration rollback", Origin::Agent, 0);
        stale.status = Status::Verified;
        stale.evidence = Some(Evidence { text: "rollback script ran".into(), turn: 1, head: Some("old0000".into()), seen: Seen::NotSeen, ..Evidence::default() });
        let mut failed = Check::new(3, "Empty state", Origin::Agent, 0);
        failed.status = Status::Failed;
        failed.evidence = Some(Evidence { text: "panic at empty.rs:12".into(), turn: 2, head: Some("abc123456789".into()), seen: Seen::NotACommand, ..Evidence::default() });
        let mut needs = Check::new(4, "Works on device", Origin::Agent, 0);
        needs.status = Status::NeedsYou;
        needs.evidence = Some(Evidence { text: "no device here".into(), turn: 2, head: Some("abc123456789".into()), seen: Seen::NotACommand, ..Evidence::default() });
        let mut confirmed = Check::new(5, "Ask legal", Origin::User, 0);
        confirmed.status = Status::Confirmed;

        let mixed = vec![verified.clone(), stale, failed, needs, confirmed.clone()];
        let d = digest(&Inputs { thread: &t, transcript: &[], reports: &[], files: &[], safeguards: &mixed, head: Some("abc123456789"), advisor: None });
        for want in [
            "## Safeguards (2 of 5 settled; 3 unsettled — Land blocked)",
            "- [1] Verified at abc1234 · Unit tests pass — cargo test: ok. 9 passed",
            "- [2] Stale (branch moved) · Migration rollback — rollback script ran (not seen in turn)",
            "- [3] Failed · Empty state — panic at empty.rs:12",
            "- [4] Needs you · Works on device — no device here",
            "- [5] Confirmed · Ask legal",
        ] {
            assert!(d.contains(want), "missing {want:?} in\n{d}");
        }

        let settled = vec![verified, confirmed];
        let d_ok = digest(&Inputs { thread: &t, transcript: &[], reports: &[], files: &[], safeguards: &settled, head: Some("abc123456789"), advisor: None });
        assert!(d_ok.contains("## Safeguards (2 of 2 settled)\n"), "{d_ok}");
        assert!(!d_ok.contains("Land blocked"), "{d_ok}");
    }

    #[test]
    fn needs_read_as_plain_actions() {
        let q = r#"[{"question":"Which locales?","header":"Locales","options":[{"label":"12"},{"label":"31"}]}]"#;
        assert_eq!(need(&[ask("AskUserQuestion", crate::model::ReqStatus::Open, q)]).as_deref(), Some("answer “Which locales?”"));
        assert_eq!(need(&[ask("Edit", crate::model::ReqStatus::Open, "/a/b.rs")]).as_deref(), Some("allow Edit on `/a/b.rs`"));
        assert_eq!(need(&[ask("Bash", crate::model::ReqStatus::Allowed, "ls")]), None, "an answered request waits on nothing");
        let card = report("Merge now or wait for the review?\nmore", "");
        assert_eq!(need(std::slice::from_ref(&card)).as_deref(), Some("pick an answer to “Merge now or wait for the review?”"));
        // A card with its own question: that, not the report's summary.
        let card = report("Checked both branches; the review has one comment.", "Merge now, or wait for the review?");
        assert_eq!(need(std::slice::from_ref(&card)).as_deref(), Some("pick an answer to “Merge now, or wait for the review?”"));
    }

    #[test]
    fn a_long_history_gives_way_before_the_header_and_reports() {
        let t = thread(ThreadState::Working);
        let items: Vec<TranscriptItem> = (0..200).map(|n| item(crate::model::Item::Assistant { text: format!("step {n} {}", "x".repeat(500)) })).collect();
        let reports = vec!["r".repeat(4_000)];
        let d = digest(&Inputs { thread: &t, transcript: &items, reports: &reports, files: &[], safeguards: &[], head: None, advisor: None });
        assert!(d.chars().count() <= DIGEST_CHARS, "{}", d.chars().count());
        assert!(d.starts_with("# Fix the parser\nt-0003 · Working"));
        assert!(d.contains("[… cut at 1500 characters of 4000]"));
        assert!(d.contains("step 199"), "the newest activity is kept");
        assert!(!d.contains("step 100 "), "the oldest gives way");
        let none = digest(&Inputs { thread: &t, transcript: &[], reports: &[], files: &[], safeguards: &[], head: None, advisor: None });
        assert!(none.contains("It has not reported yet."));
    }

    #[test]
    fn digest_includes_model_autopilot_and_advisor_findings() {
        let mut t = thread(ThreadState::from(StateKind::ReadyForReview));
        t.autopilot_state.stage = crate::autopilot::AutopilotStage::ReadyToSign;
        t.autopilot_state.loops = 2;
        let rec = crate::advisor::AdvisorRecord {
            rules: Vec::new(),
            status: crate::advisor::ReviewStatus::Done,
            verdict: crate::advisor::Verdict::Findings,
            findings: vec![crate::advisor::Finding {
                severity: crate::advisor::Severity::Blocker,
                category: crate::advisor::Category::Defect,
                location: "src/parse.rs:42".into(),
                title: "Panic on empty input".into(),
                detail: String::new(),
                escalate: true,
                safeguard: None,
                check_id: None,
            }],
            ..Default::default()
        };
        let d = digest(&Inputs { thread: &t, transcript: &[], reports: &[], files: &[], safeguards: &[], head: None, advisor: Some(&rec) });
        assert!(d.contains("Model: claude/opus (medium)"), "{d}");
        assert!(d.contains("Auto-pilot: Ready to sign · loop 2"), "{d}");
        assert!(d.contains("## Advisor review (findings)\n- [Blocker] src/parse.rs:42 · Panic on empty input"), "{d}");
    }
}
