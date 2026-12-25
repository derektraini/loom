//! Unified pure cross-project urgency selector.
//!
//! Single source of truth for:
//! - macOS Dock badge (`crate::bridge` / `crate::strip`),
//! - Right Rail `All · N` scope badge and live `All` triage view (`crate::view::queue`),
//! - Cross-project `⌘]` / `⌥⌘]` (`jump_needs_you`) and `⌘K` "Needs you across projects"
//!   pinned group (`crate::view::palette`).

use crate::state::{ProjectView, UiState};
use loom_core::model::{DisplayState, ThreadMeta, ThreadState, Wait};
use loom_core::readiness::{self, Slot};
use std::cmp::Reverse;
use std::collections::HashSet;

/// Actionable urgency tier for an item that counts toward the Dock badge and `All · N`.
///
/// Ordered most urgent first: direct asks and failures precede stalled active threads, unrouted
/// messages, and `Needs you` safeguards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UrgentKind {
    /// Tool permission request (`Wait::Permission`).
    Permission,
    /// Question, decision-gated research thread, or merge conflict (`DisplayState::WaitingOnYou`).
    Waiting,
    /// Usage-limit park that Loom does not resume automatically (`ParkedOnLimit { manual: true }`).
    ManualPark,
    /// Auto-pilot circuit-breaker trip or human escalation (`autopilot_needs_human`).
    AutopilotEscalated,
    /// Failed turn (`DisplayState::Failed`; excludes auto-retrying transient errors).
    Failed,
    /// Active thread flagged stalled by the Hub watchdog (`v.stalls`).
    Stalled,
    /// Coordinator message awaiting a routing choice (`RouteChoice { route: None }` / `flags.unrouted`).
    UnroutedMessage,
    /// Coordinator-suggested gated remote op (`land`, `merge_pr`, `push`, `sync_base`) awaiting approval.
    PendingRemoteOp,
    /// Pending cross-project Coordinator query awaiting user approval (Card B).
    PendingProjectQuery,
    /// Non-landed `ReadyForReview` or `Idle` thread with at least one `Status::NeedsYou` safeguard.
    NeedsYouSafeguard,
}

impl UrgentKind {
    /// Semantic `DisplayState` for `theme::state_color` (strictly Five Inks Rule: amber or red).
    pub fn display_state(self) -> DisplayState {
        match self {
            UrgentKind::Failed => DisplayState::Failed,
            UrgentKind::Permission
            | UrgentKind::Waiting
            | UrgentKind::ManualPark
            | UrgentKind::AutopilotEscalated
            | UrgentKind::Stalled
            | UrgentKind::UnroutedMessage
            | UrgentKind::PendingRemoteOp
            | UrgentKind::PendingProjectQuery
            | UrgentKind::NeedsYouSafeguard => DisplayState::WaitingOnYou,
        }
    }

    /// Concise status label for `⌘K` pills and accessibility text.
    pub fn label(self) -> &'static str {
        match self {
            UrgentKind::Permission => "Permission",
            UrgentKind::Waiting => "Waiting on you",
            UrgentKind::ManualPark => "Parked on limit",
            UrgentKind::AutopilotEscalated => "Auto-pilot paused",
            UrgentKind::Failed => "Failed",
            UrgentKind::Stalled => "Stalled",
            UrgentKind::UnroutedMessage => "Route message",
            UrgentKind::PendingRemoteOp => "Approve action",
            UrgentKind::PendingProjectQuery => "Approve message",
            UrgentKind::NeedsYouSafeguard => "Safeguard",
        }
    }
}

/// One live urgent item across all projects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrgentItem {
    pub slug: String,
    pub project_name: String,
    /// Thread id for thread-scoped items, or `None` for project-level `UnroutedMessage`.
    pub tid: Option<String>,
    /// Stable cross-project identity (`"{slug}:{tid}"` or `"{slug}:unrouted:{idx}"`).
    pub key: String,
    /// Thread title (never raw `t-NNNN` id) or plain Coordinator ask title.
    pub title: String,
    pub kind: UrgentKind,
    pub updated: i64,
    /// Number of `Status::NeedsYou` safeguards on this thread (non-zero for `NeedsYouSafeguard`).
    pub safeguard_count: usize,
}

