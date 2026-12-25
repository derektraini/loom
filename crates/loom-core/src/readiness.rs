//! Whether a thread's work is ready to land, as one-line facts: commits, uncommitted changes,
//! a merge conflict, the pull request and its review, safeguards, skipped tests and open
//! comments. Pure: it reads what the app already holds, runs nothing and asks no network.
//!
//! The Coordinator board's Ready to land rows and the queue's Ready cards both say these
//! facts, so the two never disagree. Safeguards are distinct from CI (GitHub's status checks) and
//! Local checks (the repo's check command), so readiness never says a bare "checks".
//!
//! A *hold* says the thread's next step depends on another thread: an [`AfterLink`] whose
//! prerequisite has not landed, or a [`PeerWait`] (the thread asked a peer something and waits
//! for its answer). Holds are derived, never a thread state: the thread stays ready for review,
//! its row sits under its prerequisite (held) or in In progress (waiting), and Merge waits. The board, the queue,
//! the sidebar and `Hub::merge` all read [`holds`] and [`slot`], so they cannot disagree.

use crate::checks::{Check, Status};
use crate::model::{AfterLink, GitFacts, PeerWait, StateKind, ThreadKind, ThreadMeta, ThreadState, Wait};
use crate::pr::{Mergeable, PrState, PullRequest};
use crate::words::{number, plural, plural_with};

/// How a fact reads. `Blocks` holds the next action and comes first, in warning ink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Blocks,
    /// Worth a look, never holds anything (skipped tests).
    Warn,
    Plain,
}

/// What a fact is about, so a surface can pair it with its one fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Commits,
    Uncommitted,
    Conflict,
    Pr,
    Review,
    Safeguards,
    SkippedTests,
    Comments,
    /// A hold: another thread lands first ("After Login form").
    After,
    /// Threads held until this one lands ("unblocks Search bar").
    Unblocks,
    /// A hold: the thread waits for a peer's answer ("Waiting on Search bar"), or a peer's turn
    /// ended without one ("no reply from Search bar").
    Waiting,
}

/// Where a merge conflict was seen. The last local merge failure always shows; otherwise, for a
/// live pull request, GitHub's `mergeable` decides (local main may be stale: Loom never fetches).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conflict {
    None,
    /// The last local merge hit conflicts (the thread waits on [`Wait::MergeConflict`]).
    LocalMerge,
    /// GitHub says the live pull request conflicts with its base.
    GitHub(u64),
}

impl Conflict {
    pub fn of(t: &ThreadMeta) -> Self {
        if matches!(t.state, ThreadState::WaitingOnYou(Wait::MergeConflict { .. })) {
            return Conflict::LocalMerge;
        }
        match t.pr.as_ref().filter(|p| p.is_live()) {
            Some(p) if p.mergeable == Some(Mergeable::Conflicting) => Conflict::GitHub(p.number),
            _ => Conflict::None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    pub kind: Kind,
    pub tone: Tone,
    pub text: String,
}

/// What the facts are read from: all of it is already in the app (the thread, its merge checks)
/// or sent at project open (the open-comment count).
#[derive(Clone, Copy, Debug)]
pub struct Inputs<'a> {
    pub git: &'a GitFacts,
    pub pr: Option<&'a PullRequest>,
    pub checks: &'a [Check],
    /// Skipped existing tests, as `file: line` (`ThreadMeta.silenced_tests`).
    pub skipped: &'a [String],
    pub open_comments: usize,
    pub conflict: Conflict,
    /// What holds the thread ([`holds`]).
    pub holds: &'a [Hold],
    /// Titles of the threads held until this one lands ([`unblocks`]).
    pub unblocks: &'a [String],
    /// Titles of peers whose turn ended without the answer this thread waited for.
    pub no_reply: &'a [String],
}

impl<'a> Inputs<'a> {
    /// The inputs for one thread, given its merge checks and open-comment count.
    pub fn of(t: &'a ThreadMeta, checks: &'a [Check], open_comments: usize) -> Self {
        Inputs { git: &t.git, pr: t.pr.as_ref(), checks, skipped: &t.silenced_tests, open_comments, conflict: Conflict::of(t), holds: &[], unblocks: &[], no_reply: &t.no_reply }
    }

