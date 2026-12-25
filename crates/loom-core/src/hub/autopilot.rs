//! Deterministic Hub-owned YOLO / Auto-pilot thread-shepherding loop.
//!
//! Coordinates the 7-stage loop (`CheckSafeguards` → `RunAdvisor` → `Filter & AddressAdvisor` →
//! `CheckBase & Rebase` → `ReverifyStale` → `PushBranch` → `ReadyToSign`) across `hub/threads.rs`,
//! `hub/advisor.rs`, and `hub/pr.rs`.
//!
//! Hard guardrails enforced here:
//! - **Zero merge call path**: this module never invokes local or remote merge logic; Stage 7
//!   always stops hard at [`AutopilotStage::ReadyToSign`] for human Sign & Land.
//! - **Immediate halt on `NeedsYou` / `Failed` safeguards**: never nudges or bypasses them.
//! - **Persisted retry circuit breaker**: updates and saves `ThreadMeta.autopilot_state` before
//!   dispatching any worker prompt or rebase fetch, enforcing both `max_loops` and the duplicate
//!   finding signature cap.
//! - **Human-wins preemption**: direct user messages to a thread immediately set
//!   `paused_by_user = true` and drop any active shepherding stage.
//! - **Quiet mid-loop transcript**: intermediate `ThreadReport`s are deferred while Auto-pilot is
//!   looping and only terminal outcomes (`ReadyToSign`, `PausedForHuman`, `CircuitTripped`) wake
//!   the Coordinator.

use super::*;
use crate::advisor::{AdvisorRecord, ReviewStatus};
use crate::autopilot::{
    self, AutopilotResume, AutopilotStage, BaseStatus, Decision, Eligibility, EvalActivity, EvalInputs, PrPolicy, clamp_max_loops,
    conflict_signature, is_effective_enabled,
};
use crate::checkin::{PendingReport, ReportKind};
use crate::pr::Mergeable;
type BaseMoved<'a> = &'a dyn Fn(&std::path::Path, &str, &str) -> bool; // `git::base_moved_ahead`, or its shared form

/// Outcome of one [`Hub::autopilot_evaluate`] call relevant to PR attention reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AutopilotPrStep {
    /// Auto-pilot did not pause-and-report or rebase for PR attention.
    Other,
    /// Auto-pilot dispatched a rebase (`AskRebase` / `RebaseAndAddressAdvisor`).
    Rebased,
    /// Auto-pilot transitioned to `PausedForHuman` for live PR attention and emitted a fresh Coordinator report.
    PausedReported,
    /// Auto-pilot transitioned to `PausedForHuman` for a terminal (merged/closed) PR and emitted a fresh Coordinator report.
    PausedTerminalReported,
}

/// Per-turn context carried from `Hub::on_turn_ended` into [`Hub::on_autopilot_turn_done`].
pub(crate) struct AutopilotTurnCtx {
    pub verify_receipt: Option<String>,
    pub snap_files: Vec<String>,
    pub deferred_report: Option<(PendingReport, bool)>,
}

impl Hub {
    /// True when Auto-pilot is effectively enabled for `(slug, tid)` (ignoring `paused_by_user`).
    pub(crate) fn autopilot_enabled_ignoring_pause(&self, slug: &str, tid: &str) -> bool {
        let Some(p) = self.projects.get(slug) else { return false };
        let eff = self.eff(&p.meta);
        p.threads
            .get(tid)
            .is_some_and(|t| is_effective_enabled(eff.autopilot, t.autopilot))
    }

    /// True when Auto-pilot owns the next decision for `(slug, tid)` at the end of a `done` turn.
    pub(crate) fn autopilot_active_for_thread(&self, slug: &str, tid: &str) -> bool {
        let Some(p) = self.projects.get(slug) else { return false };
        if p.meta.status != ProjectStatus::Active {
            return false;
        }
        let eff = self.eff(&p.meta);
        let Some(t) = p.threads.get(tid) else { return false };
        if !is_effective_enabled(eff.autopilot, t.autopilot)
            || t.autopilot_state.paused_by_user
            || t.autopilot_state.stage == AutopilotStage::CircuitTripped
        {
            return false;
        }
        is_eligible_thread(t)
    }

    /// Human-wins preemption: called whenever the user sends a direct message to a thread (or stops
    /// it). Only marks `paused_by_user = true` if Auto-pilot is currently enabled or active for the
    /// thread, so messaging a thread before turning Auto-pilot on never blocks enabling it later.
    pub(crate) fn pause_thread_autopilot_by_user(&mut self, slug: &str, tid: &str) {
        let should_pause = self.projects.get(slug).is_some_and(|p| {
            let eff = self.eff(&p.meta);
            p.threads.get(tid).is_some_and(|t| {
                !t.autopilot_state.paused_by_user
                    && (is_effective_enabled(eff.autopilot, t.autopilot)
                        || t.autopilot_state.stage != AutopilotStage::Idle)
            })
        });
        if !should_pause {
            return;
        }
        if let Some(t) = self.thread_mut(slug, tid) {
            t.autopilot_state.pause_by_user();
        }
        self.save_thread(slug, tid);
        self.tr_note(slug, tid, "Auto-pilot paused for this thread because you took over.");
        self.emit_threads(slug);
    }

