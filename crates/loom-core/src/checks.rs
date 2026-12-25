//! A thread's safeguards: risks the agent must prove it handled before it calls the work done.
//! Each one has a status (`Status`), who added it (`Origin`) and, once the agent checked it, the
//! evidence it gave (`Evidence`), pinned to the branch head it was checked at. A verified safeguard
//! goes stale when the branch moves: that is derived from the head, never stored. Each thread
//! keeps its list in `threads/<tid>/checks.json` (the module and file keep their old names).
//!
//! A safeguard can be made from a diff comment. The comment stays on its thread; the safeguard
//! keeps a link to it (`source`).

use crate::comments::{CommentState, DiffComment, Side};
use serde::{Deserialize, Serialize};

/// Where a safeguard stands. Stale is not here: it is a Verified one whose head is not the
/// branch's head now (`state`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Not yet looked at.
    #[default]
    Open,
    /// The agent proved it, with evidence, at `Evidence::head`.
    Verified,
    /// The agent checked it and it is not true; the evidence says why.
    Failed,
    /// The agent cannot check it (a device, staging, a person); the evidence says what to check.
    NeedsYou,
    /// The user says it holds. Only the user sets this.
    Confirmed,
}

/// Who added a safeguard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    #[default]
    User,
    Coordinator,
    Agent,
    /// Made from a diff comment (`Check::source`).
    Comment,
    /// Escalated by the pre-land Advisor.
    Advisor,
    /// Inherited automatically from a project-level required `HostCheck` profile.
    Project,
}

/// Whether the command an evidence line names was among the turn's own tool runs. It only flags;
/// it never refuses (the agent may quote a command a sub-shell ran).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Seen {
    /// The turn ran that command.
    Ran,
    /// The evidence names a command the turn did not run.
    NotSeen,
    /// The evidence is a `file:line`, a snapshot or prose, not a command.
    #[default]
    NotACommand,
}

/// What the agent gave as proof, and where.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub text: String,
    /// The thread turn that reported it.
    #[serde(default)]
    pub turn: u32,
    /// The branch head at the end of that turn; `None` for a thread without a branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// The effective base OID when verified, for patch-id carry-forward across clean rebases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_oid: Option<String>,
    /// Stable git patch-id of `base_oid..head` when verified, for carry-forward across clean rebases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_id: Option<String>,
    /// Exact invalidation reason recorded when a `Verified` safeguard went `Stale` (first changed
    /// file). Cleared on carry-forward or re-run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_why: Option<String>,
    #[serde(default)]
    pub seen: Seen,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Stored")]
pub struct Check {
    pub id: u64,
    pub text: String,
    pub created: i64,
    pub origin: Origin,
    /// Why the agent added it (one line).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
    /// The diff comment it was made from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<CheckSource>,
    /// When the status last changed (0 when never).
    #[serde(skip_serializing_if = "is_zero")]
    pub updated: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// `checks.json` as written by any version: lists from before safeguards have `done` and no
/// `status`, and load as Confirmed (a tick) or Open. The file is rewritten at the next save.
#[derive(Deserialize)]
struct Stored {
    id: u64,
    text: String,
    #[serde(default)]
    created: i64,
    #[serde(default)]
    origin: Option<Origin>,
    #[serde(default)]
    why: Option<String>,
    #[serde(default)]
    status: Option<Status>,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    evidence: Option<Evidence>,
    #[serde(default)]
    source: Option<CheckSource>,
    #[serde(default)]
    updated: i64,
}

impl From<Stored> for Check {
    fn from(s: Stored) -> Self {
        let origin = s.origin.unwrap_or(if s.source.is_some() { Origin::Comment } else { Origin::User });
        let status = s.status.unwrap_or(if s.done { Status::Confirmed } else { Status::Open });
        Check {
            id: s.id,
            text: s.text,
            created: s.created,
            origin,
            why: s.why,
            status,
            evidence: s.evidence,
            source: s.source,
            updated: s.updated,
        }
    }
}

/// The stand-in for a `checks.json` that cannot be read (`Store::checks_for_gate`). Needs you, so
/// the merge guard and Auto-pilot both stop on it. Never saved.
pub fn unreadable() -> Check {
    Check {
        text: "This thread's safeguards file could not be read".into(),
        why: Some("threads/<id>/checks.json is damaged. Repair or remove it; Loom will not treat it as no safeguards.".into()),
        status: Status::NeedsYou,
        ..Check::default()
    }
}

impl Check {
    /// A new Open safeguard.
    pub fn new(id: u64, text: impl Into<String>, origin: Origin, created: i64) -> Self {
        Check { id, text: text.into(), created, origin, ..Check::default() }
    }

    /// Verified or Confirmed, whatever the head: the tick the UI shows until it draws states.
    pub fn done(&self) -> bool {
        matches!(self.status, Status::Verified | Status::Confirmed)
    }

    /// The UI's tick: on is Confirmed (the user vouches for it), off is Open.
    pub fn set_done(&mut self, done: bool) {
        self.status = if done { Status::Confirmed } else { Status::Open };
    }

    /// Settled at branch head `head`: Confirmed, or Verified at that same head.
    pub fn settled(&self, head: Option<&str>) -> bool {
        match self.status {
            Status::Confirmed => true,
            Status::Verified => self.evidence.as_ref().is_some_and(|e| e.head.as_deref() == head),
            Status::Open | Status::Failed | Status::NeedsYou => false,
        }
    }

    /// Verified at a head that is not `head` any more.
    pub fn stale(&self, head: Option<&str>) -> bool {
        self.status == Status::Verified && !self.settled(head)
    }

    /// The one word for where it stands at `head`.
    pub fn state(&self, head: Option<&str>) -> &'static str {
        match self.status {
            Status::Verified if self.stale(head) => "Stale",
            Status::Open => "Open",
            Status::Verified => "Verified",
            Status::Failed => "Failed",
            Status::NeedsYou => "Needs you",
            Status::Confirmed => "Confirmed",
        }
    }
}

/// Settled at `head` (see `Check::settled`).
pub fn settled(c: &Check, head: Option<&str>) -> bool {
    c.settled(head)
}

/// The safeguards not settled at `head`, in list order: Open, Stale, Failed and Needs you.
pub fn unsettled<'a>(list: &'a [Check], head: Option<&str>) -> Vec<&'a Check> {
    list.iter().filter(|c| !c.settled(head)).collect()
}