    /// The same inputs with the thread's holds and the threads it unblocks.
    pub fn with_links(self, holds: &'a [Hold], unblocks: &'a [String]) -> Self {
        Inputs { holds, unblocks, ..self }
    }
}

fn push_pr_facts(out: &mut Vec<Fact>, pr: Option<&PullRequest>, git: &GitFacts) {
    match pr {
        Some(p) => {
            let state = match p.state {
                PrState::Open => "",
                PrState::Draft => " draft",
                PrState::Merged => " merged",
                PrState::Closed => " closed",
            };
            let tone = if p.state == PrState::Closed { Tone::Blocks } else { Tone::Plain };
            out.push(Fact { kind: Kind::Pr, tone, text: format!("PR #{}{state}", p.number) });
        }
        None if git.ahead > 0 => out.push(Fact { kind: Kind::Pr, tone: Tone::Plain, text: "never pushed".to_owned() }),
        None => {}
    }
    let Some(p) = pr.filter(|p| p.is_live()) else { return };
    if let Some(r) = p.review.as_deref() {
        let tone = if r == "Changes requested" { Tone::Blocks } else { Tone::Plain };
        out.push(Fact { kind: Kind::Review, tone, text: r.to_owned() });
    }
    let pr_head_current = p.head.as_deref().is_none_or(|ph| git.head.as_deref().is_none_or(|lh| lh == ph));
    if pr_head_current && p.failing_checks.is_empty() && !p.pending_checks.is_empty() {
        out.push(Fact { kind: Kind::Review, tone: Tone::Plain, text: format!("CI {}/{} running", p.passed_checks, p.ci_total()) });
    }
    for reason in p.attention_reasons() {
        match reason {
            crate::pr::PrAttentionReason::ChecksFailing { .. } if pr_head_current => {
                out.push(Fact { kind: Kind::Review, tone: Tone::Warn, text: reason.label() });
            }
            crate::pr::PrAttentionReason::UnresolvedThreads { .. } => {
                out.push(Fact { kind: Kind::Review, tone: Tone::Warn, text: reason.label() });
            }
            crate::pr::PrAttentionReason::ChecksFailing { .. }
            | crate::pr::PrAttentionReason::ChangesRequested
            | crate::pr::PrAttentionReason::Conflicts => {}
        }
    }
}

fn push_safeguard_facts(out: &mut Vec<Fact>, checks: &[Check], head: Option<&str>) {
    if checks.is_empty() {
        return;
    }
    let missing = crate::checks::unsettled(checks, head);
    if missing.is_empty() {
        let n = number(checks.len());
        out.push(Fact { kind: Kind::Safeguards, tone: Tone::Plain, text: format!("safeguards {n} of {n} verified") });
        return;
    }
    let needs_you = missing.iter().filter(|c| c.status == Status::NeedsYou).count();
    let failed = missing.iter().filter(|c| c.status == Status::Failed).count();
    let stale = missing.iter().filter(|c| c.stale(head)).count();
    let open = missing.iter().filter(|c| c.status == Status::Open).count();
    if needs_you > 0 {
        let text = if needs_you == 1 { "1 safeguard needs you".to_owned() } else { format!("{} safeguards need you", number(needs_you)) };
        out.push(Fact { kind: Kind::Safeguards, tone: Tone::Blocks, text });
    }
    if failed > 0 {
        out.push(Fact { kind: Kind::Safeguards, tone: Tone::Blocks, text: format!("{} failed", plural(failed, "safeguard")) });
    }
    if stale > 0 {
        out.push(Fact { kind: Kind::Safeguards, tone: Tone::Blocks, text: format!("{} stale", plural(stale, "safeguard")) });
    }
    if open > 0 {
        out.push(Fact { kind: Kind::Safeguards, tone: Tone::Blocks, text: format!("{} unverified", plural(open, "safeguard")) });
    }
}

/// A thread's readiness facts: those that block first, then the rest in a fixed order (pull
/// request, commits, merge checks, skipped tests, comments). Only facts that exist show.
pub fn facts(i: Inputs) -> Vec<Fact> {
    let fact = |kind, tone, text: String| Fact { kind, tone, text };
    let mut out = Vec::new();
    for h in i.holds {
        let kind = if matches!(h, Hold::Waiting { .. }) { Kind::Waiting } else { Kind::After };
        out.push(fact(kind, Tone::Blocks, h.words()));
    }
    for title in i.no_reply {
        out.push(fact(Kind::Waiting, Tone::Warn, format!("no reply from {title}")));
    }
    match i.unblocks {
        [] => {}
        [one] => out.push(fact(Kind::Unblocks, Tone::Plain, format!("unblocks {one}"))),
        many => out.push(fact(Kind::Unblocks, Tone::Plain, format!("unblocks {}", plural(many.len(), "thread")))),
    }
    match i.conflict {
        Conflict::None => {}
        Conflict::LocalMerge => out.push(fact(Kind::Conflict, Tone::Blocks, "merge conflict".to_owned())),
        Conflict::GitHub(n) => out.push(fact(Kind::Conflict, Tone::Blocks, format!("conflicts on GitHub · PR #{n}"))),
    }
    if i.git.dirty {
        out.push(fact(Kind::Uncommitted, Tone::Blocks, "uncommitted changes".to_owned()));
    }
    push_pr_facts(&mut out, i.pr, i.git);
    let commits = if i.git.ahead > 0 { plural(i.git.ahead as usize, "commit") } else { "no commits".to_owned() };
    let commits_tone = if i.git.ahead == 0 && i.pr.is_none() { Tone::Blocks } else { Tone::Plain };
    out.push(fact(Kind::Commits, commits_tone, commits));
    push_safeguard_facts(&mut out, i.checks, i.git.head.as_deref());
    if !i.skipped.is_empty() {
        out.push(fact(Kind::SkippedTests, Tone::Warn, plural_with(i.skipped.len(), "skipped test", "skipped tests")));
    }
    if i.open_comments > 0 {
        out.push(fact(Kind::Comments, Tone::Plain, plural(i.open_comments, "open comment")));
    }
    out.sort_by_key(|f| f.tone != Tone::Blocks);
    out
}

/// The facts as one line: "merge checks 1 of 3 · PR #131 · Approved · 2 commits".
pub fn line(facts: &[Fact]) -> String {
    facts.iter().map(|f| f.text.as_str()).collect::<Vec<_>>().join(" · ")
}

/// Whether anything holds the land.
pub fn blocked(facts: &[Fact]) -> bool {
    facts.iter().any(|f| f.tone == Tone::Blocks)
}

/// Whether a thread has a row in the board's Ready to land group: ready for review with work to
/// land, any idle thread with an open pull request, a merge running, or a merge that hit
/// conflicts (its row keeps the conflict fact and Ask thread to rebase). A turn in flight, an
/// ask, a failure and a resolved thread each live elsewhere (In progress, the queue, Done).
pub fn on_board(t: &ThreadMeta) -> bool {
    if t.git.landed && t.state.kind() != StateKind::Landing {
        return false;
    }
    let live_pr = t.pr.as_ref().is_some_and(PullRequest::is_live);
    match t.state {
        ThreadState::Landing => true,
        ThreadState::ReadyForReview { .. } | ThreadState::WaitingOnYou(Wait::MergeConflict { .. }) => t.git.ahead > 0 || t.git.dirty || live_pr,
        ThreadState::Idle { .. } | ThreadState::Stopped { .. } => live_pr,
        ThreadState::Queued { .. }
        | ThreadState::Working
        | ThreadState::WaitingOnYou(Wait::Permission { .. } | Wait::Asked { .. } | Wait::Limit(_))
        | ThreadState::Failed { .. }
        | ThreadState::Resolved { .. } => false,
    }
}

// ---- holds ----------------------------------------------------------------------------------

/// What holds a thread's land: another thread, by its id and title (never shown as an id).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hold {
    /// This thread asked `on` something and waits for its answer. `on_stopped`: the peer failed
    /// or was stopped, so only the user can move it on (it gets a queue card).
    Waiting { on: String, title: String, since: i64, on_stopped: bool },
    /// Declared order: `on` lands first.
    After { on: String, title: String },
    /// The prerequisite closed without landing or was deleted, and this thread's branch starts
    /// from its branch: only the user can fix it (rebase onto the base, or remove the link).
    AfterGone { on: String, title: String },
    /// The links make a loop (only from a hand-edited thread.json; refused when declared).
    Loop { with: Vec<String> },
}

impl Hold {
    /// The thread it names, for Open and Remove link.
    pub fn on(&self) -> Option<&str> {
        match self {
            Hold::Waiting { on, .. } | Hold::After { on, .. } | Hold::AfterGone { on, .. } => Some(on),
            Hold::Loop { with } => with.first().map(String::as_str),
        }
    }

    /// The row's words: "After Login form".
    pub fn words(&self) -> String {
        match self {
            Hold::Waiting { title, on_stopped: false, .. } => format!("Waiting on {title}"),
            Hold::Waiting { title, on_stopped: true, .. } => format!("Waiting on {title} · it stopped"),
            Hold::After { title, .. } => format!("After {title}"),
            Hold::AfterGone { title, .. } => format!("After {title} · closed without landing"),
            Hold::Loop { .. } => "land-order loop".to_owned(),
        }
    }

    /// Whether only the user can clear it (it gets a queue card).
    pub fn needs_you(&self) -> bool {
        !matches!(self, Hold::After { .. } | Hold::Waiting { on_stopped: false, .. })
    }
}

/// The In progress row's words for a thread's waits: "Waiting on Search bar", "Waiting on Search
/// bar and 1 more", "Waiting on Search bar · it stopped". `None` when it waits on no one.
pub fn waiting_words(holds: &[Hold]) -> Option<String> {
    let waits: Vec<(&Hold, &str)> = holds
        .iter()
        .filter_map(|h| if let Hold::Waiting { title, .. } = h { Some((h, title.as_str())) } else { None })
        .collect();
    let (first, title) = *waits.first()?;
    Some(match waits.len() {
        1 => first.words(),
        n => format!("Waiting on {title} and {} more", crate::words::number(n - 1)),
    })
}

/// Where a thread sits on the Coordinator board, after the In progress check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Slot {
    /// Has work to land and waits for a peer's answer: an In progress row, not Ready to land.
    InProgressWaiting,
    /// Has work to land and nothing holds it.
    Ready,
    /// Has work to land and another thread lands first.
    Held,
    /// No row in Ready to land.
    None,
}

/// A thread landed: its branch reached the base, or GitHub merged its pull request (Loom never
/// fetches, so a PR merged there is not yet reachable from the local base).
pub fn landed(t: &ThreadMeta) -> bool {
    t.git.landed || t.pr.as_ref().is_some_and(|p| p.state == PrState::Merged)
}