    /// Count one denied tool call in the thread's current turn. The third trips Auto-pilot's
    /// circuit breaker (when Auto-pilot is on for the thread and not paused or already tripped)
    /// and stops the turn, so the person takes over instead of the worker pressing on.
    pub(crate) fn note_denial(&mut self, slug: &str, tid: &str) {
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { return };
        if !live.denials.record() {
            return;
        }
        let armed = self.autopilot_enabled_ignoring_pause(slug, tid)
            && self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| !t.autopilot_state.paused_by_user && t.autopilot_state.stage != AutopilotStage::CircuitTripped);
        if armed {
            self.autopilot_trip_circuit(slug, tid, autopilot::denial_trip_reason(), autopilot::DENIAL_SIGNATURE.into(), None);
            let _ = self.stop_thread(slug, tid);
        }
    }

    /// Per-thread Auto-pilot opt-in / opt-out / inherit command handler.
    pub(crate) fn set_thread_autopilot(&mut self, slug: &str, tid: &str, autopilot: Option<bool>) {
        let Some(eff) = self.eff_of(slug) else { return };
        let effective = is_effective_enabled(eff.autopilot, autopilot);
        let cap = clamp_max_loops(eff.autopilot_max_loops);
        let Some(t) = self.thread_mut(slug, tid) else { return };
        t.autopilot = autopilot;
        if effective {
            if t.autopilot_state.paused_by_user || t.autopilot_state.stage.is_terminal() {
                t.autopilot_state.resume(AutopilotResume::Full, cap);
            }
        } else {
            t.autopilot_state.deactivate();
            t.autopilot_state.paused_by_user = false;
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        if effective {
            self.autopilot_evaluate(slug, tid, None);
        }
    }

    /// Explicit human resume (or retry +1 loop) of a paused or circuit-tripped thread.
    pub(crate) fn resume_thread_autopilot(&mut self, slug: &str, tid: &str, mode: AutopilotResume) {
        if !self.accepting(slug) {
            return;
        }
        let Some(eff) = self.eff_of(slug) else { return };
        let cap = clamp_max_loops(eff.autopilot_max_loops);
        let Some(t) = self.thread_mut(slug, tid) else { return };
        if !is_effective_enabled(eff.autopilot, t.autopilot) {
            t.autopilot = if eff.autopilot { None } else { Some(true) };
        }
        t.autopilot_state.resume(mode, cap);
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        self.autopilot_evaluate(slug, tid, None);
    }

    /// Explicit human trigger from Review (`Fix N with Auto-pilot`): bundles unresolved
    /// Verification failures into one `AutopilotStage::FixingVerification` turn (`LoopBudget::Review`).
    /// Never bypasses `Status::Failed` / `Status::NeedsYou` safeguards or circuit breakers.
    pub(crate) fn fix_verification_with_autopilot(&mut self, slug: &str, tid: &str) {
        if !self.accepting(slug) { return; }
        let Some((eff, t, busy, advisor_in_flight)) = self.projects.get(slug).and_then(|p| {
            let t = p.threads.get(tid)?.clone();
            let busy = p.live.get(tid).is_some_and(|l| l.in_turn || l.pending_turns > 0 || l.preparing)
                || p.rt.get(tid).is_some_and(|rt| rt.after_interrupt || !rt.held.is_empty() || !rt.outbox.is_empty() || rt.awaiting_answer);
            Some((self.eff(&p.meta), t, busy, p.advisors.contains_key(tid)))
        }) else { return };
        if !is_eligible_thread(&t) || busy { return; }
        let key = (slug.to_owned(), tid.to_owned());
        if advisor_in_flight || self.rebase_fetching.contains(&key) || self.pr_in_flight.contains(&key) {
            return self.toast("Auto-pilot already has an Advisor, rebase, or PR step in flight for this thread.");
        }
        if !is_effective_enabled(eff.autopilot, t.autopilot) {
            return self.toast("Auto-pilot is off for this thread — enable Auto-pilot first.");
        }
        if matches!(t.autopilot_state.stage, AutopilotStage::CircuitTripped | AutopilotStage::PausedForHuman) {
            let msg = t.autopilot_state.reason.clone().unwrap_or_else(|| format!("Auto-pilot is {} — resume Auto-pilot first.", t.autopilot_state.stage.label()));
            return self.toast(msg);
        }
        if t.autopilot_state.paused_by_user {
            return self.toast("Auto-pilot is paused for this thread — resume Auto-pilot first.");
        }
        let checks = self.store.checks_for_gate(slug, tid);
        let pr = if eff.pull_requests { PrPolicy::Enabled { pr: t.pr.as_ref(), needs_push: false } } else { PrPolicy::Disabled };
        if let Some(reason) = autopilot::fix_verification_blocker(&checks, t.git.dirty, &pr) {
            self.autopilot_pause_for_human(slug, tid, reason, None);
            return;
        }
        let all_failures = self.cached_verification_failures(slug, tid);
        let head = t.git.head.clone().or_else(|| self.thread_head(slug, tid));
        let cap = clamp_max_loops(eff.autopilot_max_loops);
        match autopilot::fix_verification_decision(&all_failures, &checks, head.as_deref(), &t.autopilot_state, cap) {
            Some(Decision::FixVerification { prompt, signature, failure_count }) => self.dispatch_fix_verification(slug, tid, cap, prompt, signature, failure_count),
            Some(Decision::TripCircuit { reason, signature }) => self.autopilot_trip_circuit(slug, tid, reason, signature, None),
            _ => { self.toast("No unresolved verification failures to fix."); self.load_review(slug, tid); }
        }
    }

    fn cached_verification_failures(&mut self, slug: &str, tid: &str) -> Vec<crate::artifacts::TestFailure> {
        let dir = self.store.thread_dir(slug, tid);
        let stamp = crate::artifacts::failure_stamp(&dir);
        if let Some((cached, items)) = self.projects.get(slug).and_then(|p| p.verification_cache.get(tid)) && *cached == stamp {
            return items.clone();
        }
        let items = crate::artifacts::collect_failures(&dir);
        if let Some(p) = self.projects.get_mut(slug) { p.verification_cache.insert(tid.to_owned(), (stamp, items.clone())); }
        items
    }

    fn dispatch_fix_verification(&mut self, slug: &str, tid: &str, cap: u8, prompt: String, signature: String, failure_count: usize) {
        let loops = self.record_autopilot_dispatch(slug, tid, AutopilotStage::FixingVerification, signature);
        self.stage_turn_telemetry(slug, tid, TurnPhase::VerificationFix, "autopilot", Some(failure_count as u32));
        self.tr_note(slug, tid, format!("Auto-pilot ({loops}/{cap}): fixing {} unresolved verification {}.", failure_count, if failure_count == 1 { "failure" } else { "failures" }));
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("Auto-pilot ({loops}/{cap}): fixing verification") });
        self.send_to_thread(slug, tid, &prompt);
    }

    /// One-click `Pause all`: disables project-level Auto-pilot and clears active thread stages.
    pub(crate) fn pause_all_autopilot(&mut self, slug: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.meta.autopilot = Some(false);
        let meta = p.meta.clone();
        let tids: Vec<String> = p.threads.keys().cloned().collect();
        for tid in &tids {
            if let Some(t) = p.threads.get_mut(tid) {
                if t.autopilot == Some(true) {
                    t.autopilot = Some(false);
                }
                t.autopilot_state.deactivate();
            }
        }
        self.save_project(slug);
        for tid in &tids {
            self.save_thread(slug, tid);
        }
        self.emit(UiEvent::Project(meta));
        self.emit_projects();
        self.emit_threads(slug);
    }

    /// Deactivate active Auto-pilot stages when a project is paused.
    pub(crate) fn deactivate_project_autopilot(&mut self, slug: &str) {
        self.deactivate_autopilot_matching(slug, false);
    }

    fn deactivate_autopilot_matching(&mut self, slug: &str, only_inheriting: bool) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let mut changed = Vec::new();
        for (tid, t) in &mut p.threads {
            if (!only_inheriting || t.autopilot.is_none()) && t.autopilot_state.stage.is_active() {
                t.autopilot_state.deactivate();
                changed.push(tid.clone());
            }
        }
        for tid in &changed {
            self.save_thread(slug, tid);
        }
        if !changed.is_empty() {
            self.emit_threads(slug);
        }
    }

    /// React to project Auto-pilot setting changes (`ProjectEdit::Autopilot`, threshold, max loops,
    /// or `ProjectEdit::Reset`). Toggling on immediately evaluates idle `ReadyForReview` code
    /// threads; toggling off deactivates inheriting threads.
    pub(crate) fn on_project_autopilot_changed(&mut self, slug: &str, prev: &Settings, now: &Settings) {
        if prev.autopilot && !now.autopilot {
            self.deactivate_autopilot_matching(slug, true);
            return;
        }
        let turned_on = !prev.autopilot && now.autopilot;
        let threshold_changed = now.autopilot && prev.autopilot_advisor_threshold != now.autopilot_advisor_threshold;
        let fix_verif_turned_on = now.autopilot && !prev.autopilot_fix_verification && now.autopilot_fix_verification;
        let rebase_policy_changed = now.autopilot && prev.autopilot_rebase_policy != now.autopilot_rebase_policy;
        if !turned_on && !threshold_changed && !fix_verif_turned_on && !rebase_policy_changed {
            return;
        }
        let candidates: Vec<String> = self
            .projects
            .get(slug)
            .filter(|p| p.meta.status == ProjectStatus::Active)
            .map(|p| {
                p.threads
                    .values()
                    .filter(|t| {
                        t.state.kind() == StateKind::ReadyForReview
                            && is_effective_enabled(now.autopilot, t.autopilot)
                            && !t.autopilot_state.paused_by_user
                            && is_eligible_thread(t)
                    })
                    .map(|t| t.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        for tid in candidates {
            self.autopilot_evaluate(slug, &tid, None);
        }
    }

    /// Called when a repo's base branch advances (sibling thread landed or `SyncBase` fast-forwarded).
    /// Under `RebasePolicy::AtLand`, marks already-`ReadyToSign` siblings `base_stale = true` with
    /// 0 worker turns; under `RebasePolicy::OnConflict`, evaluates idle `ReadyForReview` siblings.
    /// True when "Land in order" is enabled for `slug` under `RebasePolicy::AtLand` and `tid` has
    /// an unmerged overlapping predecessor in the computed Land Queue. Returns `(pred_tid, pred_title)`.
    pub(crate) fn land_queue_rebase_wait(&self, slug: &str, tid: &str) -> Option<(String, String)> {
        let p = self.projects.get(slug)?;
        if !p.meta.land_in_order {
            return None;
        }
        if self.eff(&p.meta).autopilot_rebase_policy != autopilot::RebasePolicy::AtLand {
            return None;
        }
        p.land_queue
            .rebase_wait_predecessor(tid)
            .map(|(id, title)| (id.to_owned(), title.to_owned()))
    }

    /// Recompute the project's Coordinator Land Queue & file-overlap map off the hub actor thread.
    /// When fewer than 2 threads are Land-ready or have open PRs, clears the plan immediately with
    /// zero git spawns (enforcing SG-1).
    pub(crate) fn refresh_land_queue(&mut self, slug: &str) {
        let Some(p) = self.projects.get(slug) else { return };
        let entry = self.land_queue_seq.entry(slug.to_owned()).or_insert(0);
        *entry = entry.wrapping_add(1);
        let seq = *entry;

        let jobs: Vec<(ThreadMeta, String, String, Option<String>)> = p
            .threads
            .values()
            .filter(|t| crate::land_queue::is_candidate(t))
            .filter(|t| std::path::Path::new(&t.cwd).is_dir())
            .filter_map(|t| {
                let base = t.base()?.to_owned();
                Some((t.clone(), t.cwd.clone(), base, t.base_oid().map(str::to_owned)))
            })
            .collect();

        if jobs.len() < 2 {
            let empty = crate::land_queue::LandQueuePlan {
                order: Vec::new(),
                clusters: Vec::new(),
                candidate_count: jobs.len(),
            };
            if let Some(proj) = self.projects.get_mut(slug) {
                if proj.land_queue == empty {
                    return;
                }
                proj.land_queue = empty.clone();
            }
            self.emit(UiEvent::LandQueue { slug: slug.to_owned(), plan: empty });
            return;
        }

        let (tx, s) = (self.tx.clone(), slug.to_owned());
        std::thread::spawn(move || {
            let mut candidates = Vec::with_capacity(jobs.len());
            for (t, cwd, base, base_oid) in jobs {
                let files = crate::git::modified_files_against_base(
                    std::path::Path::new(&cwd),
                    &base,
                    base_oid.as_deref(),
                );
                if let Some(c) = crate::land_queue::candidate_from_thread(&t, files) {
                    candidates.push(c);
                }
            }
            let plan = crate::land_queue::compute(&candidates);
            let _ = tx.send(HubMsg::LandQueueComputed { slug: s, seq, plan });
        });
    }

    pub(crate) fn on_land_queue_computed(&mut self, slug: &str, seq: u64, plan: crate::land_queue::LandQueuePlan) {
        if self.land_queue_seq.get(slug).copied() != Some(seq) {
            return;
        }
        let unblocked: Vec<String> = {
            let Some(p) = self.projects.get_mut(slug) else { return };
            let prev = std::mem::replace(&mut p.land_queue, plan.clone());
            let mut ids = Vec::new();
            if p.meta.land_in_order && p.meta.status == ProjectStatus::Active {
                let eff = p.meta.effective(&self.cfg.project_defaults());
                if eff.autopilot_rebase_policy == autopilot::RebasePolicy::AtLand {
                    for e in &plan.order {
                        let was_waiting = prev.rebase_wait_predecessor(&e.tid).is_some();
                        let now_free = plan.rebase_wait_predecessor(&e.tid).is_none();
                        if was_waiting && now_free
                            && p.threads.get(&e.tid).is_some_and(|t| {
                                is_effective_enabled(eff.autopilot, t.autopilot)
                                    && !t.autopilot_state.paused_by_user
                                    && is_eligible_thread(t)
                            })
                        {
                            ids.push(e.tid.clone());
                        }
                    }
                }
            }
            ids
        };
        self.emit(UiEvent::LandQueue { slug: slug.to_owned(), plan });
        for tid in unblocked {
            self.autopilot_evaluate(slug, &tid, None);
        }
    }

    pub(crate) fn on_base_moved_for_siblings(&mut self, slug: &str, repo_name: &str, base_branch: &str, exclude_tid: Option<&str>) {
        self.refresh_land_queue(slug);
        let Some((repo, (candidates, refs))) = self.projects.get(slug).filter(|p| p.meta.status == ProjectStatus::Active).map(|p| {
            let eff = self.eff(&p.meta);
            let policy = eff.autopilot_rebase_policy;
            let siblings = p.threads
                .values()
                .filter(|t| {
                    exclude_tid.is_none_or(|ex| t.id != ex)
                        && t.repo() == Some(repo_name)
                        && t.base() == Some(base_branch)
                        && is_effective_enabled(eff.autopilot, t.autopilot)
                        && !t.autopilot_state.paused_by_user
                        && is_eligible_thread(t)
                        && !(p.meta.land_in_order
                            && policy == autopilot::RebasePolicy::AtLand
                            && p.land_queue.rebase_wait_predecessor(&t.id).is_some())
                        && match policy {
                            autopilot::RebasePolicy::AtLand => t.autopilot_state.stage == AutopilotStage::ReadyToSign,
                            autopilot::RebasePolicy::OnConflict => t.state.kind() == StateKind::ReadyForReview,
                        }
                })
                .map(|t| (t.id.clone(), format!("refs/heads/{}", t.branch().unwrap_or(base_branch))));
            (p.meta.repo(repo_name).map(|r| r.path.clone()).unwrap_or_default(), siblings.unzip::<String, String, Vec<_>, Vec<_>>())
        }) else {
            return;
        };
        let moved = crate::git::base_moved_ahead_many(std::path::Path::new(&repo), base_branch, &refs);
        for tid in candidates {
            self.autopilot_evaluate_step(slug, &tid, None, false, &moved);
        }
    }

    /// Hook called from `Hub::on_turn_ended` when a code thread finishes a `done` turn while
    /// Auto-pilot is active on it.
    pub(crate) fn on_autopilot_turn_done(&mut self, slug: &str, tid: &str, ctx: AutopilotTurnCtx) {
        self.autopilot_evaluate(slug, tid, Some(ctx));
    }

    /// Hook called from `Hub::on_advisor_done` after persisting `advisor.json`.
    pub(crate) fn on_autopilot_advisor_done(&mut self, slug: &str, tid: &str, record: &AdvisorRecord) {
        if !self.autopilot_active_for_thread(slug, tid) {
            return;
        }
        if record.status == ReviewStatus::Failed {
            let detail = record.error.as_deref().unwrap_or("unknown error");
            let reason = format!("Advisor review did not finish: {detail}");
            self.autopilot_pause_for_human(slug, tid, reason, None);
            return;
        }
        self.autopilot_evaluate(slug, tid, None);
    }

    /// Hook called from `Hub::on_pr_done` after a push-and-open or PR refresh succeeds.
    /// Re-evaluates only on an explicit push/open, an active `PushingPr` stage, or a new
    /// head-pinned PR attention / terminal delta.
    pub(crate) fn on_autopilot_pr_done(&mut self, slug: &str, tid: &str, opened: bool, delta: &crate::pr::PrAttentionDelta) -> AutopilotPrStep {
        let should_eval = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| {
            opened
                || t.autopilot_state.stage == AutopilotStage::PushingPr
                || !delta.is_empty()
                || t.pr.as_ref().is_some_and(|pr| pr.is_live() && pr.mergeable == Some(Mergeable::Conflicting))
        });
        if !should_eval || !self.autopilot_active_for_thread(slug, tid) {
            return AutopilotPrStep::Other;
        }
        self.autopilot_evaluate_step(slug, tid, None, delta.terminal.is_some(), &crate::git::base_moved_ahead)
    }

    /// Hook called from `Hub::on_pr_done` when a push-and-open fails.
    pub(crate) fn on_autopilot_pr_failed(&mut self, slug: &str, tid: &str, err: &str) {
        let was_pushing = self
            .projects
            .get(slug)
            .and_then(|p| p.threads.get(tid))
            .is_some_and(|t| t.autopilot_state.stage == AutopilotStage::PushingPr);
        if !was_pushing || !self.autopilot_active_for_thread(slug, tid) {
            return;
        }
        self.autopilot_pause_for_human(slug, tid, format!("Auto-pilot could not push PR: {err}"), None);
    }

    /// Core deterministic evaluation and dispatch step. Always persists `ThreadMeta.autopilot_state`
    /// before dispatching any worker turn, Advisor review, rebase fetch, or PR push.
    pub(crate) fn autopilot_evaluate(&mut self, slug: &str, tid: &str, ctx: Option<AutopilotTurnCtx>) {
        let _ = self.autopilot_evaluate_step(slug, tid, ctx, false, &crate::git::base_moved_ahead);
    }

    fn autopilot_decide_for(&mut self, slug: &str, tid: &str, moved: BaseMoved<'_>) -> Option<(ThreadMeta, crate::model::Settings, Decision)> {
        let (project_active, eff, t, thread_busy, advisor_in_flight) = {
            let p = self.projects.get(slug)?;
            let t = p.threads.get(tid).cloned()?;
            let busy = p.live.get(tid).is_some_and(|l| l.in_turn || l.pending_turns > 0 || l.preparing)
                || p.rt.get(tid).is_some_and(|rt| rt.after_interrupt || !rt.held.is_empty() || !rt.outbox.is_empty() || rt.awaiting_answer);
            (p.meta.status == ProjectStatus::Active, self.eff(&p.meta), t, busy, p.advisors.contains_key(tid))
        };
        let (enabled, eligible_thread, key) = (is_effective_enabled(eff.autopilot, t.autopilot), is_eligible_thread(&t), (slug.to_owned(), tid.to_owned()));
        let head = t.git.head.clone().or_else(|| self.thread_head(slug, tid));
        let checks = self.store.checks_for_gate(slug, tid);
        let advisor = self.store.advisor(slug, tid);
        let pr_needs_push = eff.pull_requests && eligible_thread && !t.git.dirty && pr_needs_push_for(&t, head.as_deref());
        let active_check = enabled && project_active && eligible_thread && !thread_busy && !t.autopilot_state.paused_by_user;
        let advisor_done = advisor.as_ref().filter(|r| head.as_deref() == Some(r.head.as_str())).is_some_and(|r| r.status == ReviewStatus::Done);
        let check_base = active_check && advisor_done;
        let base_status = if check_base { autopilot_base_status(&t, head.as_deref(), eff.autopilot_rebase_policy, moved) } else { BaseStatus::Current };
        let eligibility = if !enabled { Eligibility::Disabled } else if !project_active { Eligibility::ProjectInactive } else if !eligible_thread { Eligibility::IneligibleThread } else { Eligibility::Eligible };
        let activity = if thread_busy { EvalActivity::ThreadBusy } else if self.rebase_fetching.contains(&key) { EvalActivity::RebaseInFlight } else if advisor_in_flight { EvalActivity::AdvisorInFlight } else if self.pr_in_flight.contains(&key) { EvalActivity::PrInFlight } else { EvalActivity::Idle };
        let pr = if eff.pull_requests { PrPolicy::Enabled { pr: t.pr.as_ref(), needs_push: pr_needs_push } } else { PrPolicy::Disabled };
        let advisor_running = advisor.as_ref().filter(|r| head.as_deref() == Some(r.head.as_str())).is_some_and(|r| r.status == ReviewStatus::Running);
        let need_vf = eligibility == Eligibility::Eligible && activity == EvalActivity::Idle && eff.autopilot_fix_verification
            && !t.autopilot_state.paused_by_user && t.autopilot_state.stage != AutopilotStage::CircuitTripped
            && head.is_some() && !advisor_running && autopilot::fix_verification_blocker(&checks, t.git.dirty, &pr).is_none();
        let verification_failures = if need_vf { self.cached_verification_failures(slug, tid) } else { Vec::new() };
        let decision = autopilot::decide(&EvalInputs {
            eligibility, activity, dirty: t.git.dirty, head: head.as_deref(), checks: &checks,
            fix_verification: eff.autopilot_fix_verification, verification_failures: &verification_failures,
            advisor: advisor.as_ref(), threshold: eff.autopilot_advisor_threshold, max_loops: eff.autopilot_max_loops,
            pr, rebase_policy: eff.autopilot_rebase_policy, base_status,
            state: &t.autopilot_state,
        });
        Some((t, eff, decision))
    }

    fn autopilot_dispatch_advisor_or_rebase(&mut self, slug: &str, tid: &str, eff: &crate::model::Settings, cap: u8, decision: Decision) -> AutopilotPrStep {
        let skip_note = |skipped_count: usize| {
            if skipped_count > 0 {
                format!(" ({} below {} threshold kept advisory in Review)", crate::words::plural(skipped_count, "note"), eff.autopilot_advisor_threshold.label())
            } else {
                String::new()
            }
        };
        match decision {
            Decision::AddressAdvisor { prompt, signature, matched_count, skipped_count } => {
                let loops = self.record_autopilot_dispatch(slug, tid, AutopilotStage::AddressingAdvisor, signature);
                self.stage_turn_telemetry(slug, tid, TurnPhase::AdvisorFix, "autopilot", Some(matched_count as u32));
                self.tr_note(slug, tid, format!("Auto-pilot ({loops}/{cap}): addressing {} from Advisor{}.", crate::words::plural(matched_count, "finding"), skip_note(skipped_count)));
                self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("Auto-pilot ({loops}/{cap}): fixing Advisor notes") });
                self.send_to_thread(slug, tid, &prompt);
                AutopilotPrStep::Other
            }
            Decision::RebaseAndAddressAdvisor { prompt, rebase_signature, advisor_signature, matched_count, skipped_count } => {
                if let Some((_, pred_title)) = self.land_queue_rebase_wait(slug, tid) {
                    let loops = self.record_autopilot_dispatch(slug, tid, AutopilotStage::AddressingAdvisor, advisor_signature);
                    self.stage_turn_telemetry(slug, tid, TurnPhase::AdvisorFix, "autopilot", Some(matched_count as u32));
                    let note = format!("Auto-pilot ({loops}/{cap}): addressing {} from Advisor{} (rebase waits for {pred_title}).", crate::words::plural(matched_count, "finding"), skip_note(skipped_count));
                    self.tr_note(slug, tid, note);
                    self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("Auto-pilot ({loops}/{cap}): fixing Advisor notes (rebase waits)") });
                    self.send_to_thread(slug, tid, &prompt);
                    return AutopilotPrStep::Other;
                }
                let (review_loops, rebase_loops) = self.record_autopilot_batched_dispatch(slug, tid, rebase_signature, advisor_signature);
                self.stage_turn_telemetry(slug, tid, TurnPhase::Rebase, "autopilot", Some(matched_count as u32));
                self.tr_note(slug, tid, format!("Auto-pilot (rebase {rebase_loops}/{cap}, review {review_loops}/{cap}): branch conflicts with base; batching rebase with {} from Advisor{}.", crate::words::plural(matched_count, "finding"), skip_note(skipped_count)));
                self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("Auto-pilot (rebase {rebase_loops}/{cap}): rebasing & fixing Advisor notes") });
                self.ask_rebase_with_origin(slug, tid, true, super::pr::RebaseNote::RequiredAdvisor(prompt));
                AutopilotPrStep::Rebased
            }
            Decision::AskRebase { signature, minor_notes_prompt, minor_notes_count } => {
                if let Some((_, pred_title)) = self.land_queue_rebase_wait(slug, tid) {
                    let note = format!("Waiting to rebase until {pred_title} merges (Land in order).");
                    self.tr_note(slug, tid, note.clone());
                    self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: note });
                    return AutopilotPrStep::Other;
                }
                let rebase_loops = self.record_autopilot_dispatch(slug, tid, AutopilotStage::Rebasing, signature);
                self.stage_turn_telemetry(slug, tid, TurnPhase::Rebase, "autopilot", None);
                let minor_tail = if minor_notes_count > 0 { format!(" (folding in {} optional Minor {})", minor_notes_count, if minor_notes_count == 1 { "note" } else { "notes" }) } else { String::new() };
                self.tr_note(slug, tid, format!("Auto-pilot (rebase {rebase_loops}/{cap}): branch conflicts with base; fetching and rebasing{minor_tail}."));
                self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("Auto-pilot (rebase {rebase_loops}/{cap}): rebasing onto base") });
                self.ask_rebase_with_origin(slug, tid, true, minor_notes_prompt.map_or(super::pr::RebaseNote::None, super::pr::RebaseNote::OptionalMinor));
                AutopilotPrStep::Rebased
            }
            Decision::Noop | Decision::Wait { .. } | Decision::VerifySafeguards { .. } | Decision::FixVerification { .. } | Decision::RunAdvisor | Decision::PushPr | Decision::ReadyToSign { .. } | Decision::PauseForHuman { .. } | Decision::PauseForPrAttention { .. } | Decision::PauseForPrTerminal { .. } | Decision::TripCircuit { .. } => AutopilotPrStep::Other,
        }
    }

    fn autopilot_enter_stage(&mut self, slug: &str, tid: &str, stage: AutopilotStage) {
        if let Some(tm) = self.thread_mut(slug, tid) {
            tm.autopilot_state.enter_hub_stage(stage);
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
    }

    fn autopilot_pause_terminal_pr(&mut self, slug: &str, tid: &str, t: &ThreadMeta, reason: String, deferred: Option<(PendingReport, bool)>, from_terminal_delta: bool) -> AutopilotPrStep {
        let already_reported = !from_terminal_delta && t.pr.as_ref().is_some_and(|pr| {
            let notice = match pr.state {
                crate::pr::PrState::Merged => Some(crate::pr::PrTerminalNotice::Merged),
                crate::pr::PrState::Closed => Some(crate::pr::PrTerminalNotice::Closed),
                crate::pr::PrState::Open | crate::pr::PrState::Draft => None,
            };
            notice.is_some_and(|n| t.pr_notices.notified_terminal.iter().any(|k| k == &n.dedup_key(pr.number)))
        });
        if already_reported {
            if t.autopilot_state.stage != AutopilotStage::PausedForHuman || t.autopilot_state.reason.as_deref() != Some(reason.as_str()) {
                if let Some(tm) = self.thread_mut(slug, tid) { tm.autopilot_state.pause_for_human(reason.clone()); }
                self.save_thread(slug, tid); self.emit_threads(slug); self.tr_note(slug, tid, reason);
            }
            if let Some((pending, urgent)) = deferred { self.push_report(slug, pending, urgent); }
        } else if self.autopilot_pause_for_human(slug, tid, reason, deferred) { return AutopilotPrStep::PausedTerminalReported; }
        AutopilotPrStep::Other
    }

    fn autopilot_evaluate_step(&mut self, slug: &str, tid: &str, mut ctx: Option<AutopilotTurnCtx>, from_terminal_delta: bool, moved: BaseMoved<'_>) -> AutopilotPrStep {
        if let Some(head) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| t.git.head.as_deref())
            && self.store.advisor(slug, tid).is_some_and(|r| r.status == ReviewStatus::Done && r.head != head)
        {
            self.carry_forward_on_clean_rebase(slug, tid);
        }
        let Some((t, eff, decision)) = self.autopilot_decide_for(slug, tid, moved) else { return AutopilotPrStep::Other };
        let cap = clamp_max_loops(eff.autopilot_max_loops);
        let deferred = ctx.as_mut().and_then(|c| c.deferred_report.take());

        match decision {
            Decision::Noop => {
                if let Some((pending, urgent)) = deferred {
                    self.push_report(slug, pending, urgent);
                }
            }
            Decision::Wait { stage } if t.autopilot_state.stage != stage => self.autopilot_enter_stage(slug, tid, stage),
            Decision::Wait { .. } => {}
            Decision::VerifySafeguards { prompt, signature } => {
                let pending_count = autopilot::pending_safeguards(&self.store.checks_for_gate(slug, tid), t.git.head.as_deref()).len() as u32;
                let is_rebase = signature.starts_with("rebase:");
                let loops = self.record_autopilot_dispatch(slug, tid, AutopilotStage::VerifyingSafeguards, signature);
                self.stage_turn_telemetry(slug, tid, TurnPhase::SafeguardVerify, "autopilot", Some(pending_count));
                let tag = if is_rebase { format!("rebase {loops}/{cap}") } else { format!("{loops}/{cap}") };
                self.tr_note(slug, tid, format!("Auto-pilot ({tag}): verifying open safeguards."));
                self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("Auto-pilot ({tag}): verifying safeguards") });
                self.send_to_thread(slug, tid, &prompt);
            }
            Decision::FixVerification { prompt, signature, failure_count } => {
                self.dispatch_fix_verification(slug, tid, cap, prompt, signature, failure_count);
            }
            Decision::RunAdvisor => {
                self.autopilot_enter_stage(slug, tid, AutopilotStage::RunningAdvisor);
                let (verify_receipt, snap_files) = ctx.map(|c| (c.verify_receipt, c.snap_files)).unwrap_or((None, Vec::new()));
                if let Err(why) = self.launch_autopilot_advisor(slug, tid, verify_receipt, snap_files) {
                    self.autopilot_pause_for_human(slug, tid, format!("Advisor review did not start: {why}"), deferred);
                }
            }
            d @ (Decision::AddressAdvisor { .. } | Decision::RebaseAndAddressAdvisor { .. } | Decision::AskRebase { .. }) => {
                return self.autopilot_dispatch_advisor_or_rebase(slug, tid, &eff, cap, d);
            }
            Decision::PushPr => {
                self.autopilot_enter_stage(slug, tid, AutopilotStage::PushingPr);
                if let Err(why) = self.open_pr_for_autopilot(slug, tid) { self.autopilot_pause_for_human(slug, tid, format!("Auto-pilot could not push PR: {why}"), deferred); }
            }
            Decision::ReadyToSign { head, skipped_advisory, base_stale } => self.autopilot_mark_ready(slug, tid, head, skipped_advisory, base_stale, deferred),
            Decision::PauseForHuman { reason } => { self.autopilot_pause_for_human(slug, tid, reason, deferred); }
            Decision::PauseForPrAttention { reason } => {
                if self.autopilot_pause_for_human(slug, tid, reason, deferred) { return AutopilotPrStep::PausedReported; }
            }
            Decision::PauseForPrTerminal { reason } => return self.autopilot_pause_terminal_pr(slug, tid, &t, reason, deferred, from_terminal_delta),
            Decision::TripCircuit { reason, signature } => self.autopilot_trip_circuit(slug, tid, reason, signature, deferred),
        }
        AutopilotPrStep::Other
    }

    pub(crate) fn record_autopilot_dispatch(&mut self, slug: &str, tid: &str, stage: AutopilotStage, signature: String) -> u8 {
        let is_rebase = stage == AutopilotStage::Rebasing || signature.starts_with("rebase:");
        let mut count = 0;
        if let Some(tm) = self.thread_mut(slug, tid) {
            tm.autopilot_state.record_dispatch(stage, signature);
            count = if is_rebase { tm.autopilot_state.rebase_loops } else { tm.autopilot_state.loops };
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        count
    }

    fn record_autopilot_batched_dispatch(&mut self, slug: &str, tid: &str, rebase_signature: String, advisor_signature: String) -> (u8, u8) {
        let mut counts = (0, 0);
        if let Some(tm) = self.thread_mut(slug, tid) {
            tm.autopilot_state.record_batched_dispatch(rebase_signature, advisor_signature);
            counts = (tm.autopilot_state.loops, tm.autopilot_state.rebase_loops);
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        counts
    }

    fn autopilot_mark_ready(&mut self, slug: &str, tid: &str, head: String, skipped_advisory: usize, base_stale: bool, deferred: Option<(PendingReport, bool)>) {
        let (title, pr_num, base, was_ready_same_head, prev_stale) = match self.projects.get(slug).and_then(|p| p.threads.get(tid)) {
            Some(t) => (
                t.title.clone(),
                t.pr.as_ref().filter(|pr| pr.is_live()).map(|pr| pr.number),
                t.base().unwrap_or("main").to_owned(),
                t.autopilot_state.stage == AutopilotStage::ReadyToSign && t.autopilot_state.ready_head.as_deref() == Some(head.as_str()),
                t.autopilot_state.base_stale,
            ),
            None => return,
        };
        if let Some(tm) = self.thread_mut(slug, tid) {
            tm.autopilot_state.mark_ready_with_stale(head, base_stale);
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);

        if base_stale && !prev_stale {
            self.record_pipeline(slug, PipelineEvent::new(tid, TurnPhase::Rebase, "autopilot_at_land", 0, PipelineOutcome::Skipped).with_cost(Some(0.0)));
        }
        if was_ready_same_head {
            if base_stale && !prev_stale {
                let note = match self.land_queue_rebase_wait(slug, tid) {
                    Some((_, pred_title)) => format!("Waiting to rebase onto `{base}` until {pred_title} merges (Land in order)."),
                    None => format!("Base `{base}` moved — rebase deferred until Land (At Land policy)."),
                };
                self.tr_note(slug, tid, note.clone());
                self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: note });
            }
            if let Some((pending, urgent)) = deferred {
                self.push_report(slug, pending, urgent);
            }
            return;
        }

        let landing_mode = self
            .projects
            .get(slug)
            .map_or(crate::model::PrLandingMode::default(), |p| self.eff(&p.meta).pr_landing_mode);
        let summary = ready_to_sign_summary(pr_num, landing_mode, &base, base_stale, skipped_advisory);
        self.tr_note(slug, tid, format!("{summary}."));
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: summary.clone() });
        self.conv_push(slug, ConvBody::Outcome(Outcome { text: summary.clone(), thread: tid.to_owned(), title: title.clone(), status: OutcomeStatus::Ready, told: Vec::new() }));
        let pending = match deferred {
            Some((mut rep, _)) => {
                rep.line.push_str(&format!("\n{summary}."));
                rep
            }
            None => PendingReport { tid: tid.to_owned(), title, kind: ReportKind::Done, line: format!("Thread {tid} finished Auto-pilot: {summary}."), error: String::new(), at: self.now() },
        };
        self.push_report(slug, pending, false);
    }

    pub(crate) fn autopilot_pause_for_human(&mut self, slug: &str, tid: &str, reason: String, deferred: Option<(PendingReport, bool)>) -> bool {
        self.autopilot_halt(slug, tid, reason, None, deferred)
    }

    pub(crate) fn autopilot_trip_circuit(&mut self, slug: &str, tid: &str, reason: String, signature: String, deferred: Option<(PendingReport, bool)>) {
        self.autopilot_halt(slug, tid, reason, Some(signature), deferred);
    }

    fn autopilot_halt(&mut self, slug: &str, tid: &str, reason: String, trip_sig: Option<String>, deferred: Option<(PendingReport, bool)>) -> bool {
        let Some((title, already_same)) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| {
            (t.title.clone(), t.autopilot_state.stage == AutopilotStage::PausedForHuman && t.autopilot_state.reason.as_deref() == Some(reason.as_str()))
        }) else { return false };
        if trip_sig.is_none() && already_same {
            if let Some((pending, urgent)) = deferred { self.push_report(slug, pending, urgent); }
            return false;
        }
        let is_trip = trip_sig.is_some();
        if let Some(tm) = self.thread_mut(slug, tid) {
            match trip_sig {
                Some(sig) => tm.autopilot_state.trip_circuit(reason.clone(), sig),
                None => tm.autopilot_state.pause_for_human(reason.clone()),
            }
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        self.tr_note(slug, tid, reason.clone());
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: reason.clone() });
        self.emit(UiEvent::Attention { slug: slug.to_owned() });
        // Keep `ReportKind::Done` (the thread's state is `ReadyForReview`, not `WaitingOnYou`,
        // so `checkin::settle` would drop `ReportKind::NeedsYou`), and pass `urgent = true` to
        // flush immediately without batching.
        let pending = match deferred {
            Some((mut rep, _)) => { rep.kind = ReportKind::Done; rep.line.push_str(&format!("\n{reason}")); rep }
            None => PendingReport {
                tid: tid.to_owned(), title, kind: ReportKind::Done,
                line: if is_trip { format!("Thread {tid} tripped the Auto-pilot circuit breaker: {reason}") } else { format!("Thread {tid} needs you: {reason}") },
                error: String::new(), at: self.now(),
            },
        };
        self.push_report(slug, pending, true);
        true
    }
}