/// One live Ready-to-land (or branchless Ready-for-review) thread across all projects that is not
/// already counted in [`CrossProjectTriage::urgent`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadyItem {
    pub slug: String,
    pub project_name: String,
    pub tid: String,
    /// Stable cross-project identity (`"{slug}:{tid}"`).
    pub key: String,
    pub title: String,
    pub updated: i64,
    /// `true` for branch threads in `Slot::Ready | Slot::Held`; `false` for branchless research.
    pub landable: bool,
}

/// One keyboard jump target for `⌘]` / `⌥⌘]` (`jump_needs_you`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JumpTarget {
    Thread { slug: String, tid: String },
    Coordinator { slug: String },
}

impl JumpTarget {
    pub fn slug(&self) -> &str {
        match self {
            JumpTarget::Thread { slug, .. } | JumpTarget::Coordinator { slug } => slug,
        }
    }
}

/// Result of the single pure cross-project urgency selector.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CrossProjectTriage {
    /// Actionable blockers/asks across all projects. `urgent.len()` is the exact count shared by
    /// `All · N` and the macOS Dock badge.
    pub urgent: Vec<UrgentItem>,
    /// Live Ready to land / Ready for review threads across all projects, kept in their own
    /// Ready Green section inside `All` mode.
    pub ready: Vec<ReadyItem>,
}

impl CrossProjectTriage {
    /// Canonical urgent count shared by `All · N`, `strip::Model::waiting`, and the macOS Dock badge.
    pub fn urgent_count(&self) -> usize {
        self.urgent.len()
    }

    /// Ordered cross-project jump targets for `⌘]` / `⌥⌘]`: cycles remaining items in the open
    /// project first (urgent, then ready), then steps forward through the project ring without
    /// bouncing so repeated `⌘]` visits every waiting project and `⌥⌘]` is its exact inverse.
    pub fn jump_targets(&self, s: &UiState) -> Vec<JumpTarget> {
        let ring = project_ring(s);
        let mut out = Vec::with_capacity(self.urgent.len() + self.ready.len());
        let mut seen_coord: HashSet<&str> = HashSet::new();
        for slug in ring {
            for u in self.urgent.iter().filter(|u| u.slug == slug) {
                match &u.tid {
                    Some(tid) => out.push(JumpTarget::Thread { slug: u.slug.clone(), tid: tid.clone() }),
                    None if seen_coord.insert(u.slug.as_str()) => out.push(JumpTarget::Coordinator { slug: u.slug.clone() }),
                    None => {}
                }
            }
            for r in self.ready.iter().filter(|r| r.slug == slug) {
                out.push(JumpTarget::Thread { slug: r.slug.clone(), tid: r.tid.clone() });
            }
        }
        out
    }

    /// Thread-only jump targets inside `slug` (used by `⇧⌘D` Review shortcut and legacy callers).
    pub fn project_thread_ids(&self, slug: &str) -> Vec<String> {
        self.urgent
            .iter()
            .filter(|u| u.slug == slug)
            .filter_map(|u| u.tid.clone())
            .chain(self.ready.iter().filter(|r| r.slug == slug).map(|r| r.tid.clone()))
            .collect()
    }