/// Carry forward already-`Verified` safeguards across a clean rebase whose diff `new_patch_id`
/// matches each safeguard's recorded `patch_id` and whose base move passes `base_safe(old_base)`.
/// Never carries forward `Failed`, `NeedsYou`, `Open`, or `Confirmed` safeguards, and never carries
/// forward records that lack a recorded `patch_id` or `base_oid`. Returns how many safeguards moved.
pub fn carry_forward(
    list: &mut [Check],
    new_head: &str,
    new_base: &str,
    new_patch_id: &str,
    mut base_safe: impl FnMut(&str) -> bool,
) -> usize {
    if new_head.is_empty() || new_base.is_empty() || new_patch_id.is_empty() {
        return 0;
    }
    let mut carried = 0usize;
    for c in list.iter_mut() {
        if c.status != Status::Verified {
            continue;
        }
        let Some(ev) = c.evidence.as_mut() else { continue };
        if ev.head.as_deref() == Some(new_head) {
            continue;
        }
        if ev.patch_id.as_deref() != Some(new_patch_id) {
            continue;
        }
        let Some(old_base) = ev.base_oid.as_deref() else { continue };
        if !base_safe(old_base) {
            continue;
        }
        ev.head = Some(new_head.to_owned());
        ev.base_oid = Some(new_base.to_owned());
        ev.stale_why = None;
        carried += 1;
    }
    carried
}

/// Record exact invalidation reasons (`Evidence::stale_why`) on every `Verified` safeguard that is
/// `Stale` at `new_head`. Returns how many safeguards had their `stale_why` updated.
pub fn record_stale_reasons(
    list: &mut [Check],
    new_head: &str,
    mut explain: impl FnMut(&Check, &Evidence) -> Option<String>,
) -> usize {
    if new_head.is_empty() {
        return 0;
    }
    let mut updated = 0usize;
    for c in list.iter_mut() {
        if !c.stale(Some(new_head)) {
            continue;
        }
        let Some(why) = c.evidence.as_ref().and_then(|ev| explain(c, ev)) else {
            continue;
        };
        let why = crate::model::clip(why.trim(), 200);
        if why.is_empty() {
            continue;
        }
        if let Some(ev) = c.evidence.as_mut()
            && ev.stale_why.as_deref() != Some(why.as_str())
        {
            ev.stale_why = Some(why);
            updated += 1;
        }
    }
    updated
}

/// The diff comment a check was made from: its thread, file, side and lines, and its id there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckSource {
    pub thread: String,
    pub path: String,
    pub side: Side,
    pub line: u32,
    pub end_line: u32,
    /// The commented line's text when the comment was made.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub line_text: String,
    /// The comment's id in that thread's `comments.json` (the comment stays there).
    pub comment: u64,
}

impl CheckSource {
    /// The same `file:line` reference the comment has (`src/a.rs:12-15 (removed lines)`).
    pub fn reference(&self) -> String {
        DiffComment { id: self.comment, path: self.path.clone(), side: self.side, line: self.line, end_line: self.end_line, line_text: self.line_text.clone(), text: String::new(), state: CommentState::Open, created: 0, sent: None }.reference()
    }
}

/// A change to one check; `None` leaves a field as it is. `done` is the UI's tick: on is
/// Confirmed, off is Open.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct CheckPatch {
    pub text: Option<String>,
    pub done: Option<bool>,
}

/// Bound on a check's text.
pub const TEXT_LIMIT: usize = 400;

/// The Review page's words when a thread has no checks.
pub const EMPTY_HINT: &str = "Add a check that must be done before this branch merges, for example 'Run the migration on staging'.";

/// One line of text, trimmed and bounded; `None` when empty.
pub fn clean_text(text: &str) -> Option<String> {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let t: String = t.chars().take(TEXT_LIMIT).collect();
    (!t.is_empty()).then_some(t)
}

pub fn next_id(checks: &[Check]) -> u64 {
    checks.iter().map(|t| t.id).max().unwrap_or(0) + 1
}

/// The check a diff comment becomes: the comment's text, with a link back to the comment.
pub fn from_comment(c: &DiffComment, thread: &str, id: u64, now: i64) -> Check {
    let text = clean_text(&c.text).unwrap_or_else(|| c.reference());
    Check {
        source: Some(CheckSource { thread: thread.to_owned(), path: c.path.clone(), side: c.side, line: c.line, end_line: c.end_line.max(c.line), line_text: c.line_text.clone(), comment: c.id }),
        ..Check::new(id, text, Origin::Comment, now)
    }
}

/// `"Run the migration", "Ask legal"`: the unsettled safeguards by name, for refusals.
fn names(unsettled: &[&Check]) -> String {
    unsettled.iter().map(|t| format!("\"{}\"", crate::model::clip(&t.text, 80))).collect::<Vec<_>>().join(", ")
}

/// "Merge waits for 2 safeguards: \"a\", \"b\"." `None` when every safeguard is settled at
/// `head`. The hub's refusal and the disabled Merge button's help both use it.
pub fn refusal(checks: &[Check], head: Option<&str>) -> Option<String> {
    let u = unsettled(checks, head);
    (!u.is_empty()).then(|| format!("Merge waits for {}: {}.", crate::words::plural(u.len(), "safeguard"), names(&u)))
}

/// The follow-up message sent when a turn reports `done` while Open or Stale safeguards remain.
/// Failed and Needs you do not nudge (the agent already spoke). `None` when nothing needs a nudge.
pub fn nudge_message(checks: &[Check], head: Option<&str>) -> Option<String> {
    let pending: Vec<&Check> = checks.iter().filter(|c| c.status == Status::Open || c.stale(head)).collect();
    if pending.is_empty() {
        return None;
    }
    let items: Vec<String> = pending
        .iter()
        .map(|c| format!("[{}] {}", c.id, crate::model::clip(&c.text, 80)))
        .collect();
    let (subject, verb, pronoun) = if pending.len() == 1 {
        ("1 safeguard".to_owned(), "is", "it")
    } else {
        (crate::words::plural(pending.len(), "safeguard"), "are", "them")
    };
    Some(format!("You reported done, but {subject} {verb} not verified: {}. Verify {pronoun} or mark {pronoun} needs_you.", items.join(", ")))
}

/// The `## Safeguards` section for a pull request description, with each safeguard's state at
/// `head` and its evidence line. `None` when the thread has no safeguards.
pub fn pr_section(checks: &[Check], head: Option<&str>) -> Option<String> {
    if checks.is_empty() {
        return None;
    }
    let mut out = String::from("## Safeguards\n\n");
    for c in checks {
        let mark = if c.settled(head) { "x" } else { " " };
        let state = c.state(head);
        let head_tag = match (state, c.evidence.as_ref().and_then(|e| e.head.as_deref())) {
            ("Verified", Some(h)) => {
                let short: String = h.chars().take(7).collect();
                format!(" (`{short}`)")
            }
            _ => String::new(),
        };
        out.push_str(&format!("- [{mark}] **{state}**{head_tag} — {}\n", c.text));
        if let Some(ev) = &c.evidence {
            let text = crate::model::clip(&ev.text, 200);
            let seen_tag = match ev.seen {
                Seen::Ran => " *(ran this turn)*",
                Seen::NotSeen => " *(not seen in turn)*",
                Seen::NotACommand => "",
            };
            match state {
                "Stale" => {
                    let prev = ev.head.as_deref().map(|h| format!(" at `{}`", h.chars().take(7).collect::<String>())).unwrap_or_default();
                    match ev.stale_why.as_deref().filter(|w| !w.is_empty()) {
                        Some(why) => out.push_str(&format!("  Stale ({why}). Previously verified{prev}: {text}\n")),
                        None => out.push_str(&format!("  Previously verified{prev}: {text}\n")),
                    }
                }
                "Needs you" | "Failed" => out.push_str(&format!("  {text}\n")),
                _ => out.push_str(&format!("  {text}{seen_tag}\n")),
            }
        }
    }
    Some(out.trim_end().to_owned())
}