fn ready_to_sign_summary(pr_num: Option<u64>, landing_mode: crate::model::PrLandingMode, base: &str, base_stale: bool, skipped_advisory: usize) -> String {
    let advisory_tail = if skipped_advisory > 0 {
        format!(" ({} advisory in Review)", crate::words::plural(skipped_advisory, "note"))
    } else {
        String::new()
    };
    let stale_tail = if base_stale { " · base moved (will rebase at Land)" } else { "" };
    match (pr_num, landing_mode) {
        (Some(n), crate::model::PrLandingMode::SignAndPushPr) => format!("Auto-pilot ready to sign & push PR #{n}{stale_tail}{advisory_tail}"),
        (None, crate::model::PrLandingMode::SignAndPushPr) => format!("Auto-pilot ready to sign & push PR{stale_tail}{advisory_tail}"),
        (Some(n), crate::model::PrLandingMode::SignAndMerge) => format!("Auto-pilot ready to sign & merge PR #{n}{stale_tail}{advisory_tail}"),
        (None, crate::model::PrLandingMode::SignAndMerge) => format!("Auto-pilot ready to sign & merge into {base}{stale_tail}{advisory_tail}"),
    }
}

fn is_eligible_thread(t: &ThreadMeta) -> bool {
    t.branch().is_some()
        && t.base_oid().is_some()
        && t.git.ahead > 0
        && !t.git.landed
        && !matches!(t.state.kind(), StateKind::Resolved | StateKind::Landing)
}