/// The link's thread is gone for good: deleted, or closed without landing.
fn gone(p: Option<&ThreadMeta>) -> bool {
    p.is_none_or(|p| p.state.kind() == StateKind::Resolved && !landed(p))
}

/// Whether `t`'s branch (or its pull request's base) starts from the link's prerequisite's branch
/// or pull request head ref (a stacked branch / stacked PR).
pub fn stacked(t: &ThreadMeta, link: &AfterLink, p: Option<&ThreadMeta>) -> bool {
    let branch = p.and_then(|p| p.branch()).or(link.branch.as_deref());
    let pr_head = p.and_then(|p| p.pr.as_ref()).and_then(|pr| pr.head_ref.as_deref());
    let t_base = t.base();
    let t_pr_base = t.pr.as_ref().and_then(|pr| pr.base_ref.as_deref());
    branch.is_some_and(|b| t_base == Some(b) || t_pr_base == Some(b))
        || pr_head.is_some_and(|h| t_base == Some(h) || t_pr_base == Some(h))
}

/// What a link means now: still holds, satisfied (the hub removes it with a receipt), or gone
/// with nothing left to wait for (removed too).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    Holds,
    Landed,
    /// Gone and not stacked: the order no longer matters.
    Dropped,
    /// Gone and stacked: held until the user fixes it.
    GoneStacked,
}

pub fn link_state(t: &ThreadMeta, link: &AfterLink, all: &[ThreadMeta]) -> LinkState {
    let p = all.iter().find(|x| x.id == link.on);
    match p {
        Some(p) if landed(p) => LinkState::Landed,
        _ if gone(p) && stacked(t, link, p) => LinkState::GoneStacked,
        _ if gone(p) => LinkState::Dropped,
        _ => LinkState::Holds,
    }
}

/// Live links of a thread: those that still hold (for loop and order checks).
fn live_links<'a>(t: &'a ThreadMeta, all: &'a [ThreadMeta]) -> impl Iterator<Item = &'a AfterLink> + 'a {
    t.after.iter().filter(move |l| link_state(t, l, all) == LinkState::Holds)
}

/// A path of live links from `start` to `goal`, both included, if any.
fn path(all: &[ThreadMeta], start: &str, goal: &str) -> Option<Vec<String>> {
    let mut stack = vec![vec![start.to_owned()]];
    let mut seen = std::collections::HashSet::new();
    while let Some(p) = stack.pop() {
        let Some(at) = p.last().cloned() else { continue };
        if at == goal && p.len() > 1 {
            return Some(p);
        }
        if !seen.insert(at.clone()) {
            continue;
        }
        let Some(t) = all.iter().find(|t| t.id == at) else { continue };
        for l in live_links(t, all) {
            let mut next = p.clone();
            next.push(l.on.clone());
            stack.push(next);
        }
    }
    None
}

// ---- waits ----------------------------------------------------------------------------------

/// What a recorded wait means now (§3.3 of the land-order brief).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitState {
    /// The peer has not had its chance to answer yet (it is in a turn, queued, or has the message
    /// still to read).
    Holds,
    /// The peer failed or was stopped: the wait stays, and only the user can move it on.
    PeerStopped,
    /// The peer ended a turn after the message without answering: clear, with a "no reply" fact.
    NoReply,
    /// The peer was deleted: clear, with a receipt.
    Deleted,
}

/// Whether a thread has a turn in flight or about to start (the message may still reach it).
fn in_turn(t: &ThreadMeta) -> bool {
    matches!(t.state, ThreadState::Working | ThreadState::Queued { .. }) || t.pending_prompt
}

/// What `w` means now. `pending`: the waiting thread's message is still in the peer's outbox
/// (only the hub knows; pass `true` when unsure, which never clears a wait early). A reply
/// clears the wait where it is delivered ([`answered`]), not here.
pub fn wait_state(w: &PeerWait, all: &[ThreadMeta], pending: bool) -> WaitState {
    let Some(p) = all.iter().find(|p| p.id == w.on) else { return WaitState::Deleted };
    if matches!(p.state, ThreadState::Failed { .. } | ThreadState::Stopped { .. }) {
        WaitState::PeerStopped
    } else if !in_turn(p) && p.turns > w.on_turns && !pending {
        WaitState::NoReply
    } else {
        WaitState::Holds
    }
}

/// A message from `from` reached `t`: its waits on `from` are answered. Returns those cleared.
pub fn answered(t: &mut ThreadMeta, from: &str) -> Vec<PeerWait> {
    let (gone, kept): (Vec<PeerWait>, Vec<PeerWait>) = std::mem::take(&mut t.waits).into_iter().partition(|w| w.on == from);
    t.waits = kept;
    gone
}

/// What holds a thread. Pure: from the threads the app already has. Waits come first: a thread
/// that waits for an answer sits in In progress even when it also lands after another.
pub fn holds(t: &ThreadMeta, all: &[ThreadMeta]) -> Vec<Hold> {
    let mut out = Vec::new();
    for w in &t.waits {
        let p = all.iter().find(|x| x.id == w.on);
        let title = p.map_or_else(|| w.title.clone(), |p| p.title.clone());
        match wait_state(w, all, true) {
            WaitState::Holds => out.push(Hold::Waiting { on: w.on.clone(), title, since: w.since, on_stopped: false }),
            WaitState::PeerStopped => out.push(Hold::Waiting { on: w.on.clone(), title, since: w.since, on_stopped: true }),
            WaitState::NoReply | WaitState::Deleted => {}
        }
    }
    // A loop needs a link out of `t`. Without one, skip the search: this runs for every thread.
    if let Some(cycle) = (!t.after.is_empty()).then(|| path(all, &t.id, &t.id)).flatten() {
        out.push(Hold::Loop { with: cycle[1..].to_vec() });
        return out;
    }
    for l in &t.after {
        let p = all.iter().find(|x| x.id == l.on);
        let title = p.map_or_else(|| l.title.clone(), |p| p.title.clone());
        match link_state(t, l, all) {
            LinkState::Holds => out.push(Hold::After { on: l.on.clone(), title }),
            LinkState::GoneStacked => out.push(Hold::AfterGone { on: l.on.clone(), title }),
            LinkState::Landed | LinkState::Dropped => {}
        }
    }
    out
}

/// The titles of the threads that wait for `t` to land (their link on it still holds).
pub fn unblocks(t: &ThreadMeta, all: &[ThreadMeta]) -> Vec<String> {
    let mut out: Vec<(String, String)> = all.iter().filter(|d| d.state.kind() != StateKind::Resolved && live_links(d, all).any(|l| l.on == t.id)).map(|d| (d.id.clone(), d.title.clone())).collect();
    out.sort();
    out.into_iter().map(|(_, title)| title).collect()
}

/// Where a thread sits on the board after the In progress turn check. A merge already running is
/// never held; a wait for a peer's answer wins over an After link.
pub fn slot(t: &ThreadMeta, holds: &[Hold]) -> Slot {
    if !on_board(t) {
        Slot::None
    } else if holds.is_empty() || t.state == ThreadState::Landing {
        Slot::Ready
    } else if holds.iter().any(|h| matches!(h, Hold::Waiting { .. })) {
        Slot::InProgressWaiting
    } else {
        Slot::Held
    }
}

/// The land order of some threads: each prerequisite before the threads after it, a thread's
/// dependents right after it, and otherwise by id (stable: it changes only when a link does).
pub fn land_order(ts: &[&ThreadMeta]) -> Vec<String> {
    land_order_with(ts, |_| usize::MAX)
}