    /// Strip-friendly noun phrase for one urgent item (`"permission in Fix tests"`).
    pub fn strip_phrase(s: &UiState, item: &UrgentItem) -> String {
        let thread = item.tid.as_deref().and_then(|tid| s.views.get(&item.slug)?.threads.iter().find(|t| t.id == tid));
        match item.kind {
            UrgentKind::Permission => format!("permission in {}", item.title),
            UrgentKind::Waiting => {
                let noun = thread.map_or("question", waiting_noun);
                format!("{noun} in {}", item.title)
            }
            UrgentKind::ManualPark => format!("usage limit in {} (resume it manually)", item.title),
            UrgentKind::AutopilotEscalated => format!("Auto-pilot paused in {}", item.title),
            UrgentKind::Failed => format!("failure in {}", item.title),
            UrgentKind::Stalled => format!("stalled in {}", item.title),
            UrgentKind::UnroutedMessage => "a routing choice in the conversation".to_owned(),
            UrgentKind::PendingRemoteOp => format!("approval for {}", item.title),
            UrgentKind::PendingProjectQuery => format!("approval to {}", item.title.to_ascii_lowercase()),
            UrgentKind::NeedsYouSafeguard => format!("safeguard in {}", item.title),
        }
    }
}

/// Rotate `s.projects` so `s.current` is first, preserving project list order around the ring.
fn project_ring(s: &UiState) -> Vec<&str> {
    let slugs: Vec<&str> = s.projects.iter().map(|p| p.slug.as_str()).collect();
    if slugs.is_empty() {
        return slugs;
    }
    let start = s.current.as_deref().and_then(|cur| slugs.iter().position(|sl| *sl == cur)).unwrap_or(0);
    slugs[start..].iter().chain(&slugs[..start]).copied().collect()
}

fn waiting_noun(t: &ThreadMeta) -> &'static str {
    if matches!(&t.state, ThreadState::WaitingOnYou(Wait::MergeConflict { .. })) {
        "merge conflict"
    } else if t.reason().starts_with("Error") {
        "error"
    } else {
        "question"
    }
}

/// Entries the hub flagged with the project list that the loaded conversation does not hold yet.
fn unloaded<'a>(v: &'a ProjectView, flagged: &'a [u64]) -> impl Iterator<Item = u64> + 'a {
    flagged.iter().copied().filter(|n| !v.conv.iter().any(|e| e.n == *n))
}

/// Coordinator cards that hold work until the user acts: a message the coordinator could not route.
pub fn unrouted_messages(v: &ProjectView) -> usize {
    v.conv.iter().filter(|e| e.body.is_unrouted()).count() + unloaded(v, &v.flags.unrouted).count()
}

/// Live outgoing cross-project Coordinator queries awaiting user approval.
pub fn pending_project_queries(v: &ProjectView) -> Vec<(usize, &loom_core::model::ProjectQueryRecord)> {
    v.project_queries.iter().enumerate().rev().filter(|(_, q)| q.direction == loom_core::model::ProjectQueryDirection::Outgoing && q.status == loom_core::model::ProjectQueryStatus::Pending).collect()
}

/// Live Coordinator-suggested remote ops (`land`, `merge_pr`, `push`, `sync_base`) awaiting approval.
pub fn pending_remote_ops(v: &ProjectView) -> Vec<(usize, &loom_core::remote::RemoteOpRecord)> {
    v.remote_ops.iter().enumerate().rev().filter(|(_, op)| {
        (op.is_due_suggested_land() || (op.suggested && op.can_approve())) && op.thread.as_deref().is_none_or(|tid| {
            v.threads.iter().find(|t| t.id == tid).is_some_and(|t| {
                t.state.kind() != loom_core::model::StateKind::Resolved && !t.git.landed
                    && !t.pr.as_ref().is_some_and(|p| matches!(p.state, loom_core::pr::PrState::Merged | loom_core::pr::PrState::Closed))
            })
        })
    }).collect()
}

pub fn remote_op_detail(op: &loom_core::remote::RemoteOpRecord) -> String {
    let target = op.thread_title.as_deref().unwrap_or(&op.repo);
    match op.op {
        loom_core::remote::RemoteOpKind::Land => format!("land {target}"),
        loom_core::remote::RemoteOpKind::MergePr => format!("merge {target}"),
        loom_core::remote::RemoteOpKind::Push => format!("push {target}"),
        loom_core::remote::RemoteOpKind::SyncBase => format!("sync {}", op.base),
    }
}