/// "2 of 3 done", "No merge checks".
pub fn count_text(checks: &[Check]) -> String {
    if checks.is_empty() {
        return "No merge checks".to_owned();
    }
    let done = checks.iter().filter(|t| t.done()).count();
    format!("{} of {} done", crate::words::number(done), crate::words::number(checks.len()))
}

fn origin_words(o: Origin) -> &'static str {
    match o {
        Origin::User => "added by the user",
        Origin::Coordinator => "added by the coordinator",
        Origin::Agent => "added by you",
        Origin::Comment => "from a diff comment",
        Origin::Advisor => "flagged by the advisor",
        Origin::Project => "required by project",
    }
}

/// One line per safeguard as the agent reads it, with its id and its state at `head`:
/// `- [2] Verified at 4f1c2ab · added by you · Login test passes`.
pub fn format_list(checks: &[Check], head: Option<&str>) -> String {
    let mut out = String::new();
    for c in checks {
        let ev = c.evidence.as_ref().map(|e| crate::model::clip(&e.text, 120)).unwrap_or_default();
        let state = match c.state(head) {
            "Verified" => match c.evidence.as_ref().and_then(|e| e.head.as_deref()) {
                Some(h) => format!("Verified at {}", h.chars().take(7).collect::<String>()),
                None => "Verified".to_owned(),
            },
            "Stale" => match c.evidence.as_ref().and_then(|e| e.stale_why.as_deref()).filter(|w| !w.is_empty()) {
                Some(why) => format!("Stale ({why})"),
                None => "Stale (the branch moved since it was verified)".to_owned(),
            },
            "Failed" => format!("Failed: {ev}"),
            "Needs you" => format!("Needs you: {ev}"),
            "Confirmed" => "Confirmed by the user".to_owned(),
            other => other.to_owned(),
        };
        out.push_str(&format!("- [{}] {state} · {} · {}", c.id, origin_words(c.origin), c.text));
        if let Some(src) = &c.source {
            out.push_str(&format!(" ({})", src.reference()));
        }
        out.push('\n');
    }
    out
}

/// The rules every thread brief carries, with or without safeguards yet.
pub const RULES: &str = "Safeguards are risks you must prove you handled before you report done. Each has an id. Report on them in \"safeguards\" (see the report contract).
- When you notice a risk that needs extra care (an edge case, a migration, a public interface, a flaky area, a user-visible change), add it as a safeguard. Say why in one line.
- Before you report \"done\", verify each one with fresh evidence from this branch: the command you ran and its result line, a `file:line`, or a snapshot path. Restating the safeguard is not evidence.
- If a check fails, report it as \"failed\" with the reason. Fix it or say what blocks you.
- If you cannot check it yourself (a device, staging, a person), report \"needs_you\" and say what the user must check.
- A new commit makes a verified safeguard stale: verify it again. Only the user can confirm a safeguard, and you can remove only the ones you added.
";

/// The `## Safeguards` section of a thread's `brief.md`: the rules, then the list at start.
pub fn brief_section(checks: &[Check], head: Option<&str>) -> String {
    let list = if checks.is_empty() { "This thread has no safeguards yet.\n".to_owned() } else { format_list(checks, head) };
    format!("\n## Safeguards\n\n{RULES}\n{list}")
}

/// The block prepended to a thread's next message when its safeguards changed since it last saw
/// them (comparing the rendered list, states included, against `checks_seen.md`). A commit that
/// makes a verified one stale changes the rendering, so it is named here too.
pub fn update_block(seen: &str, checks: &[Check], head: Option<&str>) -> Option<String> {
    let current = format_list(checks, head);
    if seen.trim() == current.trim() {
        return None;
    }
    if current.is_empty() {
        return Some("<safeguards>\nAll safeguards for this thread were removed.\n</safeguards>\n\n".to_owned());
    }
    Some(format!("<safeguards>\nYour safeguards changed. Verify each before you report done:\n{current}</safeguards>\n\n"))
}

fn seen_line_id(line: &str) -> Option<u64> {
    line.strip_prefix("- [")?.split_once(']')?.0.parse().ok()
}

/// Update `checks_seen.md` with only the safeguards that a turn's report actually touched
/// (`receipts`). Untouched lines stay as the agent last saw them so newly stale safeguards
/// (from a commit this turn) and mid-turn user/coordinator changes still surface in the next
/// `<safeguards>` update block.
pub fn apply_seen(seen: &str, checks: &[Check], head: Option<&str>, receipts: &[Receipt]) -> String {
    if receipts.is_empty() {
        return seen.to_owned();
    }
    let touched: std::collections::HashSet<u64> = receipts.iter().map(|r| r.id).collect();
    let mut out = String::new();
    let mut emitted = std::collections::HashSet::new();
    for line in seen.lines().filter(|l| !l.trim().is_empty()) {
        if let Some(id) = seen_line_id(line) && touched.contains(&id) {
            emitted.insert(id);
            if let Some(c) = checks.iter().find(|c| c.id == id) {
                out.push_str(&format_list(std::slice::from_ref(c), head));
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    for c in checks {
        if touched.contains(&c.id) && !emitted.contains(&c.id) {
            out.push_str(&format_list(std::slice::from_ref(c), head));
        }
    }
    out
}

// ---- What a turn's report does to the list ----

/// At most this many new safeguards are taken from one report.
pub const MAX_ADDS_PER_TURN: usize = 3;
/// At most this many safeguards the agent added live on one thread.
pub const MAX_AGENT_PER_THREAD: usize = 12;
/// Evidence shorter than this (trimmed) is not evidence.
pub const MIN_EVIDENCE: usize = 12;

/// One `safeguards` item of a report: with an `id` it updates that safeguard, without one it adds
/// `text`. `status` is the agent's word (`verified`, `failed`, `needs_you`, `open`, `removed`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reported {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evidence: String,
}

/// The facts of the turn a report ends.
pub struct Turn<'a> {
    pub turn: u32,
    /// The branch head at the turn's end.
    pub head: Option<&'a str>,
    /// The effective base OID at the turn's end, stored on `Verified` evidence for clean-rebase carry-forward.
    pub base_oid: Option<&'a str>,
    /// Stable git patch-id of `base_oid..head`, stored on `Verified` evidence for clean-rebase carry-forward.
    pub patch_id: Option<&'a str>,
    pub now: i64,
    /// The commands the turn's shell tool runs ran.
    pub runs: &'a [String],
}

/// True when any reported item attempts to mark a safeguard `verified`.
pub fn wants_verification(items: &[Reported]) -> bool {
    items.iter().any(|item| matches!(want(&item.status), Some(Want::Set(Status::Verified))))
}

enum Want {
    Set(Status),
    Removed,
}

fn want(word: &str) -> Option<Want> {
    match word.trim().to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
        "verified" => Some(Want::Set(Status::Verified)),
        "failed" => Some(Want::Set(Status::Failed)),
        "needs_you" => Some(Want::Set(Status::NeedsYou)),
        "open" => Some(Want::Set(Status::Open)),
        "confirmed" => Some(Want::Set(Status::Confirmed)),
        "removed" | "remove" => Some(Want::Removed),
        _ => None,
    }
}