/// Like [`land_order`], breaking ties among unrelated threads by `priority(id)` (ascending) then
/// `id`, while strictly keeping every prerequisite before the threads held on it.
pub fn land_order_with(ts: &[&ThreadMeta], priority: impl Fn(&str) -> usize) -> Vec<String> {
    let mut ids: Vec<&str> = ts.iter().map(|t| t.id.as_str()).collect();
    ids.sort_unstable_by(|a, b| priority(a).cmp(&priority(b)).then_with(|| a.cmp(b)));
    let pre = |id: &str| -> Vec<String> { ts.iter().find(|t| t.id == id).map(|t| t.after.iter().map(|l| l.on.clone()).filter(|on| on != id && ids.contains(&on.as_str())).collect()).unwrap_or_default() };
    let mut out: Vec<String> = Vec::new();
    fn visit(id: &str, ids: &[&str], pre: &dyn Fn(&str) -> Vec<String>, out: &mut Vec<String>) {
        if out.iter().any(|o| o == id) {
            return;
        }
        out.push(id.to_owned());
        for d in ids {
            let p = pre(d);
            if p.iter().any(|x| x == id) && p.iter().all(|x| out.contains(x)) {
                visit(d, ids, pre, out);
            }
        }
    }
    for id in &ids {
        if pre(id).is_empty() {
            visit(id, &ids, &pre, &mut out);
        }
    }
    // What is left is on a loop: by id.
    for id in &ids {
        visit(id, &ids, &pre, &mut out);
    }
    out
}

/// How deep a thread sits under its prerequisites among `ids` (0 for none), capped at 2: the
/// nearest prerequisite shown decides.
pub fn depth(t: &ThreadMeta, ts: &[&ThreadMeta]) -> usize {
    let mut d = 0;
    let mut at = t;
    while d < 2 {
        let Some(p) = at.after.iter().find_map(|l| ts.iter().find(|x| x.id == l.on && x.id != at.id)) else { break };
        d += 1;
        at = p;
    }
    d
}

/// What declaring "`from` lands after `on`" does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkCheck {
    /// Add the link to this thread id.
    Add(String),
    /// The thread already landed: no link, only a receipt.
    Landed(String),
}

/// Check a new link: `on` is an id or an exact title (ignoring case) of one thread. Refusals are
/// sentences for the Coordinator, the thread or a disabled picker row.
pub fn check_link(all: &[ThreadMeta], from: &str, on: &str) -> Result<LinkCheck, String> {
    let key = on.trim();
    let p = all.iter().find(|t| t.id == key).or_else(|| {
        let m: Vec<&ThreadMeta> = all.iter().filter(|t| t.title.trim().eq_ignore_ascii_case(key)).collect();
        (m.len() == 1).then(|| m[0])
    });
    let Some(p) = p else { return Err("no thread in this project has that id or title".into()) };
    if p.id == from {
        return Err("a thread cannot land after itself".into());
    }
    if p.kind() != ThreadKind::Code {
        return Err("After needs a code thread".into());
    }
    if landed(p) {
        return Ok(LinkCheck::Landed(p.id.clone()));
    }
    if p.state.kind() == StateKind::Resolved {
        return Err(format!("{} is closed without landing", p.title));
    }
    if let Some(cycle) = path(all, &p.id, from) {
        let title = |id: &str| all.iter().find(|t| t.id == id).map_or_else(|| id.to_owned(), |t| t.title.clone());
        let mut names = vec![title(from)];
        names.extend(cycle.iter().map(|id| title(id)));
        return Err(format!("that would make a loop: {}", names.join(" → ")));
    }
    Ok(LinkCheck::Add(p.id.clone()))
}

// ---- PR stacks ------------------------------------------------------------------------------

/// Where a thread sits in an active [`AfterLink`] stack (`1`-based `index` of `total`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct StackPosition {
    /// 1-based layer number (`1` = root / lands first).
    pub index: usize,
    /// Total threads in this stack (`>= 2`).
    pub total: usize,
    /// Root thread id (layer `1/N`).
    pub root_id: String,
    /// Ordered thread ids from root (`1/N`) to tip (`N/N`).
    pub chain_ids: Vec<String>,
}

/// Readiness summary across an [`AfterLink`] stack (pure, zero network calls).
/// Strictly preserves per-PR human Sign-at-Land: never recommends unattended multi-PR merge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackVerdict {
    pub ready_count: usize,
    pub total: usize,
    pub next_to_land: Option<String>,
    pub blocker: Option<String>,
    pub tone: Tone,
}

/// Derive a thread's position in its active [`AfterLink`] stack (`1/N..N/N`).
/// Cycle-safe against [`Hold::Loop`] and returns `None` when not in a stack of `>= 2` threads.
pub fn stack_info(t: &ThreadMeta, all: &[ThreadMeta]) -> Option<StackPosition> {
    if t.state.kind() == StateKind::Resolved || landed(t) || path(all, &t.id, &t.id).is_some() {
        return None;
    }
    // Walk down to the root prerequisite (prefer `LinkSource::Base`, then deterministic by id).
    let mut down = vec![t.id.clone()];
    let mut seen: std::collections::HashSet<String> = down.iter().cloned().collect();
    let mut cur = t;
    while let Some(next_id) = {
        let mut links: Vec<&AfterLink> = live_links(cur, all).collect();
        links.sort_by(|a, b| (a.source != crate::model::LinkSource::Base).cmp(&(b.source != crate::model::LinkSource::Base)).then(a.on.cmp(&b.on)));
        links.into_iter().map(|l| l.on.clone()).find(|id| !seen.contains(id))
    } {
        let Some(p) = all.iter().find(|x| x.id == next_id) else { break };
        if p.state.kind() == StateKind::Resolved || landed(p) || path(all, &p.id, &p.id).is_some() {
            break;
        }
        seen.insert(next_id.clone());
        down.push(next_id);
        cur = p;
    }
    down.reverse();

    // Walk up along the longest cycle-safe dependent chain from `t` (tie-break by Base then id).
    fn longest_up(id: &str, all: &[ThreadMeta], seen: &mut std::collections::HashSet<String>) -> Vec<String> {
        let mut kids: Vec<(bool, String)> = all
            .iter()
            .filter(|d| d.state.kind() != StateKind::Resolved && !landed(d) && !seen.contains(&d.id) && path(all, &d.id, &d.id).is_none())
            .filter_map(|d| {
                let l = live_links(d, all).find(|l| l.on == id)?;
                Some((l.source != crate::model::LinkSource::Base, d.id.clone()))
            })
            .collect();
        kids.sort();
        let mut best: Vec<String> = Vec::new();
        for (_, kid) in kids {
            seen.insert(kid.clone());
            let mut tail = vec![kid.clone()];
            tail.extend(longest_up(&kid, all, seen));
            seen.remove(&kid);
            if tail.len() > best.len() {
                best = tail;
            }
        }
        best
    }

    let up = longest_up(&t.id, all, &mut seen);
    let mut chain_ids = down;
    chain_ids.extend(up);
    if chain_ids.len() < 2 {
        return None;
    }
    let index = chain_ids.iter().position(|id| id == &t.id)? + 1;
    let total = chain_ids.len();
    let root_id = chain_ids[0].clone();
    Some(StackPosition { index, total, root_id, chain_ids })
}