pub fn remote_op_heading(op: &loom_core::remote::RemoteOpRecord) -> String {
    let target = op.thread_title.as_deref().unwrap_or(&op.repo);
    match op.op {
        loom_core::remote::RemoteOpKind::Land => format!("Land · {target}"),
        loom_core::remote::RemoteOpKind::MergePr => op.pr.as_ref().map_or_else(|| format!("Merge PR · {target}"), |pr| format!("Merge PR #{} · {target}", pr.number)),
        loom_core::remote::RemoteOpKind::Push if op.sign_and_ready => format!("Sign & push PR · {target}"),
        loom_core::remote::RemoteOpKind::Push => format!("Push · {target}"),
        loom_core::remote::RemoteOpKind::SyncBase => format!("Sync {} · {}", op.base, op.repo),
    }
}

/// Safeguards on a thread that reported done (`ReadyForReview` or `Idle`, not yet landed) which
/// the agent explicitly marked `Needs you`. Only these count as urgent: `Open` and `Stale` belong
/// to the agent.
pub fn needs_you_safeguards(v: &ProjectView, t: &ThreadMeta) -> usize {
    if t.git.landed || !matches!(t.state, ThreadState::ReadyForReview { .. } | ThreadState::Idle { .. }) {
        return 0;
    }
    v.checks
        .get(&t.id)
        .map_or(0, |list| list.iter().filter(|c| c.status == loom_core::checks::Status::NeedsYou).count())
}

/// Live `Needs you` safeguard count overlaying optimistic in-flight ticks from `UiState::board.ticks`
/// so confirming a safeguard in `All` mode self-clears immediately.
pub fn needs_you_safeguards_live(s: &UiState, slug: &str, t: &ThreadMeta) -> usize {
    if t.git.landed || !matches!(t.state, ThreadState::ReadyForReview { .. } | ThreadState::Idle { .. }) {
        return 0;
    }
    crate::view::board::checks_shown_in(s, slug, &t.id)
        .iter()
        .filter(|c| c.status == loom_core::checks::Status::NeedsYou)
        .count()
}

fn held_off(v: &ProjectView, t: &ThreadMeta) -> bool {
    let holds = readiness::holds(t, &v.threads);
    !holds.is_empty() && holds.iter().all(|h| !h.needs_you())
}

fn push_urgent(urgent: &mut Vec<UrgentItem>, p: &loom_core::model::Project, t: &ThreadMeta, kind: UrgentKind, updated: i64, safeguard_count: usize) {
    urgent.push(UrgentItem {
        slug: p.slug.clone(),
        project_name: p.name.clone(),
        tid: Some(t.id.clone()),
        key: format!("{}:{}", p.slug, t.id),
        title: t.title.clone(),
        kind,
        updated,
        safeguard_count,
    });
}

struct ProjectTriageAcc<'a> {
    urgent: &'a mut Vec<UrgentItem>,
    landable: Vec<&'a ThreadMeta>,
    research_ready: Vec<&'a ThreadMeta>,
}