/// Lowercase letters and digits only, for duplicate checks.
fn norm(t: &str) -> String {
    t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Evidence counts when it is long enough and is not the safeguard said again.
fn is_evidence(ev: &str, text: &str) -> bool {
    let ev = ev.trim();
    ev.chars().count() >= MIN_EVIDENCE && norm(ev) != norm(text)
}

/// Programs an evidence line can start with and still read as a command.
const PROGRAMS: &[&str] = &[
    "cargo", "git", "gh", "npm", "npx", "pnpm", "yarn", "bun", "node", "deno", "python", "python3", "pytest", "uv", "make", "just", "sh", "bash", "zsh", "swift", "xcodebuild", "xcrun", "go", "rustc", "rg", "grep", "ls", "cat", "test", "diff", "jq", "curl", "ruff", "mypy", "tsc", "eslint", "docker", "agent-cli", "loomctl", "loom",
];

/// The command an evidence line names, when it names one: its first backtick span, or the part
/// before the first `:`. `None` for a `file:line`, a snapshot path or prose.
fn named_command(ev: &str) -> Option<String> {
    let ev = ev.trim();
    let first = ev.split_whitespace().next().unwrap_or("");
    let file_line = first.split_once(':').is_some_and(|(f, l)| f.contains('.') && l.chars().next().is_some_and(|c| c.is_ascii_digit()));
    if file_line {
        return None;
    }
    let cand = match ev.split('`').nth(1).filter(|s| !s.trim().is_empty() && ev.matches('`').count() >= 2) {
        Some(span) => span,
        None => ev.split(':').next().unwrap_or(""),
    };
    let cand = cand.trim().trim_start_matches('$').trim();
    let program = cand.split_whitespace().find(|w| !(w.contains('=') && !w.starts_with('-'))).unwrap_or("");
    let lower = program.to_ascii_lowercase();
    if lower.ends_with(".png") || lower.ends_with(".jpg") {
        return None;
    }
    let base = lower.rsplit('/').next().unwrap_or("");
    let looks = program.starts_with("./") || program.starts_with("../") || ["bin/", "scripts/", "target/"].iter().any(|p| program.starts_with(p)) || lower.ends_with(".sh") || lower.ends_with(".py") || PROGRAMS.contains(&base);
    looks.then(|| cand.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Whether the command `ev` names ran in this turn (`runs`, one command each).
pub fn seen(ev: &str, runs: &[String]) -> Seen {
    let Some(cmd) = named_command(ev) else { return Seen::NotACommand };
    let ran = runs.iter().any(|r| {
        let r = r.split_whitespace().collect::<Vec<_>>().join(" ");
        (cmd.chars().count() >= 4 && r.contains(&cmd)) || (r.chars().count() >= 8 && cmd.contains(&r))
    });
    if ran { Seen::Ran } else { Seen::NotSeen }
}

/// Set `c` to what the agent reported. Returns a note when Loom kept it as it was.
fn set(c: &mut Check, to: Status, evidence: &str, t: &Turn) -> Option<String> {
    match to {
        Status::Confirmed => return Some(format!("Only the user can confirm a safeguard; [{}] stays {}.", c.id, c.state(t.head))),
        // The user vouched for it: only a failure the agent found moves it.
        Status::Open | Status::Verified | Status::NeedsYou if c.status == Status::Confirmed => return None,
        Status::Open => {
            if c.status != Status::Open {
                c.status = Status::Open;
                c.updated = t.now;
            }
            return None;
        }
        Status::Verified | Status::Failed | Status::NeedsYou => {}
    }
    if !is_evidence(evidence, &c.text) {
        let word = match to {
            Status::Failed => "failed",
            Status::NeedsYou => "needs you",
            Status::Open | Status::Verified | Status::Confirmed => "verified",
        };
        return Some(format!("Loom did not mark [{}] {word}: no evidence. Give the command and its result line, a file:line, or a snapshot path.", c.id));
    }
    let text = crate::model::clip(&evidence.split_whitespace().collect::<Vec<_>>().join(" "), TEXT_LIMIT);
    let seen = seen(&text, t.runs);
    let (base_oid, patch_id) = if to == Status::Verified {
        (t.base_oid.map(str::to_owned), t.patch_id.map(str::to_owned))
    } else {
        (None, None)
    };
    c.status = to;
    c.evidence = Some(Evidence { text, turn: t.turn, head: t.head.map(str::to_owned), base_oid, patch_id, stale_why: None, seen });
    c.updated = t.now;
    None
}

/// One safeguard change a turn's report made, stored on the turn's `report` transcript item so
/// the report card shows what the agent noticed, proved, or flagged.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Receipt {
    pub id: u64,
    pub kind: ReceiptKind,
    /// True when the agent added this safeguard on this turn (including when also verified/marked).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub added: bool,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    #[serde(default)]
    pub seen: Seen,
}

/// What a turn did to a safeguard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptKind {
    #[default]
    Added,
    Verified,
    Failed,
    NeedsYou,
    /// Marked back to open.
    Open,
    Removed,
}

/// The result of applying a turn's reported safeguards: notes for what Loom did not take, and
/// receipts for what actually changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub notes: Vec<String>,
    pub receipts: Vec<Receipt>,
}

fn receipt_from_check(c: &Check, default_kind: ReceiptKind, added: bool) -> Receipt {
    let kind = match c.status {
        Status::Verified => ReceiptKind::Verified,
        Status::Failed => ReceiptKind::Failed,
        Status::NeedsYou => ReceiptKind::NeedsYou,
        Status::Open | Status::Confirmed => default_kind,
    };
    Receipt {
        id: c.id,
        kind,
        added,
        text: c.text.clone(),
        why: if added { c.why.clone() } else { None },
        evidence: c.evidence.as_ref().map(|e| e.text.clone()),
        seen: c.evidence.as_ref().map_or(Seen::NotACommand, |e| e.seen),
    }
}

fn apply_existing_safeguard(
    list: &mut [Check],
    id: u64,
    item: &Reported,
    target: Option<Want>,
    t: &Turn,
    outcome: &mut ApplyOutcome,
    remove: &mut Vec<u64>,
) -> bool {
    let Some(c) = list.iter_mut().find(|c| c.id == id) else {
        return false;
    };
    match target {
        Some(Want::Removed) if c.origin == Origin::Agent => {
            if !remove.contains(&id) {
                remove.push(id);
                outcome.receipts.push(Receipt { id, kind: ReceiptKind::Removed, text: c.text.clone(), ..Receipt::default() });
            }
        }
        Some(Want::Removed) => outcome.notes.push(format!("Loom kept [{id}]: only the user can remove a safeguard {}.", origin_words(c.origin))),
        Some(Want::Set(to)) => {
            let prev = (c.status, c.evidence.clone());
            if let Some(n) = set(c, to, &item.evidence, t) {
                outcome.notes.push(n);
            } else if (c.status, c.evidence.clone()) != prev {
                outcome.receipts.push(receipt_from_check(c, ReceiptKind::Open, false));
            }
        }
        None => {}
    }
    true
}