fn pr_needs_push_for(t: &ThreadMeta, head: Option<&str>) -> bool {
    let Some(h) = head.filter(|h| !h.is_empty()) else {
        return false;
    };
    match &t.pr {
        None => true,
        Some(pr) if pr.is_live() => {
            if pr.head.as_deref() == Some(h) {
                false
            } else if pr.head.is_some() {
                true
            } else {
                t.branch()
                    .is_some_and(|b| crate::pr::unpushed(std::path::Path::new(&t.cwd), b).map_or(true, |n| n > 0))
            }
        }
        Some(_) => false,
    }
}

fn autopilot_base_status(t: &ThreadMeta, head: Option<&str>, policy: autopilot::RebasePolicy, moved: BaseMoved<'_>) -> BaseStatus {
    match policy {
        autopilot::RebasePolicy::OnConflict => detect_conflict_sig(t, head).map_or_else(
            || if detect_base_moved(t, head, moved) { BaseStatus::Moved } else { BaseStatus::Current },
            BaseStatus::Conflicting,
        ),
        autopilot::RebasePolicy::AtLand => {
            let pr_conflict = t.pr.as_ref().filter(|p| p.is_live()).is_some_and(|pr| pr.mergeable == Some(Mergeable::Conflicting) && pr.head.as_deref().is_none_or(|ph| head == Some(ph)));
            if matches!(t.state, ThreadState::WaitingOnYou(Wait::MergeConflict { .. })) || pr_conflict || detect_base_moved(t, head, moved) { BaseStatus::Moved } else { BaseStatus::Current }
        }
    }
}