fn classify_thread<'a>(
    s: &UiState,
    p: &loom_core::model::Project,
    v: &'a ProjectView,
    project_ap: bool,
    t: &'a ThreadMeta,
    acc: &mut ProjectTriageAcc<'a>,
) {
    if crate::view::model_deck::autopilot_needs_human(project_ap, t) {
        return push_urgent(acc.urgent, p, t, UrgentKind::AutopilotEscalated, t.updated, 0);
    }
    if crate::view::model_deck::autopilot_hub_active(project_ap, t) {
        return;
    }
    match t.display_state() {
        DisplayState::WaitingOnYou => {
            let kind = if matches!(t.state, ThreadState::WaitingOnYou(Wait::Permission { .. })) { UrgentKind::Permission } else { UrgentKind::Waiting };
            push_urgent(acc.urgent, p, t, kind, t.updated, 0);
        }
        DisplayState::ParkedOnLimit { manual: true } => push_urgent(acc.urgent, p, t, UrgentKind::ManualPark, t.updated, 0),
        DisplayState::Failed => push_urgent(acc.urgent, p, t, UrgentKind::Failed, t.updated, 0),
        DisplayState::Working | DisplayState::Merging => {
            if let Some(st) = v.stalls.get(&t.id).filter(|st| st.needs_you()) {
                push_urgent(acc.urgent, p, t, UrgentKind::Stalled, st.since, 0);
            }
        }
        DisplayState::ReadyForReview => {
            let ny = needs_you_safeguards_live(s, &p.slug, t);
            if ny > 0 {
                push_urgent(acc.urgent, p, t, UrgentKind::NeedsYouSafeguard, t.updated, ny);
            } else {
                match readiness::slot(t, &readiness::holds(t, &v.threads)) {
                    Slot::Ready | Slot::Held => acc.landable.push(t),
                    Slot::InProgressWaiting => {}
                    Slot::None if !held_off(v, t) => acc.research_ready.push(t),
                    Slot::None => {}
                }
            }
        }
        DisplayState::Done => {
            let ny = needs_you_safeguards_live(s, &p.slug, t);
            if ny > 0 {
                push_urgent(acc.urgent, p, t, UrgentKind::NeedsYouSafeguard, t.updated, ny);
            }
        }
        DisplayState::ParkedOnLimit { manual: false } | DisplayState::Queued | DisplayState::Stopped => {}
    }
}

fn collect_project_triage(s: &UiState, p: &loom_core::model::Project, urgent: &mut Vec<UrgentItem>, ready: &mut Vec<ReadyItem>) {
    let Some(v) = s.views.get(&p.slug) else { return };
    let project_ap = s.effective(p).autopilot;
    let mut acc = ProjectTriageAcc { urgent, landable: Vec::new(), research_ready: Vec::new() };
    for t in &v.threads {
        classify_thread(s, p, v, project_ap, t, &mut acc);
    }
    let unrouted_ts = v.conv.iter().rev().find(|e| e.body.is_unrouted()).map_or(p.created, |e| e.ts);
    for i in 0..unrouted_messages(v) {
        acc.urgent.push(UrgentItem { slug: p.slug.clone(), project_name: p.name.clone(), tid: None, key: format!("{}:unrouted:{i}", p.slug), title: "Route your message".into(), kind: UrgentKind::UnroutedMessage, updated: unrouted_ts, safeguard_count: 0 });
    }
    for (_, op) in pending_remote_ops(v) {
        acc.urgent.push(UrgentItem { slug: p.slug.clone(), project_name: p.name.clone(), tid: None, key: format!("{}:remote:{}", p.slug, op.id), title: remote_op_heading(op), kind: UrgentKind::PendingRemoteOp, updated: op.previewed_at, safeguard_count: 0 });
    }
    for (_, q) in pending_project_queries(v) {
        let title = match &q.action {
            None => format!("Message {}?", q.to_name),
            Some(loom_core::model::ProjectQueryAction::SpawnThread { .. }) => format!("Start thread in {}?", q.to_name),
            Some(loom_core::model::ProjectQueryAction::OpenThreadInProject { .. }) => format!("Open thread in {}?", q.to_name),
        };
        acc.urgent.push(UrgentItem { slug: p.slug.clone(), project_name: p.name.clone(), tid: None, key: format!("{}:pq:{}", p.slug, q.id), title, kind: UrgentKind::PendingProjectQuery, updated: q.created_at, safeguard_count: 0 });
    }
    for tid in readiness::land_order(&acc.landable) {
        if let Some(t) = acc.landable.iter().find(|t| t.id == tid) {
            ready.push(ReadyItem { slug: p.slug.clone(), project_name: p.name.clone(), tid: t.id.clone(), key: format!("{}:{}", p.slug, t.id), title: t.title.clone(), updated: t.updated, landable: true });
        }
    }
    acc.research_ready.sort_by_key(|t| (Reverse(t.updated), t.id.clone()));
    for t in acc.research_ready {
        ready.push(ReadyItem { slug: p.slug.clone(), project_name: p.name.clone(), tid: t.id.clone(), key: format!("{}:{}", p.slug, t.id), title: t.title.clone(), updated: t.updated, landable: false });
    }
}