/// Apply a report's `safeguards` to the thread's list, returning both notes and receipts.
/// New ones are capped (`MAX_ADDS_PER_TURN`, `MAX_AGENT_PER_THREAD`) and deduplicated; an update
/// needs evidence; unknown ids are dropped; the agent can remove only what it added.
pub fn apply_with_receipts(list: &mut Vec<Check>, items: &[Reported], t: &Turn) -> ApplyOutcome {
    let mut outcome = ApplyOutcome::default();
    let mut unknown = Vec::new();
    let mut remove = Vec::new();
    let (mut wanted, mut kept) = (0usize, 0usize);
    for item in items {
        let target = want(&item.status);
        if !item.status.trim().is_empty() && target.is_none() {
            outcome.notes.push(format!("Loom ignored a safeguard status \"{}\": use verified, failed, needs_you or removed.", crate::model::clip(item.status.trim(), 40)));
            continue;
        }
        if let Some(id) = item.id {
            if !apply_existing_safeguard(list, id, item, target, t, &mut outcome, &mut remove) {
                unknown.push(format!("[{id}]"));
            }
            continue;
        }
        let Some(text) = clean_text(&item.text) else { continue };
        let key = norm(&text);
        if list.iter().any(|c| norm(&c.text) == key) {
            continue;
        }
        wanted += 1;
        let agent_now = list.iter().filter(|c| c.origin == Origin::Agent).count();
        if kept >= MAX_ADDS_PER_TURN || agent_now >= MAX_AGENT_PER_THREAD {
            continue;
        }
        kept += 1;
        let mut c = Check::new(next_id(list), text, Origin::Agent, t.now);
        c.why = clean_text(&item.why).map(|w| crate::model::clip(&w, 200));
        if let Some(Want::Set(to)) = target {
            outcome.notes.extend(set(&mut c, to, &item.evidence, t));
        }
        outcome.receipts.push(receipt_from_check(&c, ReceiptKind::Added, true));
        list.push(c);
    }
    list.retain(|c| !remove.contains(&c.id));
    if kept < wanted {
        outcome.notes.push(format!("Loom kept {} of {} new safeguards (at most {MAX_ADDS_PER_TURN} a turn and {MAX_AGENT_PER_THREAD} a thread).", crate::words::number(kept), crate::words::number(wanted)));
    }
    if !unknown.is_empty() {
        outcome.notes.push(format!("Loom dropped updates to unknown safeguards: {}.", unknown.join(", ")));
    }
    outcome
}