/// Own-layer blocker text for a stack member (ignoring stack `After` holds so each layer's own
/// safeguards, git state, and PR readiness are evaluated independently).
fn layer_blocker(t: &ThreadMeta, checks: &[Check]) -> Option<String> {
    match t.state {
        ThreadState::Working | ThreadState::Queued { .. } => return Some("still working".into()),
        ThreadState::Failed { .. } => return Some("failed".into()),
        ThreadState::Stopped { .. } => return Some("stopped".into()),
        ThreadState::WaitingOnYou(Wait::MergeConflict { .. }) => return Some("merge conflict".into()),
        ThreadState::WaitingOnYou(_) => return Some("waiting on you".into()),
        ThreadState::Idle { .. } if !t.pr.as_ref().is_some_and(PullRequest::is_live) && t.git.ahead == 0 => {
            return Some("no commits".into());
        }
        ThreadState::Idle { .. } | ThreadState::ReadyForReview { .. } | ThreadState::Landing | ThreadState::Resolved { .. } => {}
    }
    let f = facts(Inputs::of(t, checks, 0));
    if let Some(b) = f.iter().find(|x| x.tone == Tone::Blocks) {
        return Some(b.text.clone());
    }
    if let Some(pr) = t.pr.as_ref().filter(|p| p.is_live()) {
        if pr.state == PrState::Draft {
            return Some(format!("PR #{} is draft", pr.number));
        }
        if let Some(ci) = f.iter().find(|x| x.kind == Kind::Review && x.text.starts_with("CI failing")) {
            return Some(ci.text.clone());
        }
    }
    None
}