/// Compute the unified cross-project triage snapshot over all active projects in `s`.
///
/// Includes: `WaitingOnYou` (permissions, questions, decision-gated research threads, merge
/// conflicts), `Failed` (non-retrying), `ParkedOnLimit { manual: true }`, `Stalled`, Auto-pilot
/// paused/escalated, unrouted messages, and `NeedsYou` safeguards.
/// Excludes: `Done` (without `NeedsYou` safeguards), `Stopped`, auto-retrying transient failures,
/// and auto-parked threads. Keeps Ready to land / Ready for review in [`CrossProjectTriage::ready`].
pub fn select(s: &UiState) -> CrossProjectTriage {
    let mut urgent = Vec::new();
    let mut ready = Vec::new();
    for p in &s.projects {
        collect_project_triage(s, p, &mut urgent, &mut ready);
    }
    urgent.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| b.updated.cmp(&a.updated))
            .then_with(|| a.slug.cmp(&b.slug))
            .then_with(|| a.tid.cmp(&b.tid))
            .then_with(|| a.key.cmp(&b.key))
    });
    CrossProjectTriage { urgent, ready }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::autopilot::AutopilotStage;
    use loom_core::checks::{Check, Origin, Status};
    use loom_core::model::{ConvBody, ConvEntry, LimitPark, Project, Retry, StateKind, ThreadMeta, ThreadState, Wait};
    use loom_core::stall::{Stall, StallKind};

    fn proj(slug: &str, name: &str, created: i64) -> Project {
        serde_json::from_value(serde_json::json!({"id": slug, "slug": slug, "name": name, "created": created})).unwrap()
    }

    fn tm(id: &str, title: &str, state: ThreadState, updated: i64, with_branch: bool) -> ThreadMeta {
        let mut t: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id": id, "title": title, "state": "working", "provider": "pi", "native_session_id": "s",
            "model": "opus", "effort": "medium", "kind": "code", "cwd": "/w", "origin": "coordinator",
            "created": 0, "updated": updated
        }))
        .unwrap();
        t.state = state;
        if with_branch {
            t.workspace = loom_core::model::Workspace::Worktree { repo: "r".into(), branch: format!("loom/{id}"), base: "main".into(), base_oid: None };
            t.git.ahead = 1;
        }
        t
    }

    fn seed_sg1_state() -> UiState {
        let mut s = UiState::blank();
        s.harness.fixture = true;
        let now = s.now();
        let mut p1 = proj("alpha", "Alpha", 10);
        p1.autopilot = Some(true);
        s.projects = vec![p1, proj("beta", "Beta", 20)];
        s.current = Some("alpha".into());
        let mut t_ap = tm("t-ap", "Autopilot tripped", ThreadState::from(StateKind::ReadyForReview), now - 40, true);
        t_ap.autopilot_state.stage = AutopilotStage::CircuitTripped;
        let t_retry = tm("t-retry", "Transient retry", ThreadState::Failed { why: "429".into(), retry: Some(Retry { at: now + 60, cause: String::new(), stopped_at: 0 }) }, now - 5, false);
        let t_auto_park = tm("t-auto", "Auto parked", ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: now - 30, resets_at: Some(now + 300), auto: true })), now - 6, false);
        let t_manual_park = tm("t-man", "Manual park", ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: now - 30, resets_at: None, auto: false })), now - 30, false);
        let mut t_research_dec = tm("t-dec", "Research decision", ThreadState::from_old(StateKind::WaitingOnYou, "Pick option"), now - 20, false);
        t_research_dec.workspace = loom_core::model::Workspace::Research;
        s.views.insert("alpha".into(), ProjectView {
            threads: vec![
                tm("t-perm", "Perm ask", ThreadState::from_old(StateKind::WaitingOnYou, "Needs permission: Bash"), now - 10, false),
                t_research_dec, t_manual_park, t_ap,
                tm("t-ready-a", "Ready alpha", ThreadState::from(StateKind::ReadyForReview), now - 50, true),
                tm("t-done", "Finished", ThreadState::from(StateKind::Resolved), now - 1, false),
                tm("t-stop", "Stopped", ThreadState::from(StateKind::Stopped), now - 2, false),
                t_retry, t_auto_park,
                tm("t-work", "Working", ThreadState::Working, now - 3, false),
                tm("t-queue", "Queued", ThreadState::from(StateKind::Queued), now - 4, false),
            ],
            ..ProjectView::default()
        });
        let mut v2 = ProjectView {
            threads: vec![
                tm("t-fail", "Failed build", ThreadState::from_old(StateKind::Failed, "exit 1"), now - 15, false),
                tm("t-stall", "Stuck worker", ThreadState::Working, now - 25, false),
                tm("t-sg", "Confirm lab sweep", ThreadState::from(StateKind::Idle), now - 35, false),
                tm("t-ready-b", "Ready beta", ThreadState::from(StateKind::ReadyForReview), now - 60, true),
            ],
            ..ProjectView::default()
        };
        v2.stalls.insert("t-stall".into(), Stall { tid: "t-stall".into(), kind: StallKind::NoProgress, since: now - 900 });
        let mut chk = Check::new(1, "Manual lab check", Origin::Agent, now - 35);
        chk.status = Status::NeedsYou;
        v2.checks.insert("t-sg".into(), vec![chk]);
        v2.conv.push(ConvEntry { n: 1, ts: now - 12, body: ConvBody::RouteChoice { text: "Route me".into(), attachments: Vec::new(), route: None } });
        s.views.insert("beta".into(), v2);
        s
    }

    /// SG-1 (Single Source of Truth): `All · N`, macOS Dock badge, `strip::model().waiting`, and
    /// `jump_needs_you` candidates derive from the exact same pure selector (`urgency::select`),
    /// including every required urgent state and excluding Done, Stopped, auto-retrying, and
    /// auto-parked threads while keeping Ready to land in its own section.
    #[test]
    fn sg1_single_source_of_truth_for_all_count_dock_badge_and_jump_targets() {
        let s = seed_sg1_state();
        let triage = select(&s);
        assert_eq!(triage.urgent_count(), 8, "urgent={:?}", triage.urgent);
        assert_eq!(triage.ready.len(), 2, "ready={:?}", triage.ready);
        assert_eq!(crate::view::queue::all_urgent_count(&s), triage.urgent_count(), "All · N must match selector");
        assert_eq!(crate::bridge::dock_badge_count(&s) as usize, triage.urgent_count(), "Dock badge must match selector");
        assert_eq!(crate::strip::model(&s).waiting.expect("waiting").count, triage.urgent_count(), "strip waiting count must match selector");
        assert_eq!(crate::view::palette::needs_you_jump_targets(&s), triage.jump_targets(&s), "jump_needs_you targets must derive from selector");
        for excluded in ["t-done", "t-stop", "t-retry", "t-auto", "t-work", "t-queue"] {
            assert!(!triage.urgent.iter().any(|u| u.tid.as_deref() == Some(excluded)), "{excluded} must be excluded from urgent");
            assert!(!triage.ready.iter().any(|r| r.tid == excluded), "{excluded} must be excluded from ready");
        }
        let targets = triage.jump_targets(&s);
        assert_eq!(targets.len(), 10);
        assert!(targets[..5].iter().all(|t| t.slug() == "alpha"));
        assert!(targets[5..].iter().all(|t| t.slug() == "beta"));
    }

    #[test]
    fn f01_pending_coordinator_land_syncs_sidebar_right_rail_and_hidden_toolbar_badge() {
        use loom_core::pr::{Mergeable, PrState};
        use loom_core::remote::{Lease, PrPreview, PushRelation, RemoteOpKind, RemoteOpRecord, RemoteOpStatus};

        let mut s = UiState::blank();
        s.harness.fixture = true;
        let now = s.now();
        s.projects = vec![proj("loom", "Loom", 10)];
        s.current = Some("loom".into());
        let mut t = tm("t-0100", "Ship scroll fix", ThreadState::from(StateKind::ReadyForReview), now - 30, true);
        t.git.head = Some("abc1234".into());
        let op = RemoteOpRecord {
            id: "rop-land-1".into(), op: RemoteOpKind::Land, status: RemoteOpStatus::Open, repo: "loom".into(),
            remote_url: "https://github.com/derektraini/loom.git".into(), host: Some("github.com".into()),
            thread: Some("t-0100".into()), thread_title: Some("Ship scroll fix".into()), branch: Some("loom/t-0100".into()),
            base: "main".into(), reason: Some("Safeguards verified; ready to land.".into()), suggested: true, sign_and_ready: false,
            head: Some("abc1234".into()), lease: Some(Lease::Oid("abc1234".into())), relation: Some(PushRelation::FastForward),
            added: Vec::new(), added_total: 1, dropped_total: 0, behind_base: 0, unsigned_commits: 0,
            pr: Some(PrPreview {
                number: 42, url: "https://github.com/derektraini/loom/pull/42".into(), state: PrState::Open,
                review: Some("Approved".into()), mergeable: Some(Mergeable::Mergeable), head_oid: Some("abc1234".into()),
                failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 3, unresolved_threads: 0,
            }),
            sync: None, unsettled_safeguards: Vec::new(), blocker: None, previewed_at: now - 10, result: None,
        };
        let mut v = ProjectView { threads: vec![t], ..ProjectView::default() };
        v.remote_ops.push(op);
        s.views.insert("loom".into(), v);

        // 1. Unified urgency selector and Sidebar agree.
        let triage = select(&s);
        assert_eq!(triage.urgent_count(), 1);
        assert_eq!(triage.urgent[0].kind, UrgentKind::PendingRemoteOp);
        assert_eq!(crate::bridge::dock_badge_count(&s), 1);
        let st = crate::view::sidebar::project_status(s.views.get("loom"), None, now).unwrap();
        assert_eq!(st.lead, "Waiting on you");
        assert_eq!(st.detail.as_deref(), Some("land Ship scroll fix"));

        // 2. Open Right Rail shows the Land card (never "Nothing needs you.").
        let mut rt = rune::App::new(crate::spec()).init(move || s).headless_runtime(crate::SIZE, rune::Env::new(true, 2.0));
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        let has_key = |rt: &rune::Runtime<UiState>, k: &str| rt.elements().into_iter().any(|e| e.key.as_deref() == Some(k));
        assert!(has_key(&rt, "needs-remote:rop-land-1"), "Right Rail must show pending Land card");
        assert!(!has_key(&rt, "needs-empty") && !has_key(&rt, "needs-all-clear"), "Right Rail must not show empty/All clear while Land card is pending");

        // 3. Hiding Right Rail shows the amber toolbar attention badge ("Needs you 1").
        rt.update(|s, _| s.inspector.set_open(false));
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        assert!(has_key(&rt, "needs-badge"), "Hidden-rail toolbar must show attention badge for pending Coordinator Land");

        // 4. Settling the Land op clears Sidebar, Right Rail, selector, and toolbar badge together.
        rt.update(|s, _| {
            s.views.get_mut("loom").unwrap().remote_ops[0].status = RemoteOpStatus::Done;
        });
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(select(&rt.state).urgent_count(), 0);
        assert!(!has_key(&rt, "needs-badge"), "Toolbar badge clears once Land op settles");
        let st_after = crate::view::sidebar::project_status(rt.state.views.get("loom"), None, now).unwrap();
        assert_ne!(st_after.lead, "Waiting on you");
    }
}