/// Apply a report's `safeguards` to the thread's list. New ones are capped (`MAX_ADDS_PER_TURN`,
/// `MAX_AGENT_PER_THREAD`) and deduplicated; an update needs evidence; unknown ids are dropped;
/// the agent can remove only what it added. Returns one note per thing Loom did not take.
pub fn apply(list: &mut Vec<Check>, items: &[Reported], t: &Turn) -> Vec<String> {
    apply_with_receipts(list, items, t).notes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: u64, text: &str, done: bool) -> Check {
        let mut c = Check::new(id, text, Origin::User, 0);
        c.set_done(done);
        c
    }

    fn comment(path: &str, side: Side, line: u32, end_line: u32) -> DiffComment {
        DiffComment { id: 4, path: path.into(), side, line, end_line, line_text: "let x = 1;".into(), text: "  Use a constant\nhere. ".into(), state: CommentState::Open, created: 0, sent: None }
    }

    fn rep(id: Option<u64>, text: &str, status: &str, evidence: &str) -> Reported {
        Reported { id, text: text.into(), why: String::new(), status: status.into(), evidence: evidence.into() }
    }

    fn turn<'a>(head: Option<&'a str>, runs: &'a [String]) -> Turn<'a> {
        Turn { turn: 3, head, base_oid: None, patch_id: None, now: 50, runs }
    }

    #[test]
    fn every_unsettled_safeguard_refuses_and_each_is_named() {
        let mut list = vec![t(1, "Add a regression test", false), t(2, "Run the migration", true)];
        assert_eq!(unsettled(&list, Some("aaa1111")).iter().map(|t| t.id).collect::<Vec<_>>(), [1]);
        assert_eq!(refusal(&list, Some("aaa1111")).unwrap(), "Merge waits for 1 safeguard: \"Add a regression test\".");
        list.push(Check {
            status: Status::Verified,
            evidence: Some(Evidence { text: "cargo test: ok. 1 passed".into(), turn: 1, head: Some("aaa1111".into()), seen: Seen::Ran, ..Evidence::default() }),
            ..Check::new(3, "Stale once head moves", Origin::Agent, 0)
        });
        assert_eq!(refusal(&list, Some("aaa1111")).unwrap(), "Merge waits for 1 safeguard: \"Add a regression test\".", "verified at the same head is settled");
        assert_eq!(
            refusal(&list, Some("bbb2222")).unwrap(),
            "Merge waits for 2 safeguards: \"Add a regression test\", \"Stale once head moves\".",
            "a new head makes the verified one stale and blocks merge"
        );
        list.push(Check {
            status: Status::NeedsYou,
            evidence: Some(Evidence { text: "Needs a run on a real device".into(), turn: 1, head: Some("aaa1111".into()), seen: Seen::NotACommand, ..Evidence::default() }),
            ..Check::new(4, "Ask legal", Origin::Agent, 0)
        });
        list[0].set_done(true);
        assert_eq!(refusal(&list, Some("aaa1111")).unwrap(), "Merge waits for 1 safeguard: \"Ask legal\".");
        list[3].set_done(true);
        assert_eq!(refusal(&list, Some("aaa1111")), None, "all settled at this head, the merge may go ahead");
        assert_eq!(refusal(&[], Some("aaa1111")), None, "no safeguards never refuses");
    }

    #[test]
    fn nudge_message_names_only_open_and_stale_safeguards() {
        let runs = vec!["cargo test".to_owned()];
        let mut list = vec![
            Check::new(1, "Migration is reversible", Origin::User, 0),
            Check::new(2, "Login test passes", Origin::User, 0),
            Check::new(3, "Works on device", Origin::Agent, 0),
            Check::new(4, "Empty state renders", Origin::Agent, 0),
            t(5, "User confirmed", true),
        ];
        apply(
            &mut list,
            &[
                rep(Some(2), "", "verified", "cargo test: ok. 9 passed"),
                rep(Some(3), "", "needs_you", "Needs a real device; none attached here"),
                rep(Some(4), "", "failed", "Empty state test failed on line 42"),
            ],
            &turn(Some("aaa1111"), &runs),
        );
        // At aaa1111: only [1] is Open; [2] Verified, [3] NeedsYou, [4] Failed, [5] Confirmed.
        assert_eq!(
            nudge_message(&list, Some("aaa1111")).as_deref(),
            Some("You reported done, but 1 safeguard is not verified: [1] Migration is reversible. Verify it or mark it needs_you.")
        );
        // At bbb2222: [1] is Open and [2] is Stale.
        assert_eq!(
            nudge_message(&list, Some("bbb2222")).as_deref(),
            Some("You reported done, but 2 safeguards are not verified: [1] Migration is reversible, [2] Login test passes. Verify them or mark them needs_you.")
        );
        // With only Failed, NeedsYou, Verified (at head), and Confirmed: no nudge.
        list[0].set_done(true);
        assert_eq!(nudge_message(&list, Some("aaa1111")), None);
    }

    #[test]
    fn pr_section_renders_states_and_evidence_and_is_none_when_empty() {
        assert_eq!(pr_section(&[], Some("aaa1111")), None);
        let runs = vec!["cargo test -p loom-core checks".to_owned()];
        let mut list = vec![
            Check::new(1, "Login test passes", Origin::User, 0),
            Check::new(2, "Migration is reversible", Origin::Agent, 0),
            Check::new(3, "Works on a real device", Origin::Agent, 0),
            Check::new(4, "Check rollback", Origin::User, 0),
            t(5, "Legal sign-off", true),
        ];
        apply(
            &mut list,
            &[
                rep(Some(1), "", "verified", "cargo test -p loom-core checks: ok. 9 passed"),
                rep(Some(2), "", "verified", "cargo test migration: ok. 2 passed"),
                rep(Some(3), "", "needs_you", "Needs a run on test hardware; no device here"),
            ],
            &turn(Some("aaa1111"), &runs),
        );
        // At aaa1111: [1] and [2] are Verified, [3] Needs you, [4] Open, [5] Confirmed.
        let body = pr_section(&list, Some("aaa1111")).unwrap();
        assert!(body.starts_with("## Safeguards\n\n"), "{body}");
        assert!(body.contains("- [x] **Verified** (`aaa1111`) — Login test passes\n  cargo test -p loom-core checks: ok. 9 passed *(ran this turn)*"), "{body}");
        assert!(body.contains("- [x] **Verified** (`aaa1111`) — Migration is reversible\n  cargo test migration: ok. 2 passed *(not seen in turn)*"), "{body}");
        assert!(body.contains("- [ ] **Needs you** — Works on a real device\n  Needs a run on test hardware; no device here"), "{body}");
        assert!(body.contains("- [ ] **Open** — Check rollback"), "{body}");
        assert!(body.contains("- [x] **Confirmed** — Legal sign-off"), "{body}");

        // At bbb2222: [1] and [2] are Stale.
        let stale_body = pr_section(&list, Some("bbb2222")).unwrap();
        assert!(stale_body.contains("- [ ] **Stale** — Login test passes\n  Previously verified at `aaa1111`: cargo test -p loom-core checks: ok. 9 passed"), "{stale_body}");
    }

    #[test]
    fn a_comment_becomes_a_check_that_links_to_it() {
        let c = from_comment(&comment("src/a.rs", Side::New, 12, 12), "t-0001", 7, 99);
        assert_eq!((c.id, c.text.as_str(), c.done(), c.created, c.origin), (7, "Use a constant here.", false, 99, Origin::Comment));
        let src = c.source.unwrap();
        assert_eq!((src.thread.as_str(), src.comment, src.reference()), ("t-0001", 4, "src/a.rs:12".to_owned()));
        assert_eq!(from_comment(&comment("src/a.rs", Side::New, 12, 15), "t-0001", 1, 0).source.unwrap().reference(), "src/a.rs:12-15");
        assert_eq!(from_comment(&comment("README.md", Side::Old, 3, 3), "t-0001", 1, 0).source.unwrap().reference(), "README.md:3 (removed line)");
        assert_eq!(from_comment(&comment("README.md", Side::Old, 3, 5), "t-0001", 1, 0).source.unwrap().reference(), "README.md:3-5 (removed lines)");
    }

    #[test]
    fn text_is_one_bounded_line_and_the_count_says_how_many_are_done() {
        assert_eq!(clean_text("  a\n b  ").as_deref(), Some("a b"));
        assert_eq!(clean_text(" \n "), None);
        assert_eq!(clean_text(&"x".repeat(900)).unwrap().len(), TEXT_LIMIT);
        assert_eq!(count_text(&[]), "No merge checks");
        assert_eq!(count_text(&[t(1, "a", true), t(2, "b", true), t(3, "c", false)]), "2 of 3 done");
        assert_eq!(count_text(&[t(1, "a", false)]), "0 of 1 done");
        assert_eq!(next_id(&[t(3, "a", false)]), 4);
    }

    #[test]
    fn a_legacy_checks_file_loads_ticks_as_confirmed_and_saves_the_new_shape() {
        let old: Vec<Check> = serde_json::from_value(serde_json::json!([
            {"id": 1, "text": "Ticked", "done": true, "created": 5},
            {"id": 2, "text": "Not ticked", "done": false, "created": 6},
            {"id": 3, "text": "From a comment", "created": 7, "source": {"thread": "t-0002", "path": "a.rs", "side": "new", "line": 3, "end_line": 3, "comment": 9}},
        ]))
        .unwrap();
        assert_eq!(old.iter().map(|c| (c.status, c.origin)).collect::<Vec<_>>(), [(Status::Confirmed, Origin::User), (Status::Open, Origin::User), (Status::Open, Origin::Comment)]);
        assert!(old[0].settled(Some("abc")) && old[0].settled(None), "a tick holds at any head");
        let saved = serde_json::to_string(&old).unwrap();
        assert!(saved.contains("\"status\":\"confirmed\"") && !saved.contains("\"done\""), "{saved}");
        let back: Vec<Check> = serde_json::from_str(&saved).unwrap();
        assert_eq!(back, old, "the new shape reads back the same");
    }

    #[test]
    fn verified_without_evidence_stays_open_and_a_new_head_makes_it_stale() {
        let runs = vec!["cd x && cargo test -p loom-core checks".to_owned()];
        let mut list = vec![t(1, "Login test passes", false), t(2, "Migration is reversible", false)];
        let notes = apply(&mut list, &[rep(Some(1), "", "verified", "  "), rep(Some(2), "", "verified", "Migration is reversible")], &turn(Some("aaa1111"), &runs));
        assert_eq!(list.iter().map(|c| c.status).collect::<Vec<_>>(), [Status::Open, Status::Open], "no evidence, or the text again, is not proof");
        assert_eq!(notes.len(), 2);
        assert!(notes[0].starts_with("Loom did not mark [1] verified: no evidence."), "{notes:?}");

        let notes = apply(&mut list, &[rep(Some(1), "", "verified", "cargo test -p loom-core checks: test result: ok. 9 passed")], &turn(Some("aaa1111"), &runs));
        assert!(notes.is_empty(), "{notes:?}");
        let c = &list[0];
        let ev = c.evidence.as_ref().unwrap();
        assert_eq!((c.status, ev.turn, ev.head.as_deref(), ev.seen), (Status::Verified, 3, Some("aaa1111"), Seen::Ran));
        assert!(c.settled(Some("aaa1111")) && !c.stale(Some("aaa1111")));
        assert!(!c.settled(Some("bbb2222")) && c.stale(Some("bbb2222")), "any new commit makes it stale");
        assert_eq!(c.state(Some("bbb2222")), "Stale");
        assert_eq!(unsettled(&list, Some("bbb2222")).iter().map(|c| c.id).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(unsettled(&list, Some("aaa1111")).iter().map(|c| c.id).collect::<Vec<_>>(), [2]);
        assert!(format_list(&list, Some("bbb2222")).contains("- [1] Stale (the branch moved since it was verified) · added by the user · Login test passes\n"));
        assert!(format_list(&list, Some("aaa1111")).contains("- [1] Verified at aaa1111 ·"));
    }

    #[test]
    fn evidence_is_matched_against_the_turns_runs() {
        let runs = vec!["GIT_CONFIG_GLOBAL=/dev/null ./bin/agent-cli test -p loom-core".to_owned(), "ls".to_owned()];
        assert_eq!(seen("./bin/agent-cli test -p loom-core: ok. 12 passed", &runs), Seen::Ran);
        assert_eq!(seen("Ran `./bin/agent-cli test -p loom-core` and got ok", &runs), Seen::Ran);
        assert_eq!(seen("cargo test -p loom-app: ok", &runs), Seen::NotSeen, "a command this turn did not run");
        assert_eq!(seen("crates/loom-core/src/checks.rs:120 handles the legacy field", &runs), Seen::NotACommand);
        assert_eq!(seen("The empty state reads well in the snapshot", &runs), Seen::NotACommand);
        assert_eq!(seen("$LOOM_OUTBOX/empty.png shows the empty state", &runs), Seen::NotACommand);
    }

    #[test]
    fn additions_are_capped_deduplicated_and_marked_as_the_agents() {
        let mut list = vec![t(1, "Run the migration", false)];
        let items: Vec<Reported> = [" run the  MIGRATION ", "A", "B", "b", "C", "D", "E"].iter().map(|s| Reported { why: "risky".into(), ..rep(None, s, "", "") }).collect();
        let notes = apply(&mut list, &items, &turn(None, &[]));
        assert_eq!(list.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["Run the migration", "A", "B", "C"]);
        assert!(list[1..].iter().all(|c| c.origin == Origin::Agent && c.status == Status::Open && c.why.as_deref() == Some("risky") && c.created == 50));
        assert_eq!(notes, ["Loom kept 3 of 5 new safeguards (at most 3 a turn and 12 a thread)."]);
        // The thread cap counts the agent's own ones across turns.
        for i in 0..4 {
            apply(&mut list, &(0..3).map(|j| rep(None, &format!("x{i}{j}"), "", "")).collect::<Vec<_>>(), &turn(None, &[]));
        }
        assert_eq!(list.iter().filter(|c| c.origin == Origin::Agent).count(), MAX_AGENT_PER_THREAD);
        // Added and verified at once.
        let mut list = vec![];
        let notes = apply(&mut list, &[rep(None, "Old checks.json loads", "verified", "cargo test -p loom-core checks: ok. 9 passed")], &turn(Some("h1"), &[]));
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!((list[0].id, list[0].status, list[0].evidence.as_ref().unwrap().seen), (1, Status::Verified, Seen::NotSeen));
    }

    #[test]
    fn the_agent_cannot_remove_or_confirm_what_the_user_owns() {
        let mut list = vec![t(1, "Ask legal", false), Check::new(2, "Edge case", Origin::Agent, 0), Check::new(3, "Coordinator ask", Origin::Coordinator, 0)];
        let notes = apply(&mut list, &[rep(Some(1), "", "removed", ""), rep(Some(2), "", "removed", ""), rep(Some(3), "", "confirmed", ""), rep(Some(9), "", "verified", "cargo test: ok. 1 passed"), rep(Some(3), "", "done-ish", "")], &turn(None, &[]));
        assert_eq!(list.iter().map(|c| c.id).collect::<Vec<_>>(), [1, 3], "only the agent's own one goes");
        assert_eq!(list[1].status, Status::Open);
        assert_eq!(
            notes,
            [
                "Loom kept [1]: only the user can remove a safeguard added by the user.",
                "Only the user can confirm a safeguard; [3] stays Open.",
                "Loom ignored a safeguard status \"done-ish\": use verified, failed, needs_you or removed.",
                "Loom dropped updates to unknown safeguards: [9].",
            ]
        );
        // A user's tick holds; only a failure the agent found moves it.
        let mut list = vec![t(1, "Ask legal", true)];
        apply(&mut list, &[rep(Some(1), "", "needs_you", "Needs a person from legal to sign off")], &turn(None, &[]));
        assert_eq!(list[0].status, Status::Confirmed);
        apply(&mut list, &[rep(Some(1), "", "failed", "Legal said no on 8 Dec: see the mail")], &turn(None, &[]));
        assert_eq!(list[0].status, Status::Failed);
        assert_eq!(list[0].state(None), "Failed");
    }

    #[test]
    fn brief_section_and_update_block_render_safeguards_and_skip_unchanged() {
        let empty = brief_section(&[], None);
        assert!(empty.contains("## Safeguards") && empty.contains("no safeguards yet") && empty.contains("needs_you"), "{empty}");
        assert_eq!(update_block("", &[], None), None);

        let from_c = from_comment(&comment("src/a.rs", Side::New, 12, 12), "t-0001", 2, 0);
        let mut done = from_c.clone();
        done.set_done(true);
        let list = vec![t(1, "Run the migration", false), done];
        let brief = brief_section(&list, None);
        assert!(brief.contains("- [1] Open · added by the user · Run the migration\n"), "{brief}");
        assert!(brief.contains("- [2] Confirmed by the user · from a diff comment · Use a constant here. (src/a.rs:12)\n"), "{brief}");

        let seen = format_list(&list, None);
        assert_eq!(update_block(&seen, &list, None), None, "unchanged list sends nothing");

        let upd = update_block("", &list, None).unwrap();
        assert!(upd.starts_with("<safeguards>\n") && upd.contains("- [1] Open") && upd.ends_with("</safeguards>\n\n"), "{upd}");

        let cleared = update_block(&seen, &[], None).unwrap();
        assert!(cleared.contains("removed"), "{cleared}");
    }

    #[test]
    fn apply_with_receipts_records_only_actual_changes() {
        let runs = vec!["cargo test -p loom-core checks".to_owned()];
        let mut list = vec![t(1, "Login test passes", false), t(2, "Works on device", false), Check::new(3, "Temp agent guard", Origin::Agent, 0)];
        let out = apply_with_receipts(
            &mut list,
            &[
                rep(Some(1), "", "verified", "cargo test -p loom-core checks: ok. 9 passed"),
                rep(Some(2), "", "needs_you", "Needs a run on test hardware; no device here"),
                rep(Some(3), "", "removed", ""),
                Reported { why: "drops a column".into(), ..rep(None, "Migration is reversible", "", "") },
                rep(Some(1), "", "verified", "too short"),
            ],
            &turn(Some("aaa1111"), &runs),
        );
        assert_eq!(out.notes.len(), 1, "rejected short evidence produces a note, not a receipt");
        let summary: Vec<(ReceiptKind, bool, u64, Seen)> = out.receipts.iter().map(|r| (r.kind, r.added, r.id, r.seen)).collect();
        assert_eq!(
            summary,
            [
                (ReceiptKind::Verified, false, 1, Seen::Ran),
                (ReceiptKind::NeedsYou, false, 2, Seen::NotACommand),
                (ReceiptKind::Removed, false, 3, Seen::NotACommand),
                (ReceiptKind::Added, true, 4, Seen::NotACommand),
            ]
        );
        assert_eq!(out.receipts[3].why.as_deref(), Some("drops a column"));
    }

    #[test]
    fn apply_seen_preserves_untouched_stale_and_mid_turn_safeguards() {
        let runs = vec!["cargo test".to_owned()];
        // Turn 1: [1] verified at h1; agent has seen that list.
        let mut list = vec![t(1, "Login test passes", false)];
        let _ = apply_with_receipts(&mut list, &[rep(Some(1), "", "verified", "cargo test: ok. 1 passed")], &turn(Some("h111111"), &runs));
        let seen_before = format_list(&list, Some("h111111"));

        // Mid-turn: user adds [2]. Turn 2 commits h222222 and reports only a new agent safeguard [3].
        list.push(t(2, "Mid-turn user check", false));
        let out = apply_with_receipts(&mut list, &[rep(None, "Agent extra", "verified", "cargo test: ok. 1 passed")], &turn(Some("h222222"), &runs));
        let seen_after = apply_seen(&seen_before, &list, Some("h222222"), &out.receipts);

        // [1] keeps its old h111111 line and [2] is absent, so update_block at h222222 surfaces both.
        let block = update_block(&seen_after, &list, Some("h222222")).expect("must surface stale [1] and new [2]");
        assert!(block.contains("- [1] Stale (the branch moved since it was verified)"), "{block}");
        assert!(block.contains("- [2] Open · added by the user · Mid-turn user check"), "{block}");

        // When nothing outside the report changed (same head, no mid-turn additions), no echo.
        let mut clean = vec![t(1, "Login test passes", false)];
        let clean_seen = format_list(&clean, Some("h111111"));
        let out2 = apply_with_receipts(&mut clean, &[rep(Some(1), "", "verified", "cargo test: ok. 1 passed")], &turn(Some("h111111"), &runs));
        let next_seen = apply_seen(&clean_seen, &clean, Some("h111111"), &out2.receipts);
        assert_eq!(update_block(&next_seen, &clean, Some("h111111")), None);
    }

    #[test]
    fn carry_forward_moves_only_verified_checks_with_matching_patch_id_and_safe_base() {
        let runs = vec!["cargo test".to_owned()];
        let mut list = vec![
            t(1, "Unit tests pass", false),
            t(2, "Needs device check", false),
            t(3, "Failing edge case", false),
            t(4, "Open check", false),
            t(5, "Confirmed check", true),
            Check {
                status: Status::Verified,
                evidence: Some(Evidence { text: "cargo test: ok. 1 passed".into(), turn: 1, head: Some("h1".into()), seen: Seen::Ran, ..Evidence::default() }),
                ..Check::new(6, "Legacy verified without patch_id", Origin::Agent, 0)
            },
        ];
        let t1 = Turn { turn: 1, head: Some("h1"), base_oid: Some("b1"), patch_id: Some("pid1"), now: 10, runs: &runs };
        let notes = apply(
            &mut list,
            &[
                rep(Some(1), "", "verified", "cargo test: ok. 4 passed"),
                rep(Some(2), "", "needs_you", "Needs a run on a real device"),
                rep(Some(3), "", "failed", "cargo test: 1 failed on edge case"),
            ],
            &t1,
        );
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(list[0].evidence.as_ref().unwrap().patch_id.as_deref(), Some("pid1"));
        assert_eq!(list[0].evidence.as_ref().unwrap().base_oid.as_deref(), Some("b1"));
        assert_eq!(list[1].evidence.as_ref().unwrap().patch_id, None, "NeedsYou never stores patch_id");
        assert_eq!(list[2].evidence.as_ref().unwrap().patch_id, None, "Failed never stores patch_id");

        // Mismatched patch-id carries nothing forward.
        assert_eq!(carry_forward(&mut list, "h2", "b2", "pid_other", |_| true), 0);
        assert!(list[0].stale(Some("h2")));

        // Unsafe base move carries nothing forward.
        assert_eq!(carry_forward(&mut list, "h2", "b2", "pid1", |_| false), 0);
        assert!(list[0].stale(Some("h2")));

        // Matching patch-id + safe base carries only [1]; legacy [6], NeedsYou [2], and Failed [3] do not move.
        assert_eq!(carry_forward(&mut list, "h2", "b2", "pid1", |ob| ob == "b1"), 1);
        assert!(list[0].settled(Some("h2")) && !list[0].stale(Some("h2")));
        assert_eq!(list[0].evidence.as_ref().unwrap().head.as_deref(), Some("h2"));
        assert_eq!(list[0].evidence.as_ref().unwrap().base_oid.as_deref(), Some("b2"));
        assert_eq!(list[1].evidence.as_ref().unwrap().head.as_deref(), Some("h1"));
        assert_eq!(list[2].evidence.as_ref().unwrap().head.as_deref(), Some("h1"));
        assert!(list[5].stale(Some("h2")), "legacy Verified without patch_id fails closed");
    }

    #[test]
    fn legacy_host_check_json_deserializes_and_stale_reasons_work() {
        let mut list: Vec<Check> = serde_json::from_str(
            r#"[{"id":1,"text":"Gate","created":10,"origin":"project","status":"verified","host_check":"gate","required":true,"evidence":{"text":"ok","turn":1,"head":"1111111aaaa","base_oid":"b1","patch_id":"pid1","input_hash":"abc","verified_head":"1111111aaaa","seen":"ran"}}]"#,
        )
        .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].status, Status::Verified);
        assert_eq!(
            record_stale_reasons(&mut list, "2222222bbbb", |_, _| Some("changed file: src/lib.rs".into())),
            1
        );
        assert!(format_list(&list, Some("2222222bbbb")).contains("Stale (changed file: src/lib.rs)"));
        assert_eq!(carry_forward(&mut list, "2222222bbbb", "b2", "pid1", |ob| ob == "b1"), 1);
        assert_eq!(list[0].evidence.as_ref().unwrap().stale_why, None);
    }
}