fn detect_base_moved(t: &ThreadMeta, head: Option<&str>, moved: BaseMoved<'_>) -> bool {
    let Some(head) = head.filter(|h| !h.is_empty()) else { return false };
    let Some(base) = t.base() else { return false };
    let worktree = std::path::Path::new(&t.cwd);
    worktree.is_dir() && moved(worktree, base, head)
}

fn detect_conflict_sig(t: &ThreadMeta, head: Option<&str>) -> Option<String> {
    let head = head.filter(|h| !h.is_empty())?;
    if matches!(t.state, ThreadState::WaitingOnYou(Wait::MergeConflict { .. })) {
        return Some(conflict_signature("local_merge", head));
    }
    // Only treat GitHub's `Conflicting` flag as current when `pr.head` matches local `head`;
    // after a rebase moves `head`, fall through to local `merge-tree` and push the new head.
    if let Some(pr) = t.pr.as_ref().filter(|p| p.is_live())
        && pr.mergeable == Some(Mergeable::Conflicting)
        && pr.head.as_deref().is_none_or(|ph| ph == head)
    {
        return Some(conflict_signature(&format!("pr-{}", pr.number), head));
    }
    let base = t.base()?;
    let worktree = std::path::Path::new(&t.cwd);
    if !worktree.is_dir() {
        return None;
    }
    let base_oid = crate::git::merge_conflict_with_base(worktree, base, head)?;
    Some(conflict_signature(&format!("base-{base_oid}"), head))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::land_queue::{LandQueueCandidate, compute as compute_land_queue};

    fn test_proj(meta: Project, threads: BTreeMap<String, ThreadMeta>, land_queue: crate::land_queue::LandQueuePlan) -> Proj {
        Proj {
            meta, conv: Vec::new(), threads, rt: HashMap::new(), live: HashMap::new(), queue: Vec::new(),
            coord: None, btw: None, btw_epoch: 0, improves: HashMap::new(), improve_epoch: 0, project_queries: HashMap::new(), project_query_epoch: 0,
            read_batch_in_flight: None, epoch: 0, seq: 0, turn_seq: 0, checkin: away::CheckIn::default(),
            stuck: None, curating: false, proactive_ideas_pending: false, proactive_ideas_gen: 0,
            shown_idea_lineage: HashMap::new(), curating_started: None, memory_seq: 0,
            memory_emit: MemoryEmitState::Idle, curating_inbox: 0, dream_retry: None, last_curated: 0,
            activity_sent: Vec::new(), stalls: watchdog::Stalls::default(), held: Vec::new(),
            handoffs: HashMap::new(), advisors: HashMap::new(), advisor_seq: 0,
            routing_closed_since_harvest: 0, routing_calibration: String::new(),
            routing_rules: String::new(), dispatched_keys: None, verification_cache: HashMap::new(),
            land_queue,
            schedules: crate::schedule::ProjectSchedules::default(),
            diagnostics: BTreeMap::new(),
            ai_diagnostics: HashMap::new(),
            dismissed_diagnostics: HashMap::new(),
            diagnostic_ai_seq: HashMap::new(),
        }
    }

    #[test]
    fn land_in_order_wait_never_enters_rebasing_or_spends_rebase_loops() {
        let dir = std::env::temp_dir().join(format!("loom-ap-lq-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut opts = HubOptions::new(dir.clone(), Box::new(|_| {}));
        opts.providers = Some(Vec::new());
        opts.tick = std::time::Duration::ZERO;
        opts.exclusive = false;
        let mut hub = Hub::new(opts, tx);

        let slug = "demo";
        let mut meta = Project {
            id: "p-1".into(), slug: slug.into(), name: "Demo".into(), status: ProjectStatus::Active,
            autopilot: Some(true), autopilot_rebase_policy: Some(autopilot::RebasePolicy::AtLand),
            land_in_order: true, ..Project::default()
        };
        meta.repos.push(Repo { name: "loom".into(), path: dir.to_string_lossy().into_owned(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() });
        let mut t1 = ThreadMeta { id: "t-0001".into(), title: "Small queue fix".into(), ..ThreadMeta::default() };
        t1.workspace = Workspace::Worktree { repo: "loom".into(), branch: "loom/t1".into(), base: "main".into(), base_oid: Some("aaa".into()) };
        let mut t2 = ThreadMeta { id: "t-0002".into(), title: "Big queue refactor".into(), ..ThreadMeta::default() };
        t2.workspace = Workspace::Worktree { repo: "loom".into(), branch: "loom/t2".into(), base: "main".into(), base_oid: Some("aaa".into()) };
        t2.autopilot_state.stage = AutopilotStage::ReadyToSign;
        let plan = compute_land_queue(&[
            LandQueueCandidate { tid: "t-0001".into(), title: "Small queue fix".into(), repo: "loom".into(), base: "main".into(), created: 1, pr_number: Some(1), conflicting: false, dirty: false, after: Vec::new(), files: vec!["src/queue.rs".into()] },
            LandQueueCandidate { tid: "t-0002".into(), title: "Big queue refactor".into(), repo: "loom".into(), base: "main".into(), created: 2, pr_number: Some(2), conflicting: true, dirty: false, after: Vec::new(), files: vec!["src/queue.rs".into(), "src/state.rs".into()] },
        ]);
        let eff = hub.eff(&meta);
        let threads = [("t-0001".into(), t1), ("t-0002".into(), t2)].into_iter().collect();
        hub.projects.insert(slug.into(), test_proj(meta, threads, plan));

        let step = hub.autopilot_dispatch_advisor_or_rebase(
            slug, "t-0002", &eff, 3,
            Decision::AskRebase { signature: "sig-1".into(), minor_notes_prompt: None, minor_notes_count: 0 },
        );
        assert_eq!(step, AutopilotPrStep::Other);
        let ap = &hub.projects[slug].threads["t-0002"].autopilot_state;
        assert_eq!(ap.stage, AutopilotStage::ReadyToSign, "waiting thread must not enter Rebasing");
        assert_eq!(ap.rebase_loops, 0, "waiting thread must not spend rebase_loops");
        assert_eq!(ap.last_rebase_sig, None, "waiting thread must not record rebase signature");

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn test_open_pr(number: u64) -> crate::pr::PullRequest {
        crate::pr::PullRequest {
            comments: Vec::new(),
            number, url: format!("https://github.com/derektraini/loom/pull/{number}"),
            state: crate::pr::PrState::Open, review: None, head: Some("deadbeef".into()),
            checked: 0, mergeable: None, base_ref: Some("main".into()), head_ref: None,
            failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0,
        }
    }

    fn test_wt_thread(id: &str, title: &str, state: ThreadState, cwd: &std::path::Path, pr: u64) -> ThreadMeta {
        let mut t = ThreadMeta {
            id: id.into(), title: title.into(), state,
            cwd: cwd.to_string_lossy().into_owned(), ..ThreadMeta::default()
        };
        t.workspace = Workspace::Worktree {
            repo: "loom".into(), branch: format!("loom/{id}"), base: "main".into(), base_oid: Some("aaa".into()),
        };
        t.git.ahead = 1;
        t.pr = Some(test_open_pr(pr));
        t
    }

    #[test]
    fn refresh_land_queue_excludes_missing_worktrees_and_resolved_threads() {
        let dir = std::env::temp_dir().join(format!("loom-ap-lq-filter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let existing_wt = dir.join("wt-valid");
        std::fs::create_dir_all(&existing_wt).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut opts = HubOptions::new(dir.clone(), Box::new(|_| {}));
        opts.providers = Some(Vec::new());
        opts.tick = std::time::Duration::ZERO;
        opts.exclusive = false;
        let mut hub = Hub::new(opts, tx);

        let slug = "demo";
        let meta = Project { id: "p-1".into(), slug: slug.into(), name: "Demo".into(), status: ProjectStatus::Active, ..Project::default() };
        let threads = [
            ("t-0004".into(), test_wt_thread("t-0004", "Update STATUS.md", ThreadState::Resolved { at: Some(10), why: "Merged".into() }, &existing_wt, 11)),
            ("t-0005".into(), test_wt_thread("t-0005", "Deleted worktree", ThreadState::from(StateKind::ReadyForReview), &dir.join("wt-deleted"), 12)),
            ("t-0006".into(), test_wt_thread("t-0006", "Active PR", ThreadState::from(StateKind::ReadyForReview), &existing_wt, 13)),
        ].into_iter().collect();
        hub.projects.insert(slug.into(), test_proj(meta, threads, crate::land_queue::LandQueuePlan::default()));

        hub.refresh_land_queue(slug);
        let plan = &hub.projects[slug].land_queue;
        assert!(!plan.is_visible(), "fewer than 2 valid candidates must keep Land queue hidden");
        assert_eq!(plan.candidate_count, 1, "only the active thread with an existing worktree should count");
        assert!(plan.order.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn base_check_hub(dir: &std::path::Path, policy: autopilot::RebasePolicy) -> (Hub, Project) {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut opts = HubOptions::new(dir.join("home"), Box::new(|_| {}));
        opts.providers = Some(Vec::new());
        opts.tick = std::time::Duration::ZERO;
        opts.exclusive = false;
        let hub = Hub::new(opts, tx);
        let mut meta = Project { id: "p-1".into(), slug: "demo".into(), name: "Demo".into(), status: ProjectStatus::Active, autopilot: Some(true), autopilot_rebase_policy: Some(policy), ..Project::default() };
        meta.repos.push(Repo { name: "loom".into(), path: dir.join("repo").to_string_lossy().into_owned(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() });
        (hub, meta)
    }

    /// Eight ready siblings in one project, a few of them odd. For each rebase policy, every decision made with the
    /// shared base check equals the one made with a check per thread, and the real pass stores that decision.
    #[test]
    fn siblings_get_the_same_decision_from_the_shared_base_check() {
        use crate::git::{self, tests::init_repo};
        let run = |d: &std::path::Path, args: &[&str]| {
            let o = git::git(d, args).unwrap();
            assert!(o.ok, "git {args:?}: {}", o.stderr);
            o.stdout.trim().to_owned()
        };
        for policy in autopilot::RebasePolicy::ALL {
            let dir = crate::store::temp_home("ap-shared-base");
            let repo = dir.join("repo");
            init_repo(&repo);
            let (mut hub, meta) = base_check_hub(&dir, policy);
            let slug = "demo";
            let commit = |d: &std::path::Path, file: &str, body: &str| {
                std::fs::write(d.join(file), body).unwrap();
                run(d, &["add", "-A"]);
                run(d, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", file]);
                run(d, &["rev-parse", "HEAD"])
            };
            let (mut threads, mut heads) = (BTreeMap::new(), Vec::new());
            for i in 0..8 {
                let id = format!("t-000{i}");
                let wt = dir.join(&id);
                git::worktree_add(&repo, &format!("loom/{id}"), &wt, &run(&repo, &["rev-parse", "main"])).unwrap();
                // Sibling 1 conflicts with what lands below; the others add their own file.
                let head = if i == 1 { commit(&wt, "README.md", "mine\n") } else { commit(&wt, &format!("f{i}.txt"), "x\n") };
                heads.push((wt, head));
                threads.insert(id.clone(), test_wt_thread(&id, "Sibling", ThreadState::from(StateKind::ReadyForReview), &heads[i].0, 1));
            }
            commit(&repo, "README.md", "landed\n");
            run(&heads[2].0, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "merge", "-q", "--no-edit", "main"]);
            heads[2].1 = run(&heads[2].0, &["rev-parse", "HEAD"]);
            run(&heads[3].0, &["checkout", "-q", "--detach"]);
            run(&repo, &["update-ref", "-d", "refs/heads/loom/t-0003"]);
            std::fs::write(heads[4].0.join(".git"), "gitdir: /nonexistent/loom\n").unwrap();
            std::fs::remove_dir_all(&heads[5].0).unwrap();
            for (i, t) in threads.values_mut().enumerate() {
                t.pr = None;
                t.git.head = Some(heads[i].1.clone());
                t.autopilot_state.mark_ready(heads[i].1.clone());
                let rec: AdvisorRecord = serde_json::from_value(serde_json::json!({"head": heads[i].1, "status": "done", "verdict": "clean", "provider": "pi", "model": "haiku", "effort": "low", "started": 1, "finished": 2})).unwrap();
                hub.store.save_advisor(slug, &t.id, &rec).unwrap();
            }
            hub.projects.insert(slug.into(), test_proj(meta, threads, crate::land_queue::LandQueuePlan::default()));

            let refs: Vec<String> = (0..8).map(|i| format!("refs/heads/loom/t-000{i}")).collect();
            let many = git::base_moved_ahead_many(&repo, "main", &refs);
            let mut stale = Vec::new();
            for i in 0..8 {
                let tid = format!("t-000{i}");
                let one = hub.autopilot_decide_for(slug, &tid, &git::base_moved_ahead).unwrap().2;
                assert_eq!(hub.autopilot_decide_for(slug, &tid, &many).unwrap().2, one, "{policy:?} {tid}");
                stale.push(matches!(one, Decision::ReadyToSign { base_stale: true, .. }));
            }
            if policy == autopilot::RebasePolicy::AtLand {
                // 2 has the base; git cannot read 4; 5 has no folder.
                assert_eq!(stale, [true, true, false, true, false, false, true, true]);
                hub.on_base_moved_for_siblings(slug, "loom", "main", Some("t-0007"));
                let got: Vec<bool> = hub.projects[slug].threads.values().map(|t| t.autopilot_state.base_stale).collect();
                assert_eq!(got, [true, true, false, true, false, false, true, false], "the landed thread itself is left out");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