/// Pure stack readiness verdict across all layers of `pos`. Reports the exact lowest blocked layer
/// or directs the user to land the root first and sign each PR at Land (never auto-merges stacks).
pub fn stack_verdict(pos: &StackPosition, all: &[ThreadMeta], checks: &dyn Fn(&str) -> Vec<Check>) -> StackVerdict {
    let total = pos.chain_ids.len();
    let mut ready_count = 0usize;
    let mut next_to_land: Option<String> = None;
    let mut lowest_blocker: Option<(usize, String)> = None;
    let mut lower_or_self_blocker: Option<(usize, String)> = None;
    for (i, id) in pos.chain_ids.iter().enumerate() {
        let layer_num = i + 1;
        let Some(t) = all.iter().find(|x| x.id == *id) else { continue };
        if !landed(t) && next_to_land.is_none() {
            next_to_land = Some(id.clone());
        }
        let c = checks(id);
        match layer_blocker(t, &c) {
            None => ready_count += 1,
            Some(why) => {
                if lowest_blocker.is_none() {
                    lowest_blocker = Some((layer_num, why.clone()));
                }
                if layer_num <= pos.index && lower_or_self_blocker.is_none() {
                    lower_or_self_blocker = Some((layer_num, why));
                }
            }
        }
    }
    let prefix = format!("Stack {}/{}", pos.index, total);
    let (blocker, tone) = if let Some((k, why)) = lower_or_self_blocker {
        (Some(format!("{prefix} · Blocked at {k}/{total}: {why}")), Tone::Blocks)
    } else if pos.index > 1 {
        let root_title = next_to_land
            .as_deref()
            .and_then(|id| all.iter().find(|x| x.id == id))
            .map_or_else(|| pos.root_id.clone(), |t| t.title.clone());
        (Some(format!("{prefix} · Land {root_title} first · Sign each PR at Land")), Tone::Blocks)
    } else if let Some((k, why)) = lowest_blocker {
        (Some(format!("{prefix} · Ready to land · {k}/{total} blocked: {why}")), Tone::Warn)
    } else {
        (Some(format!("{prefix} · All {total} layers ready · Sign each PR at Land")), Tone::Plain)
    };
    StackVerdict { ready_count, total, next_to_land, blocker, tone }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Workspace;

    fn check(id: u64, done: bool) -> Check {
        {
        let mut c = Check::new(id, format!("c{id}"), crate::checks::Origin::User, 0);
        c.set_done(done);
        c
    }
    }

    fn pr(state: PrState, review: Option<&str>) -> PullRequest {
        PullRequest { comments: Vec::new(), number: 131, url: String::new(), state, review: review.map(str::to_owned), head: None, checked: 0, mergeable: None, base_ref: None, head_ref: None, failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0 }
    }

    fn inputs<'a>(git: &'a GitFacts, pr: Option<&'a PullRequest>, checks: &'a [Check], skipped: &'a [String]) -> Inputs<'a> {
        Inputs { git, pr, checks, skipped, open_comments: 0, conflict: Conflict::None, holds: &[], unblocks: &[], no_reply: &[] }
    }

    #[test]
    fn a_clean_branch_says_its_pr_review_commits_and_safeguards_in_order() {
        let git = GitFacts { ahead: 2, head: Some("aaa1111".into()), ..GitFacts::default() };
        let p = pr(PrState::Open, Some("Approved"));
        let checks = [check(1, true), check(2, true)];
        let f = facts(inputs(&git, Some(&p), &checks, &[]));
        assert_eq!(line(&f), "PR #131 · Approved · 2 commits · safeguards 2 of 2 verified");
        assert!(!blocked(&f));
        assert_eq!(f.iter().find(|f| f.kind == Kind::Safeguards).map(|f| f.tone), Some(Tone::Plain));
    }

    #[test]
    fn blocking_facts_come_first_and_skipped_tests_never_block() {
        let git = GitFacts { ahead: 2, dirty: true, ..GitFacts::default() };
        let checks = [check(1, false), check(2, false), check(3, true)];
        let skipped = ["total.test.ts: 12".to_owned()];
        let mut i = inputs(&git, None, &checks, &skipped);
        i.open_comments = 2;
        i.conflict = Conflict::LocalMerge;
        let f = facts(i);
        assert_eq!(line(&f), "merge conflict · uncommitted changes · 2 safeguards unverified · never pushed · 2 commits · 1 skipped test · 2 open comments");
        assert!(blocked(&f));
        assert_eq!(f.iter().find(|f| f.kind == Kind::SkippedTests).map(|f| f.tone), Some(Tone::Warn));
        assert_eq!(f.iter().find(|f| f.kind == Kind::Safeguards).map(|f| f.tone), Some(Tone::Blocks));
    }

    #[test]
    fn safeguards_emit_stale_failed_and_needs_you_with_needs_you_first() {
        use crate::checks::{Evidence, Origin, Seen};
        let verified_at = |id: u64, head: &str| Check {
            status: Status::Verified,
            evidence: Some(Evidence { text: "cargo test: ok. 9 passed".into(), turn: 1, head: Some(head.into()), seen: Seen::Ran, ..Evidence::default() }),
            ..Check::new(id, format!("c{id}"), Origin::Agent, 0)
        };
        let needs_you = |id: u64| Check {
            status: Status::NeedsYou,
            evidence: Some(Evidence { text: "Needs a run on a real device".into(), turn: 1, head: Some("aaa1111".into()), seen: Seen::NotACommand, ..Evidence::default() }),
            ..Check::new(id, format!("c{id}"), Origin::Agent, 0)
        };
        let failed = |id: u64| Check {
            status: Status::Failed,
            evidence: Some(Evidence { text: "Test failed on line 42".into(), turn: 1, head: Some("aaa1111".into()), seen: Seen::Ran, ..Evidence::default() }),
            ..Check::new(id, format!("c{id}"), Origin::Agent, 0)
        };

        // Verified at the current head: settled, plain tone.
        let git_same = GitFacts { ahead: 1, head: Some("aaa1111".into()), ..GitFacts::default() };
        let f = facts(inputs(&git_same, None, &[verified_at(1, "aaa1111"), check(2, true)], &[]));
        assert_eq!(line(&f), "never pushed · 1 commit · safeguards 2 of 2 verified");
        assert!(!blocked(&f));

        // Branch moved to bbb2222: verified check is stale and blocks.
        let git_moved = GitFacts { ahead: 2, head: Some("bbb2222".into()), ..GitFacts::default() };
        let f = facts(inputs(&git_moved, None, &[verified_at(1, "aaa1111")], &[]));
        assert_eq!(line(&f), "1 safeguard stale · never pushed · 2 commits");
        assert!(blocked(&f));
        assert_eq!(f[0], Fact { kind: Kind::Safeguards, tone: Tone::Blocks, text: "1 safeguard stale".into() });

        // Mix of Open, Stale, Failed and NeedsYou: NeedsYou sorts first among safeguards, all block.
        let mix = [check(1, false), verified_at(2, "aaa1111"), failed(3), needs_you(4)];
        let f = facts(inputs(&git_moved, None, &mix, &[]));
        assert_eq!(line(&f), "1 safeguard needs you · 1 safeguard failed · 1 safeguard stale · 1 safeguard unverified · never pushed · 2 commits");
        assert!(blocked(&f));
        assert!(f.iter().filter(|x| x.kind == Kind::Safeguards).all(|x| x.tone == Tone::Blocks));

        // Plural grammar: "2 safeguards need you".
        let two_ny = [needs_you(1), needs_you(2)];
        let f = facts(inputs(&git_same, None, &two_ny, &[]));
        assert_eq!(line(&f), "2 safeguards need you · never pushed · 1 commit");
    }

    #[test]
    fn changes_requested_blocks_and_a_draft_says_so() {
        let git = GitFacts { ahead: 1, ..GitFacts::default() };
        let p = pr(PrState::Draft, Some("Changes requested"));
        let f = facts(inputs(&git, Some(&p), &[], &[]));
        assert_eq!(line(&f), "Changes requested · PR #131 draft · 1 commit");
    }

    #[test]
    fn it_never_names_ci_local_checks_or_a_bare_checks() {
        let git = GitFacts { ahead: 3, dirty: true, ..GitFacts::default() };
        let p = pr(PrState::Open, Some("Review required"));
        let checks = [check(1, false)];
        let skipped = ["a: 1".to_owned(), "b: 2".to_owned()];
        let mut i = inputs(&git, Some(&p), &checks, &skipped);
        i.open_comments = 1;
        let said = line(&facts(i));
        assert!(!said.contains("CI") && !said.contains("Local checks") && !said.contains("checks"), "{said}");
    }

    #[test]
    fn the_board_takes_ready_work_and_idle_open_prs_never_turns_in_flight() {
        let mut t: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id": "t-0001", "title": "x", "state": "ready_for_review", "provider": "pi", "native_session_id": "",
            "model": "", "effort": "", "kind": "code", "cwd": "", "origin": "user", "created": 0, "updated": 0
        }))
        .unwrap();
        assert!(!on_board(&t), "ready with nothing to land");
        t.git.ahead = 1;
        assert!(on_board(&t));
        t.state = ThreadState::Working;
        assert!(!on_board(&t), "a turn in flight wins");
        t.state = ThreadState::from(StateKind::Idle);
        assert!(!on_board(&t));
        t.pr = Some(pr(PrState::Open, None));
        assert!(on_board(&t), "idle with an open PR");
        t.state = ThreadState::from(StateKind::ReadyForReview);
        t.git.landed = true;
        assert!(!on_board(&t), "landed elsewhere");
    }

    // ---- holds ----

    fn code(id: &str, title: &str) -> ThreadMeta {
        let mut t: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id": id, "title": title, "state": "ready_for_review", "provider": "pi", "native_session_id": "",
            "model": "", "effort": "", "kind": "code", "cwd": "", "origin": "user", "created": 0, "updated": 0
        }))
        .unwrap();
        t.git.ahead = 1;
        t.workspace = Workspace::Worktree { repo: "api".into(), branch: format!("loom/p/{id}"), base: "main".into(), base_oid: None };
        t
    }

    fn link(t: &mut ThreadMeta, on: &ThreadMeta) {
        t.after.push(AfterLink { on: on.id.clone(), title: on.title.clone(), branch: on.branch().map(str::to_owned), source: crate::model::LinkSource::User, added: 0 });
    }

    #[test]
    fn holds_reports_a_loop_for_exactly_the_threads_on_one() {
        // Random link graphs: skipping the search for threads without links never hides a loop.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        let (mut loops, mut unlinked) = (0, 0);
        for _ in 0..400 {
            let n = 2 + next(7);
            let plain: Vec<ThreadMeta> = (0..n).map(|i| code(&format!("t-{i:04}"), &format!("Thread {i}"))).collect();
            let mut all = plain.clone();
            for _ in 0..next(n + 3) {
                let (from, on) = (next(n), next(n));
                link(&mut all[from], &plain[on]);
            }
            if next(3) == 0 {
                let i = next(n);
                all[i].state = ThreadState::from(StateKind::Resolved);
            }
            for t in &all {
                let on_loop = path(&all, &t.id, &t.id).is_some();
                assert_eq!(matches!(holds(t, &all).as_slice(), [Hold::Loop { .. }]), on_loop, "{} in {all:?}", t.id);
                loops += usize::from(on_loop);
                unlinked += usize::from(t.after.is_empty());
            }
        }
        assert!(loops > 50 && unlinked > 50, "both cases are covered: {loops} on a loop, {unlinked} without links");
    }

    #[test]
    fn a_link_that_would_make_a_loop_is_refused_with_the_titles() {
        let a = code("t-0001", "Login form");
        let mut b = code("t-0002", "Search bar");
        link(&mut b, &a);
        let mut c = code("t-0003", "Results page");
        link(&mut c, &b);
        let all = vec![a.clone(), b.clone(), c.clone()];
        assert_eq!(check_link(&all, "t-0001", "t-0003"), Err("that would make a loop: Login form → Results page → Search bar → Login form".into()));
        assert_eq!(check_link(&all, "t-0001", "t-0001"), Err("a thread cannot land after itself".into()));
        assert_eq!(check_link(&all, "t-0001", "nope"), Err("no thread in this project has that id or title".into()));
        assert_eq!(check_link(&all, "t-0003", "login FORM"), Ok(LinkCheck::Add("t-0001".into())), "an exact title, ignoring case");
        let mut r = code("t-0004", "Notes");
        r.workspace = Workspace::Research;
        let mut all2 = all.clone();
        all2.push(r);
        assert_eq!(check_link(&all2, "t-0001", "t-0004"), Err("After needs a code thread".into()));
        // A loop already on disk holds every member.
        let mut a2 = a.clone();
        link(&mut a2, &c);
        let looped = vec![a2.clone(), b, c];
        assert!(matches!(holds(&a2, &looped).as_slice(), [Hold::Loop { .. }]));
        assert!(holds(&a2, &looped)[0].needs_you());
    }

    #[test]
    fn a_three_chain_lands_prerequisite_first_and_indents_under_it() {
        // Ids run the other way, so only the links decide the order.
        let a = code("t-0009", "Schema");
        let mut b = code("t-0005", "API");
        link(&mut b, &a);
        let mut c = code("t-0001", "UI");
        link(&mut c, &b);
        let free = code("t-0003", "Docs");
        let ts = vec![&c, &free, &b, &a];
        assert_eq!(land_order(&ts), vec!["t-0003", "t-0009", "t-0005", "t-0001"]);
        assert_eq!((depth(&a, &ts), depth(&b, &ts), depth(&c, &ts)), (0, 1, 2));
        let all = vec![a.clone(), b.clone(), c.clone(), free.clone()];
        assert_eq!(holds(&c, &all), vec![Hold::After { on: "t-0005".into(), title: "API".into() }], "the nearest only");
        assert_eq!(unblocks(&a, &all), vec!["API".to_owned()]);
        assert!(unblocks(&free, &all).is_empty());
    }

    #[test]
    fn a_prerequisite_whose_pr_merged_on_github_satisfies_the_link() {
        let mut p = code("t-0001", "Login form");
        let mut d = code("t-0002", "Search bar");
        link(&mut d, &p);
        assert_eq!(holds(&d, &[p.clone(), d.clone()]).len(), 1);
        p.pr = Some(pr(PrState::Merged, None));
        assert!(!p.git.landed, "local main is stale: Loom never fetches");
        assert_eq!(link_state(&d, &d.after[0], &[p.clone(), d.clone()]), LinkState::Landed);
        assert!(holds(&d, &[p.clone(), d.clone()]).is_empty());
        assert_eq!(check_link(&[p, d], "t-0002", "t-0001"), Ok(LinkCheck::Landed("t-0001".into())));
    }

    #[test]
    fn a_gone_prerequisite_holds_only_a_stacked_branch() {
        let mut p = code("t-0001", "Login form");
        let mut stacked_d = code("t-0002", "Search bar");
        if let Workspace::Worktree { base, .. } = &mut stacked_d.workspace {
            *base = p.branch().unwrap().to_owned();
        }
        link(&mut stacked_d, &p);
        let mut plain_d = code("t-0003", "Footer");
        link(&mut plain_d, &p);
        p.state = ThreadState::from(StateKind::Resolved);
        let all = vec![p.clone(), stacked_d.clone(), plain_d.clone()];
        assert_eq!(holds(&stacked_d, &all), vec![Hold::AfterGone { on: "t-0001".into(), title: "Login form".into() }]);
        assert!(holds(&plain_d, &all).is_empty(), "closed without landing: the order no longer matters");
        assert_eq!(link_state(&plain_d, &plain_d.after[0], &all), LinkState::Dropped);
        assert_eq!(check_link(&all, "t-0003", "t-0001"), Err("Login form is closed without landing".into()));
        // Deleted: the link's own branch snapshot tells a stacked branch.
        let all = vec![stacked_d.clone(), plain_d.clone()];
        assert_eq!(holds(&stacked_d, &all), vec![Hold::AfterGone { on: "t-0001".into(), title: "Login form".into() }]);
        assert!(holds(&plain_d, &all).is_empty());
    }

    #[test]
    fn the_slot_table_row_by_row() {
        let p = code("t-0001", "Login form");
        let mut d = code("t-0002", "Search bar");
        link(&mut d, &p);
        let all = vec![p.clone(), d.clone()];
        // A turn in flight: no Ready to land row (In progress owns it).
        let mut working = d.clone();
        working.state = ThreadState::Working;
        assert_eq!(slot(&working, &holds(&working, &all)), Slot::None);
        // On the board with an After hold: held.
        assert_eq!(slot(&d, &holds(&d, &all)), Slot::Held);
        let f = facts(Inputs::of(&d, &[], 0).with_links(&holds(&d, &all), &[]));
        assert_eq!(line(&f), "After Login form · never pushed · 1 commit");
        assert!(blocked(&f));
        // AfterGone or a loop: held too.
        assert_eq!(slot(&d, &[Hold::AfterGone { on: "t-0001".into(), title: "Login form".into() }]), Slot::Held);
        assert_eq!(slot(&d, &[Hold::Loop { with: vec!["t-0001".into()] }]), Slot::Held);
        // Nothing holds it: ready; its prerequisite says what it unblocks.
        assert_eq!(slot(&p, &holds(&p, &all)), Slot::Ready);
        let un = unblocks(&p, &all);
        assert_eq!(line(&facts(Inputs::of(&p, &[], 0).with_links(&[], &un))), "unblocks Search bar · never pushed · 1 commit");
        // A merge conflict keeps its row (it used to drop off the board).
        let mut c = p.clone();
        c.state = ThreadState::WaitingOnYou(Wait::MergeConflict { paths: "src/a.rs".into() });
        assert_eq!(slot(&c, &[]), Slot::Ready);
        assert_eq!(line(&facts(Inputs::of(&c, &[], 0))), "merge conflict · never pushed · 1 commit");
        c.state = ThreadState::asked("which name?");
        assert_eq!(slot(&c, &[]), Slot::None, "a question waits in the queue");
        // A merge already running is never held.
        let mut landing = d.clone();
        landing.state = ThreadState::Landing;
        assert_eq!(slot(&landing, &holds(&landing, &all)), Slot::Ready);
    }

    // ---- waits ----

    fn wait(t: &mut ThreadMeta, on: &ThreadMeta) {
        t.waits.push(PeerWait { on: on.id.clone(), title: on.title.clone(), since: 100, on_turns: on.turns });
    }

    fn waiting(on: &str, title: &str, on_stopped: bool) -> Hold {
        Hold::Waiting { on: on.into(), title: title.into(), since: 100, on_stopped }
    }

    #[test]
    fn a_wait_puts_the_thread_in_progress_and_wins_over_an_after_link() {
        let p = code("t-0003", "Schema");
        let mut b = code("t-0002", "Search bar");
        b.state = ThreadState::Working;
        let mut a = code("t-0001", "Login form");
        wait(&mut a, &b);
        let all = vec![a.clone(), b.clone(), p.clone()];
        let h = holds(&a, &all);
        assert_eq!(h, vec![waiting("t-0002", "Search bar", false)]);
        assert_eq!(slot(&a, &h), Slot::InProgressWaiting);
        assert_eq!(waiting_words(&h).as_deref(), Some("Waiting on Search bar"));
        assert!(!h[0].needs_you(), "it waits on a thread, not on you");
        let f = facts(Inputs::of(&a, &[], 0).with_links(&h, &[]));
        assert_eq!((f[0].kind, f[0].text.as_str()), (Kind::Waiting, "Waiting on Search bar"));
        assert!(blocked(&f), "Merge waits for the answer");
        // Two waits plus an After: In progress, and the row names one peer and counts the rest.
        link(&mut a, &p);
        let mut c = code("t-0004", "Footer");
        c.state = ThreadState::from(StateKind::Queued);
        wait(&mut a, &c);
        let all = vec![a.clone(), b, p, c];
        let h = holds(&a, &all);
        assert_eq!(h.len(), 3);
        assert_eq!(slot(&a, &h), Slot::InProgressWaiting);
        assert_eq!(waiting_words(&h).as_deref(), Some("Waiting on Search bar and 1 more"));
        // A merge already running is never held.
        a.state = ThreadState::Landing;
        assert_eq!(slot(&a, &h), Slot::Ready);
    }

    #[test]
    fn waits_clear_on_reply_peer_turn_end_and_peer_delete() {
        let mut b = code("t-0002", "Search bar");
        b.state = ThreadState::Working;
        b.turns = 3;
        let mut a = code("t-0001", "Login form");
        wait(&mut a, &b);
        let w = a.waits[0].clone();

        // Reply: B's message reaches A and clears the wait at once.
        let mut replied = a.clone();
        assert_eq!(answered(&mut replied, "t-0002"), vec![w.clone()]);
        assert!(replied.waits.is_empty());
        assert!(answered(&mut replied, "t-0002").is_empty(), "nothing left to clear");
        assert_eq!(slot(&replied, &holds(&replied, &[replied.clone(), b.clone()])), Slot::Ready);

        // Peer turn end: holds while B is in its turn, queued, or still has the message.
        assert_eq!(wait_state(&w, &[b.clone()], false), WaitState::Holds, "B is in its turn");
        let mut ended = b.clone();
        ended.state = ThreadState::from(StateKind::ReadyForReview);
        assert_eq!(wait_state(&w, &[ended.clone()], false), WaitState::Holds, "a turn that began before the message does not count");
        ended.turns = 4;
        assert_eq!(wait_state(&w, &[ended.clone()], true), WaitState::Holds, "the message is still in B's outbox");
        assert_eq!(wait_state(&w, &[ended.clone()], false), WaitState::NoReply);
        let mut queued = ended.clone();
        queued.state = ThreadState::from(StateKind::Queued);
        assert_eq!(wait_state(&w, &[queued], false), WaitState::Holds);
        // The no-reply fact warns until A's next turn ends; it never holds Merge.
        let mut a2 = a.clone();
        a2.waits.clear();
        a2.no_reply = vec!["Search bar".into()];
        let f = facts(Inputs::of(&a2, &[], 0));
        assert_eq!(line(&f), "no reply from Search bar · never pushed · 1 commit");
        assert!(!blocked(&f));

        // A stopped peer keeps the wait, and only you can move it on.
        let mut stopped = b.clone();
        stopped.state = ThreadState::from(StateKind::Stopped);
        stopped.turns = 9;
        assert_eq!(wait_state(&w, &[stopped.clone()], false), WaitState::PeerStopped);
        let h = holds(&a, &[a.clone(), stopped]);
        assert_eq!(h, vec![waiting("t-0002", "Search bar", true)]);
        assert_eq!(h[0].words(), "Waiting on Search bar · it stopped");
        assert!(h[0].needs_you());
        assert_eq!(slot(&a, &h), Slot::InProgressWaiting, "still In progress, not Ready to land");

        // Peer delete: the wait is gone (the hub writes the receipt) and the title survives.
        assert_eq!(wait_state(&w, &[a.clone()], false), WaitState::Deleted);
        assert!(holds(&a, &[a.clone()]).is_empty());
        assert_eq!(slot(&a, &holds(&a, &[a.clone()])), Slot::Ready);
    }

    #[test]
    fn github_conflicting_blocks_and_a_local_merge_failure_wins() {
        let mut t = code("t-0001", "Login form");
        let mut p = pr(PrState::Open, None);
        p.mergeable = Some(Mergeable::Conflicting);
        t.pr = Some(p.clone());
        assert_eq!(Conflict::of(&t), Conflict::GitHub(131));
        assert_eq!(facts(Inputs::of(&t, &[], 0))[0].text, "conflicts on GitHub · PR #131");
        p.mergeable = Some(Mergeable::Unknown);
        t.pr = Some(p);
        assert_eq!(Conflict::of(&t), Conflict::None, "no fact for Unknown, right after a push");
        t.state = ThreadState::WaitingOnYou(Wait::MergeConflict { paths: "a.rs".into() });
        assert_eq!(Conflict::of(&t), Conflict::LocalMerge);
    }

    #[test]
    fn pr_failing_checks_and_unresolved_threads_warn_without_blocking_land() {
        let mut t = code("t-0001", "Auth flow");
        t.git.head = Some("head-1".into());
        let mut p = pr(PrState::Open, Some("Approved"));
        p.head = Some("head-1".into());
        p.failing_checks = vec!["clippy".into(), "gate".into()];
        p.unresolved_threads = 2;
        t.pr = Some(p.clone());
        let f = facts(Inputs::of(&t, &[], 0));
        assert!(!blocked(&f), "CI/thread attention warns without adding a hard Land gate");
        assert!(f.iter().any(|x| x.kind == Kind::Review && x.tone == Tone::Warn && x.text == "CI failing: clippy, gate"), "{f:?}");
        assert!(f.iter().any(|x| x.kind == Kind::Review && x.tone == Tone::Warn && x.text == "2 unresolved threads"), "{f:?}");

        // Stale CI failures from an older pushed PR head are omitted.
        p.head = Some("older-head".into());
        t.pr = Some(p);
        let f_stale = facts(Inputs::of(&t, &[], 0));
        assert!(!f_stale.iter().any(|x| x.text.starts_with("CI failing")), "{f_stale:?}");
    }

    #[test]
    fn stack_info_and_verdict_cover_three_layers_lowest_blocker_and_cycles() {
        let t1 = code("t-0001", "Auth schema");
        let mut t2 = code("t-0002", "Token issuer");
        link(&mut t2, &t1);
        let mut t3 = code("t-0003", "Login route");
        link(&mut t3, &t2);
        let all = vec![t1.clone(), t2.clone(), t3.clone()];

        let p1 = stack_info(&t1, &all).expect("root in stack");
        let p2 = stack_info(&t2, &all).expect("middle in stack");
        let p3 = stack_info(&t3, &all).expect("tip in stack");
        assert_eq!((p1.index, p1.total, p1.root_id.as_str()), (1, 3, "t-0001"));
        assert_eq!((p2.index, p2.total, p2.root_id.as_str()), (2, 3, "t-0001"));
        assert_eq!((p3.index, p3.total, p3.root_id.as_str()), (3, 3, "t-0001"));
        assert_eq!(p2.chain_ids, vec!["t-0001", "t-0002", "t-0003"]);

        // Standalone thread returns None.
        assert!(stack_info(&code("t-0009", "Solo"), &all).is_none());

        // When 1/3 has an unverified safeguard, 2/3 attributes the exact lowest blocker (1/3).
        let v2_blocked = stack_verdict(&p2, &all, &|id| if id == "t-0001" { vec![check(1, false)] } else { vec![] });
        assert_eq!(v2_blocked.ready_count, 2);
        assert_eq!(v2_blocked.total, 3);
        assert_eq!(v2_blocked.tone, Tone::Blocks);
        assert_eq!(v2_blocked.next_to_land.as_deref(), Some("t-0001"));
        assert!(v2_blocked.blocker.as_deref().is_some_and(|b| b.contains("Blocked at 1/3") && b.contains("1 safeguard unverified")), "{v2_blocked:?}");

        // When all layers are clear, 2/3 still blocks with human Sign-at-Land reminder and 1/3 is Plain.
        let v2_clear = stack_verdict(&p2, &all, &|_| vec![]);
        assert_eq!(v2_clear.ready_count, 3);
        assert_eq!(v2_clear.tone, Tone::Blocks);
        assert!(v2_clear.blocker.as_deref().is_some_and(|b| b.contains("Land Auth schema first") && b.contains("Sign each PR at Land")), "{v2_clear:?}");

        let v1_clear = stack_verdict(&p1, &all, &|_| vec![]);
        assert_eq!(v1_clear.tone, Tone::Plain);
        assert!(v1_clear.blocker.as_deref().is_some_and(|b| b.contains("All 3 layers ready") && b.contains("Sign each PR at Land")), "{v1_clear:?}");

        // Cycle safety: Hold::Loop returns None without looping.
        let mut cyc1 = code("t-0010", "A");
        let mut cyc2 = code("t-0011", "B");
        link(&mut cyc1, &cyc2);
        link(&mut cyc2, &cyc1);
        let cyc = vec![cyc1.clone(), cyc2];
        assert!(stack_info(&cyc1, &cyc).is_none());
    }
}
