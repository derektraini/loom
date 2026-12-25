//! Hub scheduler, IOKit sleep-safe park/resume, budget/failure guardrails, and quiet digest routing.

use super::*;
use crate::schedule::{
    PausedSleepThread, SLEEP_HALT_REASON, ScheduleDigestEntry, ScheduleDigestKind, ScheduleOp,
    ScheduleOutcome, SchedulePauseReason, ScheduleScope, ScheduledJob, ScheduledJobDraft,
    SleepCheckpoint, WAKE_RESUME_NUDGE,
};
use crate::thread_fsm::Ev;

/// Bounded monotonic grace for a worker to answer a sleep interrupt before `force_stop` clears it.
pub(crate) const SLEEP_INTERRUPT_GRACE: Duration = Duration::from_secs(2);

/// Outcome passed from `threads.rs` when a scheduled thread's turn settles.
pub(crate) enum ScheduledTurnEnd {
    Completed { summary: String, clean: bool, has_changes: bool, has_decision: bool, needs_input: bool },
    BudgetParked { spent_usd: f64, cap_usd: f64 },
    Failed { error: String },
    Interrupted,
}

impl Hub {
    pub(crate) fn emit_schedules(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug) {
            self.emit(UiEvent::Schedules { slug: slug.to_owned(), schedules: p.schedules.clone() });
        }
    }

    pub(crate) fn save_and_emit_schedules(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug)
            && let Err(e) = self.store.save_schedules(slug, &p.schedules)
        {
            self.toast(format!("Could not save schedules: {e}"));
        }
        self.emit_schedules(slug);
    }

    /// True if `slug` already has a scheduled thread holding a worker slot or actively running.
    pub(crate) fn scheduled_slot_busy(&self, slug: &str) -> bool {
        let Some(p) = self.projects.get(slug) else { return false };
        p.threads.values().any(|t| {
            t.is_scheduled()
                && (p.live.get(&t.id).is_some_and(|l| l.holds_slot())
                    || self.awaits_answer(slug, &t.id)
                    || matches!(t.state.kind(), StateKind::Working | StateKind::Landing))
        })
    }

    /// True if any interactive (non-scheduled) thread in `slug` is queued waiting for a slot.
    pub(crate) fn has_queued_interactive(&self, slug: &str) -> bool {
        self.projects.get(slug).is_some_and(|p| {
            p.threads.values().any(|t| !t.is_scheduled() && t.state.kind() == StateKind::Queued)
        })
    }

    /// True when `slug`'s configured quiet notification hours cover `now`.
    pub(crate) fn in_schedule_quiet_hours(&self, slug: &str, now: i64) -> bool {
        self.projects.get(slug).is_some_and(|p| p.schedules.guardrails.quiet_hours.is_quiet_at(now))
    }

    /// Emit an OS notification for a scheduled escalation only outside quiet hours.
    fn emit_scheduled_notify(&self, slug: &str, kind: NotifyKind, title: String, body: String) {
        if self.in_schedule_quiet_hours(slug, self.now()) {
            return;
        }
        self.emit(UiEvent::Notify { slug: slug.to_owned(), kind, title, body });
    }

    pub(crate) fn cmd_schedule(&mut self, slug: &str, op: ScheduleOp, key: Option<&str>) {
        if !self.projects.contains_key(slug) {
            return;
        }
        let now = self.now();
        let mut should_dispatch = false;
        let err = match op {
            ScheduleOp::Upsert(draft) => self.upsert_schedule_job(slug, draft, now),
            ScheduleOp::Delete { job_id } => {
                if let Some(p) = self.projects.get_mut(slug) {
                    p.schedules.jobs.retain(|j| j.id != job_id);
                }
                Ok(())
            }
            ScheduleOp::SetPaused { job_id, paused } => {
                self.set_schedule_paused(slug, &job_id, paused, now);
                Ok(())
            }
            ScheduleOp::RunNow { job_id } => {
                should_dispatch = self.queue_manual_schedule(slug, &job_id, now);
                Ok(())
            }
            ScheduleOp::UpdateGuardrails(g) => {
                self.update_schedule_guardrails(slug, g, now);
                Ok(())
            }
        };
        if let Err(msg) = err {
            if let Some(k) = key {
                self.emit(UiEvent::WriteError { key: k.to_owned(), message: msg });
            } else {
                self.toast(msg);
            }
            return;
        }
        self.save_and_emit_schedules(slug);
        if let Some(k) = key {
            self.emit(UiEvent::WriteOk { key: k.to_owned() });
        }
        if should_dispatch {
            self.dispatch_scheduled(slug);
        }
    }

    fn upsert_schedule_job(&mut self, slug: &str, draft: ScheduledJobDraft, now: i64) -> Result<(), String> {
        let name = clip(draft.name.trim(), 80);
        let prompt = draft.prompt.trim().to_owned();
        if name.is_empty() {
            return Err("Schedule name cannot be empty.".into());
        }
        if prompt.is_empty() {
            return Err("Schedule prompt cannot be empty.".into());
        }
        let Some(p) = self.projects.get_mut(slug) else { return Err("Project not found.".into()) };
        p.schedules.roll_month_if_needed(now);
        if let Some(id) = draft.id.as_deref()
            && let Some(job) = p.schedules.jobs.iter_mut().find(|j| j.id == id)
        {
            let preset_changed = job.preset != draft.preset;
            job.name = name;
            job.prompt = prompt;
            job.preset = draft.preset;
            job.scope = draft.scope;
            job.catch_up = draft.catch_up;
            if preset_changed || job.next_run_at <= now {
                job.next_run_at = job.preset.next_fire_after(now);
            }
            return Ok(());
        }
        let base = format!("sched-{}", crate::model::slugify_words(&name, 20));
        let mut id = base.clone();
        let mut suffix = 2u32;
        while p.schedules.jobs.iter().any(|j| j.id == id) {
            id = format!("{base}-{suffix}");
            suffix += 1;
        }
        let next_run_at = draft.preset.next_fire_after(now);
        p.schedules.jobs.push(ScheduledJob {
            id,
            name,
            prompt,
            preset: draft.preset,
            scope: draft.scope,
            catch_up: draft.catch_up,
            next_run_at,
            ..ScheduledJob::default()
        });
        Ok(())
    }

    fn set_schedule_paused(&mut self, slug: &str, job_id: &str, paused: bool, now: i64) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let Some(job) = p.schedules.jobs.iter_mut().find(|j| j.id == job_id) else { return };
        job.paused = paused;
        if paused {
            job.pause_reason = Some(SchedulePauseReason::User);
            job.queued_due_at = None;
            job.pending_manual = false;
        } else {
            job.pause_reason = None;
            job.consecutive_failures = 0;
            if job.next_run_at <= now {
                job.next_run_at = job.preset.next_fire_after(now);
            }
        }
    }

    fn queue_manual_schedule(&mut self, slug: &str, job_id: &str, now: i64) -> bool {
        let Some(p) = self.projects.get_mut(slug) else { return false };
        let Some(job) = p.schedules.jobs.iter_mut().find(|j| j.id == job_id) else { return false };
        // Single manual override: preserve `paused` and `pause_reason` so recurring triggers never silently re-arm.
        job.pending_manual = true;
        job.queued_due_at = Some(now);
        true
    }

    fn update_schedule_guardrails(&mut self, slug: &str, guardrails: crate::schedule::ScheduleGuardrails, now: i64) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.schedules.roll_month_if_needed(now);
        p.schedules.guardrails = guardrails.clamped();
        let cap = p.schedules.guardrails.monthly_cap_usd;
        if p.schedules.month_spend_usd + 1e-9 < cap {
            for job in &mut p.schedules.jobs {
                if matches!(job.pause_reason, Some(SchedulePauseReason::MonthlyBudget { .. })) {
                    job.paused = false;
                    job.pause_reason = None;
                    if job.next_run_at <= now {
                        job.next_run_at = job.preset.next_fire_after(now);
                    }
                }
            }
        }
    }

    /// Reconcile persisted `job.active_tid` on project load so a crash/quit mid-run never wedges a job.
    pub(crate) fn reconcile_schedules_on_load(&mut self, slug: &str) {
        let changed = self.projects.get_mut(slug).is_some_and(|p| {
            let mut dirty = false;
            for job in &mut p.schedules.jobs {
                let Some(tid) = job.active_tid.as_deref() else { continue };
                let still_active = p.threads.get(tid).is_some_and(|t| {
                    matches!(t.state.kind(), StateKind::Queued | StateKind::Working | StateKind::Landing)
                });
                if !still_active {
                    job.active_tid = None;
                    job.pending_manual = false;
                    dirty = true;
                }
            }
            dirty
        });
        if changed {
            self.save_and_emit_schedules(slug);
        }
    }

    /// Reconcile any leftover `sleep_checkpoint.json` on cold launch: old process sessions cannot be
    /// resumed across a full quit/crash, so clear stale checkpoints and coalesce missed fires cleanly.
    pub(crate) fn reconcile_sleep_checkpoint_on_startup(&mut self) {
        if self.store.load_sleep_checkpoint().is_none() {
            return;
        }
        self.sleep_checkpoint = None;
        self.wake_resume_at = None;
        self.store.clear_sleep_checkpoint();
        let now = self.now();
        let slugs: Vec<String> = self.projects.keys().cloned().collect();
        for slug in slugs {
            let coalesced = self.projects.get_mut(&slug).map_or(0, |p| {
                if p.meta.status == ProjectStatus::Active { p.schedules.apply_wake(now) } else { 0 }
            });
            if coalesced > 0 {
                self.save_and_emit_schedules(&slug);
            }
        }
    }

    /// Clear `job.active_tid` if a scheduled thread leaves active flight outside `finalize_ended_turn`
    /// (for example stopped while queued, manually resolved, or force-stopped).
    pub(crate) fn clear_schedule_active_tid(&mut self, slug: &str, tid: &str) {
        if self.is_sleep_paused(slug, tid) {
            return;
        }
        let changed = self.projects.get_mut(slug).is_some_and(|p| {
            let mut dirty = false;
            for job in &mut p.schedules.jobs {
                if job.active_tid.as_deref() == Some(tid) {
                    job.active_tid = None;
                    job.pending_manual = false;
                    dirty = true;
                }
            }
            dirty
        });
        if changed {
            self.save_and_emit_schedules(slug);
            self.dispatch_scheduled(slug);
        }
    }

    /// Tightest live USD ceiling for a scheduled thread (`LOOM_MAX_BUDGET_USD`), clamping both the
    /// remaining per-run cap and remaining monthly cap (unless manual `Run now`) plus app config cap.
    pub(crate) fn effective_scheduled_budget_usd(&self, slug: &str, tid: &str) -> Option<f64> {
        let p = self.projects.get(slug)?;
        let t = p.threads.get(tid)?;
        let job_id = t.schedule_job_id.as_deref()?;
        let g = &p.schedules.guardrails;
        let manual = p.schedules.jobs.iter().find(|j| j.id == job_id).is_some_and(|j| j.pending_manual);
        let run_rem = (g.per_run_cap_usd - t.run_spend_usd).max(0.01);
        let mut cap = run_rem;
        if !manual {
            let mo_rem = (g.monthly_cap_usd - p.schedules.month_spend_usd).max(0.01);
            cap = cap.min(mo_rem);
        }
        if let Some(app_cap) = self.cfg.max_budget_usd {
            cap = cap.min(app_cap);
        }
        Some(cap)
    }

    /// Periodic scheduler tick for one project: collect due triggers and launch at most 1 when free.
    pub(crate) fn tick_schedules(&mut self, slug: &str, now: i64) {
        if self.sleep_checkpoint.is_some() {
            return;
        }
        let changed = self.projects.get_mut(slug).is_some_and(|p| {
            p.meta.status == ProjectStatus::Active && p.schedules.collect_due(now)
        });
        if changed {
            self.save_and_emit_schedules(slug);
        }
        self.dispatch_scheduled(slug);
    }

    /// Launch at most one due scheduled job for `slug`, strictly yielding to interactive threads
    /// and enforcing the max-1-scheduled-slot and monthly-budget guardrails.
    pub(crate) fn dispatch_scheduled(&mut self, slug: &str) {
        if !self.probe_state.ready || self.stopping || self.sleep_checkpoint.is_some() {
            return;
        }
        let Some(p) = self.projects.get(slug) else { return };
        if p.meta.status != ProjectStatus::Active || p.meta.freeze_new_threads {
            return;
        }
        let next_idx = p
            .schedules
            .jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| (!j.paused || j.pending_manual) && j.active_tid.is_none() && j.queued_due_at.is_some())
            .min_by_key(|(_, j)| (!j.pending_manual, j.queued_due_at.unwrap_or(i64::MAX)))
            .map(|(i, _)| i);
        let Some(idx) = next_idx else { return };
        // The slot checks read every thread of every project, so they run only once a job is due:
        // the hub calls this for each project on every tick.
        if self.scheduled_slot_busy(slug) || self.has_queued_interactive(slug) || !self.has_slot_for(slug, "") {
            return;
        }
        self.launch_scheduled_job(slug, idx);
    }

    fn launch_scheduled_job(&mut self, slug: &str, idx: usize) {
        let now = self.now();
        let (job_id, name, prompt, scope, manual) = {
            let Some(p) = self.projects.get_mut(slug) else { return };
            p.schedules.roll_month_if_needed(now);
            let job = &p.schedules.jobs[idx];
            if !job.pending_manual && p.schedules.month_spend_usd + 1e-9 >= p.schedules.guardrails.monthly_cap_usd {
                if p.schedules.enforce_monthly_cap() > 0 {
                    self.save_and_emit_schedules(slug);
                    self.emit(UiEvent::Attention { slug: slug.to_owned() });
                }
                return;
            }
            (job.id.clone(), job.name.clone(), job.prompt.clone(), job.scope.clone(), job.pending_manual)
        };
        let (repo, kind) = match &scope {
            ScheduleScope::Research => (None, Some(ThreadKind::Research)),
            ScheduleScope::Worktree { repo } => {
                let target = repo
                    .clone()
                    .or_else(|| self.projects.get(slug).and_then(|p| p.meta.repos.first().map(|r| r.name.clone())));
                match target {
                    Some(r) => (Some(r), Some(ThreadKind::Code)),
                    None => (None, Some(ThreadKind::Research)),
                }
            }
        };
        if let Some(p) = self.projects.get_mut(slug)
            && let Some(job) = p.schedules.jobs.iter_mut().find(|j| j.id == job_id)
        {
            job.queued_due_at = None;
            job.last_run_at = Some(now);
        }
        let tid = self.create_thread(
            slug,
            threads::NewThread { repo: repo.as_deref(), kind, ..threads::NewThread::new(&name, &prompt, ThreadOrigin::Scheduled) },
        );
        if let Some(tid) = tid {
            if let Some(t) = self.thread_mut(slug, &tid) {
                t.schedule_job_id = Some(job_id.clone());
                t.quiet = true;
                t.run_spend_usd = 0.0;
            }
            self.save_thread(slug, &tid);
            if let Some(p) = self.projects.get_mut(slug)
                && let Some(job) = p.schedules.jobs.iter_mut().find(|j| j.id == job_id)
            {
                job.active_tid = Some(tid);
                job.pending_manual = manual;
            }
            self.emit_threads(slug);
        }
        self.save_and_emit_schedules(slug);
    }

    // ---- IOKit sleep-safe park / wake resume ------------------------------------------------

    /// `Command::SystemWillSleep` / IOKit `kIOMessageSystemWillSleep`:
    /// Gracefully interrupt in-flight sessions (arming a bounded force-stop deadline), merge any
    /// unsent entries from a prior sleep checkpoint, persist atomically, release `caffeinate`, and
    /// immediately ack IOKit so sleep never hangs.
    pub(crate) fn on_system_will_sleep(&mut self, ack: Option<Sender<()>>) {
        let now = self.now();
        let deadline = self.mono_now() + SLEEP_INTERRUPT_GRACE;
        let mut paused_threads: Vec<PausedSleepThread> = self
            .sleep_checkpoint
            .take()
            .map(|cp| cp.paused_threads.into_iter().filter(|e| !e.nudge_sent).collect())
            .unwrap_or_default();
        let slugs: Vec<String> = self.projects.keys().cloned().collect();
        for slug in slugs {
            let Some(p) = self.projects.get_mut(&slug) else { continue };
            let mut tids: Vec<String> = p.live.iter().filter(|(_, l)| l.in_turn).map(|(tid, _)| tid.clone()).collect();
            tids.sort();
            for tid in tids {
                let Some(t) = p.threads.get(&tid).cloned() else { continue };
                let Some(live) = p.live.get_mut(&tid) else { continue };
                let progress = if live.progress_at > 0 { live.progress_at } else { live.turn_started.max(now) };
                if !paused_threads.iter().any(|e| e.slug == slug && e.tid == tid) {
                    paused_threads.push(PausedSleepThread {
                        slug: slug.clone(),
                        tid: tid.clone(),
                        job_id: t.schedule_job_id.clone(),
                        native_session_id: t.native_session_id.clone(),
                        provider: t.provider.clone(),
                        progress_at_before_sleep: progress,
                        turn_started_before_sleep: live.turn_started,
                        nudge_sent: false,
                    });
                }
                live.stop_deadline = Some(deadline);
                if let Some(s) = live.session.as_mut() {
                    let _ = s.interrupt();
                }
            }
        }
        let cp = SleepCheckpoint { slept_at_unix: now, paused_threads };
        if let Err(e) = self.store.save_sleep_checkpoint(&cp) {
            self.toast(format!("Could not save sleep checkpoint: {e}"));
        }
        self.sleep_checkpoint = Some(cp);
        self.wake_resume_at = None;
        if let Some(mut c) = self.caffeinate.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Some(tx) = ack {
            let _ = tx.send(());
        }
    }

    /// `Command::SystemDidWake` / IOKit `kIOMessageSystemHasPoweredOn`:
    /// 1. Subtract sleep duration from every live thread's wall-clock stall timestamps (0 false stalls).
    /// 2. Coalesce N missed schedule triggers into at most 1 catch-up trigger per active job.
    /// 3. Arm single-nudge resume for sleep-paused `pi` sessions (never re-sending the prompt).
    pub(crate) fn on_system_did_wake(&mut self) {
        let now = self.now();
        if self.sleep_checkpoint.is_none() {
            self.sleep_checkpoint = self.store.load_sleep_checkpoint();
        }
        let slept_secs = self.sleep_checkpoint.as_ref().map_or(0, |cp| (now - cp.slept_at_unix).max(0));
        if slept_secs > 0 {
            self.shift_stall_clocks(slept_secs, now);
        }
        let slugs: Vec<String> = self.projects.keys().cloned().collect();
        for slug in &slugs {
            let coalesced = self.projects.get_mut(slug).map_or(0, |p| {
                if p.meta.status == ProjectStatus::Active { p.schedules.apply_wake(now) } else { 0 }
            });
            if coalesced > 0 || slept_secs > 0 {
                self.save_and_emit_schedules(slug);
            }
        }
        let has_pending = self
            .sleep_checkpoint
            .as_ref()
            .is_some_and(|cp| cp.paused_threads.iter().any(|t| !t.nudge_sent));
        if has_pending {
            let target = self.mono_now() + self.wake_backoff;
            self.wake_resume_at = Some(target);
            if self.wake_backoff.is_zero() {
                self.flush_wake_resumes();
            }
        } else {
            self.sleep_checkpoint = None;
            self.wake_resume_at = None;
            self.store.clear_sleep_checkpoint();
            for slug in &slugs {
                self.dispatch_scheduled(slug);
            }
        }
    }

    /// Shift all wall-clock stall timestamps forward by `slept_secs` so `watch_stalls()` never
    /// counts macOS sleep time as a stalled thread.
    fn shift_stall_clocks(&mut self, slept_secs: i64, now: i64) {
        for p in self.projects.values_mut() {
            for live in p.live.values_mut() {
                if live.progress_at > 0 {
                    live.progress_at = live.progress_at.saturating_add(slept_secs).min(now);
                }
                if live.turn_started > 0 {
                    live.turn_started = live.turn_started.saturating_add(slept_secs).min(now);
                }
                if live.last_event > 0 {
                    live.last_event = live.last_event.saturating_add(slept_secs).min(now);
                }
                if live.action_since > 0 {
                    live.action_since = live.action_since.saturating_add(slept_secs).min(now);
                }
                for cmd in &mut live.running {
                    cmd.started_at = cmd.started_at.saturating_add(slept_secs).min(now);
                }
                if let Some(wait) = &mut live.planned_wait {
                    wait.until = wait.until.saturating_add(slept_secs);
                }
            }
            if p.stalls.last_scan > 0 {
                p.stalls.last_scan = p.stalls.last_scan.saturating_add(slept_secs).min(now);
            }
        }
    }

    /// Send at most ONE app-written resume nudge per sleep-paused session once the wake backoff
    /// elapses and the interrupted turn has settled. Persists `nudge_sent = true` before sending.
    pub(crate) fn flush_wake_resumes(&mut self) {
        let Some(at) = self.wake_resume_at else { return };
        if self.mono_now() < at {
            return;
        }
        let Some(mut cp) = self.sleep_checkpoint.take() else {
            self.wake_resume_at = None;
            return;
        };
        let mut still_waiting = false;
        let mut to_nudge: Vec<(String, String)> = Vec::new();
        for entry in &mut cp.paused_threads {
            if entry.nudge_sent {
                continue;
            }
            let alive_in_turn = self
                .projects
                .get(&entry.slug)
                .and_then(|p| p.live.get(&entry.tid))
                .is_some_and(|l| l.in_turn);
            if alive_in_turn {
                still_waiting = true;
                continue;
            }
            entry.nudge_sent = true;
            // Only nudge threads STILL halted by macOS sleep (skip completed, user-stopped, or redirected threads).
            let still_sleep_halted = self.projects.get(&entry.slug).is_some_and(|p| {
                p.meta.status == ProjectStatus::Active
                    && p.threads.get(&entry.tid).is_some_and(|t| matches!(&t.state, ThreadState::Stopped { why } if why == SLEEP_HALT_REASON))
                    && p.rt.get(&entry.tid).is_none_or(|rt| rt.outbox.is_empty())
            });
            if still_sleep_halted {
                to_nudge.push((entry.slug.clone(), entry.tid.clone()));
            }
        }
        // Persist-first idempotency: mark `nudge_sent = true` on disk BEFORE delivering the nudge.
        let all_done = cp.paused_threads.iter().all(|e| e.nudge_sent);
        if all_done && !still_waiting {
            self.wake_resume_at = None;
            self.store.clear_sleep_checkpoint();
        } else {
            let _ = self.store.save_sleep_checkpoint(&cp);
            self.sleep_checkpoint = Some(cp);
        }
        for (slug, tid) in to_nudge {
            if self.projects.get(&slug).is_some_and(|p| p.meta.status == ProjectStatus::Active && p.threads.contains_key(&tid)) {
                self.tr_note(&slug, &tid, "Resumed after Mac woke from sleep.");
                self.send_to_thread(&slug, &tid, WAKE_RESUME_NUDGE);
            }
        }
        if all_done && !still_waiting {
            let slugs: Vec<String> = self.projects.keys().cloned().collect();
            for slug in slugs {
                self.dispatch_scheduled(&slug);
            }
        }
    }

    /// True when `(slug, tid)` was gracefully interrupted by `SystemWillSleep`.
    pub(crate) fn is_sleep_paused(&self, slug: &str, tid: &str) -> bool {
        self.sleep_checkpoint.as_ref().is_some_and(|cp| {
            cp.paused_threads.iter().any(|e| e.slug == slug && e.tid == tid && !e.nudge_sent)
        })
    }

    // ---- Cost accounting & turn settlement --------------------------------------------------

    /// Live mid-turn incremental spend handler (`AgentEvent::CostProgress`): enforces per-run and
    /// monthly ceilings while the turn is still running without mutating `t.cost_checkpoint_usd`
    /// (so `usage.jsonl` logs the full turn cost once on `TurnEnded`).
    pub(crate) fn on_scheduled_cost_progress(&mut self, slug: &str, tid: &str, cost_total_usd: f64) {
        if !cost_total_usd.is_finite() || cost_total_usd <= 0.0 {
            return;
        }
        let incremental = {
            let Some(p) = self.projects.get_mut(slug) else { return };
            let Some(t) = p.threads.get(tid) else { return };
            if !t.is_scheduled() {
                return;
            }
            let cp = t.cost_checkpoint_usd;
            let turn_so_far = if cost_total_usd + 1e-12 >= cp { (cost_total_usd - cp).max(0.0) } else { cost_total_usd };
            let rt = p.rt.entry(tid.to_owned()).or_default();
            let inc = (turn_so_far - rt.telemetry.mid_turn_cost_booked).max(0.0);
            rt.telemetry.mid_turn_cost_booked += inc;
            inc
        };
        if incremental <= 0.0 {
            return;
        }
        let Some((spent, cap)) = self.record_scheduled_cost(slug, tid, Some(incremental)) else { return };
        let deadline = self.mono_now() + super::STOP_GRACE;
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.rt.entry(tid.to_owned()).or_default().telemetry.budget_parked = Some((spent, cap));
        if let Some(live) = p.live.get_mut(tid)
            && live.in_turn
            && let Some(s) = live.session.as_mut()
        {
            if s.interrupt().is_err() {
                self.force_stop(slug, tid);
            } else {
                live.stop_deadline = Some(deadline);
            }
        }
    }

    /// Record delta USD spend from `usage::cost_delta` for a scheduled thread.
    /// Returns `Some((spent_usd, cap_usd))` when either the per-run cap or (non-manual) monthly cap is reached.
    pub(crate) fn record_scheduled_cost(&mut self, slug: &str, tid: &str, delta_usd: Option<f64>) -> Option<(f64, f64)> {
        let now = self.now();
        let delta = delta_usd.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
        let p = self.projects.get_mut(slug)?;
        let t = p.threads.get_mut(tid)?;
        if !t.is_scheduled() {
            return None;
        }
        let manual = t.schedule_job_id.as_deref().is_some_and(|jid| {
            p.schedules.jobs.iter().find(|j| j.id == jid).is_some_and(|j| j.pending_manual)
        });
        t.run_spend_usd += delta;
        let run_spend = t.run_spend_usd;
        let run_cap = p.schedules.guardrails.per_run_cap_usd;
        let monthly_cap = p.schedules.guardrails.monthly_cap_usd;
        let monthly_hit = p.schedules.record_spend(delta, now);
        let month_spend = p.schedules.month_spend_usd;
        if monthly_hit {
            p.schedules.enforce_monthly_cap();
        }
        self.save_and_emit_schedules(slug);
        if run_spend + 1e-9 >= run_cap {
            Some((run_spend, run_cap))
        } else if !manual && monthly_hit {
            Some((month_spend, monthly_cap))
        } else {
            None
        }
    }

    /// Settle a scheduled thread's turn: enforce circuit breaker, park on budget cap, or route
    /// clean runs quietly into Coordinator's "While you were away" digest with 0 Needs-you cards.
    pub(crate) fn on_scheduled_turn_settled(&mut self, slug: &str, tid: &str, end: ScheduledTurnEnd) {
        let now = self.now();
        let Some((job_id, spend_usd)) = self
            .projects
            .get(slug)
            .and_then(|p| p.threads.get(tid))
            .and_then(|t| t.schedule_job_id.clone().map(|id| (id, t.run_spend_usd)))
        else {
            return;
        };
        if matches!(end, ScheduledTurnEnd::Interrupted) && self.is_sleep_paused(slug, tid) {
            return;
        }
        // Any non-sleep settlement retires a pending sleep-checkpoint entry for this thread so wake never re-nudges it.
        if let Some(cp) = &mut self.sleep_checkpoint {
            for e in &mut cp.paused_threads {
                if e.slug == slug && e.tid == tid {
                    e.nudge_sent = true;
                }
            }
        }
        match end {
            ScheduledTurnEnd::Interrupted => {
                if let Some(p) = self.projects.get_mut(slug)
                    && let Some(job) = p.schedules.jobs.iter_mut().find(|j| j.id == job_id)
                {
                    job.active_tid = None;
                    job.pending_manual = false;
                }
                self.save_and_emit_schedules(slug);
            }
            ScheduledTurnEnd::BudgetParked { spent_usd, cap_usd } => {
                self.settle_scheduled_budget_park(slug, tid, &job_id, spent_usd, cap_usd, now);
            }
            ScheduledTurnEnd::Failed { error } => {
                self.settle_scheduled_failure(slug, tid, &job_id, error, spend_usd, now);
            }
            ScheduledTurnEnd::Completed { summary, clean, has_changes, has_decision, needs_input } => {
                if clean {
                    self.settle_scheduled_clean(slug, tid, &job_id, summary, spend_usd, now);
                } else {
                    let escalate_research = !has_changes && !has_decision && !needs_input;
                    self.settle_scheduled_finding(slug, tid, &job_id, summary, spend_usd, escalate_research);
                }
            }
        }
        self.dispatch_scheduled(slug);
    }

    fn settle_scheduled_budget_park(&mut self, slug: &str, tid: &str, job_id: &str, spent_usd: f64, cap_usd: f64, now: i64) {
        let mut job_name = String::new();
        if let Some(p) = self.projects.get_mut(slug)
            && let Some(job) = p.schedules.jobs.iter_mut().find(|j| j.id == job_id)
        {
            job_name = job.name.clone();
            job.active_tid = None;
            job.pending_manual = false;
            job.paused = true;
            job.pause_reason = Some(SchedulePauseReason::RunBudget { spent_usd, cap_usd });
            job.last_outcome = Some(ScheduleOutcome::BudgetParked { spent_usd, cap_usd, at: now, thread_id: Some(tid.to_owned()) });
            p.schedules.push_digest(ScheduleDigestEntry {
                job_id: job_id.to_owned(),
                job_name: job_name.clone(),
                kind: ScheduleDigestKind::Budget,
                summary: format!("Run cap reached (${spent_usd:.2} / ${cap_usd:.2}) — auto-paused"),
                spend_usd: spent_usd,
                at: now,
                thread_id: Some(tid.to_owned()),
            });
        }
        let note = format!("Run budget cap (${cap_usd:.2}) reached (${spent_usd:.2} spent). Job paused — resume or adjust cap in Overview › Scheduled.");
        self.tr_note(slug, tid, &note);
        self.set_state(slug, tid, &Ev::Halted(format!("Run cap reached (${spent_usd:.2} / ${cap_usd:.2})")));
        self.save_and_emit_schedules(slug);
        self.emit(UiEvent::Attention { slug: slug.to_owned() });
        self.emit_scheduled_notify(slug, NotifyKind::Parked, format!("{job_name} paused"), note);
    }

    fn settle_scheduled_failure(&mut self, slug: &str, tid: &str, job_id: &str, error: String, spend_usd: f64, now: i64) {
        let mut tripped: Option<(String, u8)> = None;
        if let Some(p) = self.projects.get_mut(slug) {
            let max_fail = p.schedules.guardrails.max_consecutive_failures;
            if let Some(job) = p.schedules.jobs.iter_mut().find(|j| j.id == job_id) {
                job.active_tid = None;
                job.pending_manual = false;
                job.consecutive_failures = job.consecutive_failures.saturating_add(1);
                job.last_outcome = Some(ScheduleOutcome::Failed { error: clip(&error, 180), spend_usd, at: now, thread_id: Some(tid.to_owned()) });
                if job.consecutive_failures >= max_fail {
                    job.paused = true;
                    job.pause_reason = Some(SchedulePauseReason::FailureBreaker { failures: job.consecutive_failures, last_error: clip(&error, 160) });
                    let jname = job.name.clone();
                    let fails = job.consecutive_failures;
                    p.schedules.push_digest(ScheduleDigestEntry {
                        job_id: job_id.to_owned(),
                        job_name: jname.clone(),
                        kind: ScheduleDigestKind::Breaker,
                        summary: format!("Auto-paused after {fails} failures ({})", clip(&error, 90)),
                        spend_usd,
                        at: now,
                        thread_id: Some(tid.to_owned()),
                    });
                    tripped = Some((jname, fails));
                }
            }
        }
        self.save_and_emit_schedules(slug);
        if let Some((name, fails)) = tripped {
            self.emit(UiEvent::Attention { slug: slug.to_owned() });
            self.emit_scheduled_notify(
                slug,
                NotifyKind::ThreadError,
                format!("{name} auto-paused"),
                format!("Circuit breaker stopped retries after {fails} consecutive failures."),
            );
        }
    }

    fn settle_scheduled_clean(&mut self, slug: &str, tid: &str, job_id: &str, summary: String, spend_usd: f64, now: i64) {
        let clipped = clip(summary.trim(), 160);
        let mut job_name = String::new();
        if let Some(p) = self.projects.get_mut(slug)
            && let Some(job) = p.schedules.jobs.iter_mut().find(|j| j.id == job_id)
        {
            job_name = job.name.clone();
            job.active_tid = None;
            job.pending_manual = false;
            if !job.paused {
                job.consecutive_failures = 0;
                if matches!(job.pause_reason, Some(SchedulePauseReason::FailureBreaker { .. } | SchedulePauseReason::RunBudget { .. })) {
                    job.pause_reason = None;
                }
            }
            job.last_outcome = Some(ScheduleOutcome::Clean { summary: clipped.clone(), spend_usd, at: now, thread_id: Some(tid.to_owned()) });
            p.schedules.push_digest(ScheduleDigestEntry {
                job_id: job_id.to_owned(),
                job_name: job_name.clone(),
                kind: ScheduleDigestKind::Clean,
                summary: clipped.clone(),
                spend_usd,
                at: now,
                thread_id: Some(tid.to_owned()),
            });
        }
        // Resolve cleanly so the research thread never lands in Needs you.
        self.set_state(slug, tid, &Ev::Resolve("Scheduled run clean".into()));
        // Route into Coordinator's "While you were away" digest with 0 Needs-you cards and 0 OS alerts.
        let line = if clipped.is_empty() {
            format!("Scheduled · clean · ${spend_usd:.2}")
        } else {
            format!("Scheduled · {clipped} · ${spend_usd:.2}")
        };
        let title = if job_name.is_empty() { "Scheduled job".to_owned() } else { job_name };
        self.push_quiet_away_digest(slug, tid, title, line, now);
        self.save_and_emit_schedules(slug);
    }

    fn settle_scheduled_finding(&mut self, slug: &str, tid: &str, job_id: &str, summary: String, spend_usd: f64, escalate_research: bool) {
        let now = self.now();
        let clipped = clip(summary.trim(), 160);
        let mut job_name = String::new();
        if let Some(p) = self.projects.get_mut(slug)
            && let Some(job) = p.schedules.jobs.iter_mut().find(|j| j.id == job_id)
        {
            job_name = job.name.clone();
            job.active_tid = None;
            job.pending_manual = false;
            job.consecutive_failures = 0;
            job.last_outcome = Some(ScheduleOutcome::Finding { summary: clipped.clone(), spend_usd, at: now, thread_id: Some(tid.to_owned()) });
            p.schedules.push_digest(ScheduleDigestEntry {
                job_id: job_id.to_owned(),
                job_name: job_name.clone(),
                kind: ScheduleDigestKind::Finding,
                summary: clipped.clone(),
                spend_usd,
                at: now,
                thread_id: Some(tid.to_owned()),
            });
        }
        if escalate_research {
            let ask = if clipped.is_empty() { "Scheduled run reported findings".to_owned() } else { format!("Scheduled finding: {clipped}") };
            self.set_state(slug, tid, &Ev::Set(StateKind::WaitingOnYou, ask));
        }
        let line = format!("Scheduled finding · {clipped} · ${spend_usd:.2}");
        self.conv_push(slug, ConvBody::Outcome(Outcome { text: line, thread: tid.to_owned(), title: job_name.clone(), status: OutcomeStatus::Ready, told: Vec::new() }));
        self.save_and_emit_schedules(slug);
        self.emit(UiEvent::Attention { slug: slug.to_owned() });
        self.emit_scheduled_notify(slug, NotifyKind::NeedsInput, job_name, clipped);
    }

    /// Append a clean scheduled outcome into Coordinator's "While you were away" digest card
    /// without invoking the Coordinator LLM or adding any `Needs you` card.
    fn push_quiet_away_digest(&mut self, slug: &str, tid: &str, title: String, line: String, now: i64) {
        let outcome = ConvBody::Outcome(Outcome { text: line, thread: tid.to_owned(), title, status: OutcomeStatus::Done, told: Vec::new() });
        if self.is_away() {
            // While away, just append the Outcome row; return catch_up wraps all pending outcomes.
            self.conv_push(slug, outcome);
            return;
        }
        let merge_trailing = self.projects.get(slug).is_some_and(|p| {
            matches!(p.conv.last().map(|e| &e.body), Some(ConvBody::Coordinator { turn: 0, event, text, .. }) if event == "catch_up" && text.is_empty())
        });
        if merge_trailing {
            let Some(p) = self.projects.get_mut(slug) else { return };
            let Some(mut catch_up) = p.conv.pop() else { return };
            let next_n = catch_up.n;
            p.conv.push(ConvEntry { n: next_n, ts: now, body: outcome });
            catch_up.n = next_n + 1;
            catch_up.ts = now;
            p.conv.push(catch_up);
            let _ = self.store.write_rows(&self.store.conversation_path(slug), &p.conv);
            let entries = p.conv.clone();
            self.emit(UiEvent::Conversation { slug: slug.to_owned(), entries });
        } else {
            self.conv_push(slug, outcome);
            self.conv_push(slug, ConvBody::Coordinator { text: String::new(), turn: 0, event: "catch_up".to_owned(), ui: Vec::new() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::{CatchUpPolicy, QuietHours, ScheduleGuardrails, SchedulePreset};
    use loom_engine::{Delivery, EndReason, Sent};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RecordingSession {
        sent: Arc<Mutex<Vec<String>>>,
        interrupts: Arc<AtomicUsize>,
    }

    impl Session for RecordingSession {
        fn send(&mut self, text: &str, _mode: Delivery) -> anyhow::Result<Sent> {
            self.sent.lock().unwrap_or_else(|e| e.into_inner()).push(text.to_owned());
            Ok(Sent::Started)
        }
        fn answer_permission(&mut self, _req: &str, _decision: Decision) -> anyhow::Result<()> { Ok(()) }
        fn interrupt(&mut self) -> anyhow::Result<()> {
            self.interrupts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn close(&mut self) {}
        fn pgid(&self) -> i32 { 0 }
        fn is_alive(&mut self) -> bool { true }
    }

    struct StubProvider {
        sent: Arc<Mutex<Vec<String>>>,
        interrupts: Arc<AtomicUsize>,
        spawns: Arc<AtomicUsize>,
    }

    impl Provider for StubProvider {
        fn id(&self) -> &'static str { "pi" }
        fn probe(&self) -> Probe {
            Probe {
                provider: "pi".into(),
                path: Some(PathBuf::from("/fake/pi")),
                signed_in: Some(true),
                models: vec!["default".into()],
                ..Probe::default()
            }
        }
        fn oneshot(
            &self,
            _req: &loom_engine::Oneshot,
            _on_event: &mut dyn FnMut(AgentEvent),
            _on_cancel: &mut dyn FnMut(Arc<dyn Cancel>),
        ) -> anyhow::Result<TurnEnd> {
            anyhow::bail!("unused in unit test")
        }
        fn open(
            &self,
            _spec: &loom_engine::SessionSpec,
            _on_event: Box<dyn FnMut(AgentEvent) + Send>,
        ) -> anyhow::Result<Box<dyn Session>> {
            self.spawns.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(RecordingSession { sent: Arc::clone(&self.sent), interrupts: Arc::clone(&self.interrupts) }))
        }
    }

    struct TestHub {
        hub: Hub,
        clock: Arc<ManualClock>,
        events: Arc<Mutex<Vec<UiEvent>>>,
        sent: Arc<Mutex<Vec<String>>>,
        interrupts: Arc<AtomicUsize>,
        dir: PathBuf,
    }

    impl TestHub {
        fn attach_working(&mut self, tid: &str, t0: i64, with_session: bool) {
            self.hub.prep_inflight.remove(&("demo".to_owned(), tid.to_owned()));
            let p = self.hub.projects.get_mut("demo").expect("demo proj");
            let t = p.threads.get_mut(tid).expect("thread");
            t.state = ThreadState::Working;
            t.started = true;
            t.prepared = true;
            t.pending_prompt = false;
            if let Some(rt) = p.rt.get_mut(tid) {
                rt.outbox.clear();
            }
            let live = p.live.entry(tid.to_owned()).or_insert_with(|| Live {
                session: None, run: 1, pgid: 0, in_turn: true, idle_since: None, stream: StreamBuf::new(MonoInstant::ZERO),
                rules: HashMap::new(), scopes: HashMap::new(), stderr_tail: VecDeque::new(), preparing: false, pending_turns: 1,
                gap_since: None, steering: VecDeque::new(), action: "Working".into(), action_since: t0, turn_started: t0,
                turn_started_mono: Some(MonoInstant::ZERO), last_event: t0, stop_deadline: None, progress_at: t0,
                api_retry: None, running: Vec::new(), planned_wait: None, read_roots: Vec::new(), write_roots: Vec::new(),
                requested_effort: None, session_cost_usd: 0.0, tool_started_at: HashMap::new(), loop_guard: Default::default(),
                denials: Default::default(), pending_writes: HashMap::new(), turn_declared_writes: Vec::new(),
                turn_declared_omitted: 0, perm_reviews: HashMap::new(), perm_review_seq: 0,
            });
            live.run = 1;
            live.preparing = false;
            live.in_turn = true;
            live.progress_at = t0;
            live.turn_started = t0;
            live.last_event = t0;
            if with_session {
                live.session = Some(Box::new(RecordingSession {
                    sent: Arc::clone(&self.sent),
                    interrupts: Arc::clone(&self.interrupts),
                }));
            }
        }
    }

    impl Drop for TestHub {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn make_hub(tag: &str, t0: i64) -> TestHub {
        let dir = crate::store::temp_home(tag);
        let clock = Arc::new(ManualClock::new(t0));
        let events: Arc<Mutex<Vec<UiEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let ev_sink = Arc::clone(&events);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let interrupts = Arc::new(AtomicUsize::new(0));
        let provider: Arc<dyn Provider> = Arc::new(StubProvider {
            sent: Arc::clone(&sent),
            interrupts: Arc::clone(&interrupts),
            spawns: Arc::new(AtomicUsize::new(0)),
        });
        let mut opts = HubOptions::new(dir.clone(), Box::new(move |ev| ev_sink.lock().unwrap_or_else(|e| e.into_inner()).push(ev)));
        opts.clock = Some(Arc::clone(&clock) as Arc<dyn Clock>);
        opts.providers = Some(vec![provider]);
        opts.tick = Duration::ZERO;
        opts.exclusive = false;
        let (tx, _rx) = mpsc::channel();
        let mut hub = Hub::new(opts, tx);
        hub.refresh_probes();
        hub.create_project("Demo".into(), "test".into(), Vec::new(), Vec::new(), false);
        events.lock().unwrap_or_else(|e| e.into_inner()).clear();
        TestHub { hub, clock, events, sent, interrupts, dir }
    }

    #[test]
    fn manual_clock_8h_sleep_wake_single_nudge_coalesced_catchup_and_zero_false_stalls() {
        let t0 = crate::clock::from_local(2026, 12, 23, 2, 0, 0);
        let mut th = make_hub("sched-sleep-8h", t0);
        th.hub.cmd_schedule("demo", ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Nightly audit".into(), prompt: "ORIGINAL_AUDIT_PROMPT".into(),
            preset: SchedulePreset::Daily { hour: 2, minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }), None);
        th.hub.cmd_schedule("demo", ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Hourly pulse".into(), prompt: "ORIGINAL_PULSE_PROMPT".into(),
            preset: SchedulePreset::Hourly { minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }), None);

        let nightly_id = th.hub.projects["demo"].schedules.jobs[0].id.clone();
        th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id: nightly_id }, None);
        let tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("nightly started");
        th.attach_working(&tid, t0, true);
        th.sent.lock().unwrap().clear();
        th.events.lock().unwrap().clear();

        th.clock.advance_secs(240);
        let slept_at = th.clock.now_unix();
        th.hub.command(Command::SystemWillSleep);
        assert_eq!(th.interrupts.load(Ordering::SeqCst), 1, "graceful interrupt sent before sleep");
        let saved_cp = th.hub.store.load_sleep_checkpoint().expect("SleepCheckpoint persisted atomically");
        assert_eq!((saved_cp.slept_at_unix, saved_cp.paused_threads.len(), saved_cp.paused_threads[0].nudge_sent), (slept_at, 1, false));

        th.hub.on_agent("demo", &tid, 1, AgentEvent::TurnEnded {
            reason: EndReason::Interrupted, final_text: String::new(), structured: None, usage: None,
        });
        assert_eq!(th.hub.projects["demo"].schedules.jobs[0].consecutive_failures, 0);

        th.clock.set_unix(slept_at + 8 * 3600);
        th.hub.command(Command::SystemDidWake);
        th.hub.command(Command::SystemDidWake);
        th.hub.tick();

        let msgs = th.sent.lock().unwrap().clone();
        assert_eq!(msgs.len(), 1, "expected exactly 1 wake resume nudge, got {msgs:?}");
        assert!(msgs[0].contains(WAKE_RESUME_NUDGE) && !msgs.iter().any(|m| m.contains("ORIGINAL_AUDIT_PROMPT")));
        let pulse = &th.hub.projects["demo"].schedules.jobs[1];
        assert!(pulse.next_run_at > th.clock.now_unix() && pulse.queued_due_at.is_some());

        th.hub.watch_stalls("demo", th.clock.now_unix());
        assert!(!th.events.lock().unwrap().iter().any(|e| matches!(e, UiEvent::Stalls { items, .. } if !items.is_empty())));
        assert!(th.hub.store.load_sleep_checkpoint().is_none());
    }

    #[test]
    fn quiet_scheduled_run_routes_to_away_digest_with_zero_needs_you_and_zero_os_alerts() {
        let t0 = crate::clock::from_local(2026, 12, 23, 2, 0, 0);
        let mut th = make_hub("sched-quiet-digest", t0);
        th.hub.cmd_schedule("demo", ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Nightly audit".into(), prompt: "audit dependencies".into(),
            preset: SchedulePreset::Daily { hour: 2, minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }), None);
        let job_id = th.hub.projects["demo"].schedules.jobs[0].id.clone();
        th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id }, None);
        let tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("active tid");
        th.events.lock().unwrap().clear();

        assert!(th.hub.record_scheduled_cost("demo", &tid, Some(0.24)).is_none());
        th.hub.on_scheduled_turn_settled("demo", &tid, ScheduledTurnEnd::Completed {
            summary: "All 48 crates clean".into(), clean: true, has_changes: false, has_decision: false, needs_input: false,
        });
        let p = &th.hub.projects["demo"];
        assert_eq!(p.threads[&tid].state.kind(), StateKind::Resolved);
        assert!(p.schedules.attention_jobs().is_empty());
        assert!(!th.events.lock().unwrap().iter().any(|e| matches!(e, UiEvent::Notify { .. })));
        assert!(p.conv.iter().any(|e| matches!(&e.body, ConvBody::Coordinator { event, .. } if event == "catch_up")));
        assert!(p.conv.iter().any(|e| matches!(&e.body, ConvBody::Outcome(o) if o.status == OutcomeStatus::Done && o.text.contains("All 48 crates clean"))));
    }

    #[test]
    fn interactive_preemption_budget_caps_and_3x_failure_breaker_auto_pause_cleanly() {
        let t0 = crate::clock::from_local(2026, 12, 23, 14, 0, 0);
        let mut th = make_hub("sched-guardrails", t0);
        let _ = th.hub.update_project("demo", ProjectEdit::MaxParallelThreads(1));
        th.hub.cmd_schedule("demo", ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Weekly sweep".into(), prompt: "sweep".into(),
            preset: SchedulePreset::Hourly { minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }), None);
        let job_id = th.hub.projects["demo"].schedules.jobs[0].id.clone();

        let holder = th.hub.create_thread("demo", threads::NewThread::new("User active", "work", ThreadOrigin::User)).expect("holder");
        th.attach_working(&holder, t0, false);
        th.hub.projects.get_mut("demo").unwrap().schedules.jobs[0].queued_due_at = Some(t0 - 10);
        let user_queued = th.hub.create_thread("demo", threads::NewThread::new("User urgent", "fix bug", ThreadOrigin::User)).expect("user_queued");
        th.hub.dispatch_scheduled("demo");
        assert!(th.hub.projects["demo"].schedules.jobs[0].active_tid.is_none(), "interactive thread preempted queued schedule");

        let p = th.hub.projects.get_mut("demo").unwrap();
        p.live.remove(&holder);
        p.threads.get_mut(&holder).unwrap().state = ThreadState::Resolved { at: Some(t0), why: "done".into() };
        th.hub.start_queued();
        assert!(th.hub.projects["demo"].live.contains_key(&user_queued) && th.hub.projects["demo"].schedules.jobs[0].active_tid.is_none());

        let p = th.hub.projects.get_mut("demo").unwrap();
        p.live.remove(&user_queued);
        p.threads.get_mut(&user_queued).unwrap().state = ThreadState::Resolved { at: Some(t0), why: "done".into() };
        th.hub.cmd_schedule("demo", ScheduleOp::UpdateGuardrails(ScheduleGuardrails { quiet_hours: QuietHours::Off, ..Default::default() }), None);
        for attempt in 1..=3 {
            th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id: job_id.clone() }, None);
            let tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("run tid");
            th.hub.on_scheduled_turn_settled("demo", &tid, ScheduledTurnEnd::Failed { error: format!("offline #{attempt}") });
            assert_eq!(th.hub.projects["demo"].schedules.jobs[0].paused, attempt == 3);
        }
        assert!(matches!(th.hub.projects["demo"].schedules.jobs[0].pause_reason, Some(SchedulePauseReason::FailureBreaker { failures: 3, .. })));

        th.hub.cmd_schedule("demo", ScheduleOp::SetPaused { job_id: job_id.clone(), paused: false }, None);
        th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id }, None);
        let budget_tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("budget tid");
        let mut checkpoint = 0.0;
        let parked = th.hub.record_scheduled_cost("demo", &budget_tid, crate::usage::cost_delta(&mut checkpoint, Some(1.62)));
        assert_eq!(parked, Some((1.62, 1.50)));
        let (spent_usd, cap_usd) = parked.unwrap();
        th.hub.on_scheduled_turn_settled("demo", &budget_tid, ScheduledTurnEnd::BudgetParked { spent_usd, cap_usd });
        assert!(matches!(th.hub.projects["demo"].schedules.jobs[0].pause_reason, Some(SchedulePauseReason::RunBudget { .. })));
    }

    #[test]
    fn launch_reconciles_stale_active_tid_and_sleep_checkpoint() {
        let t0 = crate::clock::from_local(2026, 12, 23, 2, 0, 0);
        let mut th = make_hub("sched-reconcile-launch", t0);
        th.hub.cmd_schedule("demo", ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Nightly audit".into(), prompt: "audit".into(),
            preset: SchedulePreset::Hourly { minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }), None);
        let job_id = th.hub.projects["demo"].schedules.jobs[0].id.clone();
        th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id: job_id.clone() }, None);
        let tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("active tid");

        // Simulate crash/quit leaving stale active_tid on a resolved/halted thread + stale sleep_checkpoint.json.
        th.hub.projects.get_mut("demo").unwrap().threads.get_mut(&tid).unwrap().state = ThreadState::Stopped { why: "Interrupted when Loom quit".into() };
        th.hub.projects.get_mut("demo").unwrap().schedules.jobs[0].next_run_at = t0 - 600;
        th.hub.save_and_emit_schedules("demo");
        let stale_cp = SleepCheckpoint { slept_at_unix: t0 - 3600, paused_threads: vec![PausedSleepThread {
            slug: "demo".into(), tid: tid.clone(), job_id: Some(job_id.clone()),
            native_session_id: "old".into(), provider: "pi".into(), progress_at_before_sleep: t0 - 3600,
            turn_started_before_sleep: t0 - 3600, nudge_sent: false,
        }] };
        th.hub.store.save_sleep_checkpoint(&stale_cp).unwrap();

        th.hub.reconcile_schedules_on_load("demo");
        th.hub.reconcile_sleep_checkpoint_on_startup();
        assert!(th.hub.projects["demo"].schedules.jobs[0].active_tid.is_none(), "stale active_tid cleared on launch");
        assert!(th.hub.store.load_sleep_checkpoint().is_none(), "stale sleep checkpoint cleared on launch");
        assert!(th.hub.projects["demo"].schedules.jobs[0].queued_due_at.is_some(), "missed fire coalesced after launch reconciliation");

        // Resolving a queued scheduled thread also clears active_tid immediately so the job cannot wedge.
        th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id }, None);
        let tid2 = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("second active tid");
        th.hub.set_state("demo", &tid2, &Ev::Resolve("Manually resolved".into()));
        assert!(th.hub.projects["demo"].schedules.jobs[0].active_tid.is_none(), "resolve cleared active_tid");
    }

    #[test]
    fn sleep_interrupt_arms_force_stop_deadline_and_resleep_merges_unsent_entries() {
        let t0 = crate::clock::from_local(2026, 12, 23, 2, 0, 0);
        let mut th = make_hub("sched-resleep-deadline", t0);
        th.hub.wake_backoff = Duration::from_secs(8);
        let tid_a = th.hub.create_thread("demo", threads::NewThread::new("Thread A", "work a", ThreadOrigin::User)).expect("tid_a");
        let tid_b = th.hub.create_thread("demo", threads::NewThread::new("Thread B", "work b", ThreadOrigin::User)).expect("tid_b");
        th.attach_working(&tid_a, t0, true);

        // Sleep #1: hung thread A gets a bounded force-stop deadline.
        th.hub.command(Command::SystemWillSleep);
        assert!(th.hub.projects["demo"].live[&tid_a].stop_deadline.is_some(), "sleep interrupt arms force-stop deadline");

        // Worker ignores interrupt; advancing past SLEEP_INTERRUPT_GRACE triggers force_stop without clearing sleep checkpoint.
        th.clock.advance(SLEEP_INTERRUPT_GRACE + Duration::from_secs(1));
        th.hub.tick();
        assert!(!th.hub.projects["demo"].live.contains_key(&tid_a), "hung worker force-stopped after deadline");
        assert!(th.hub.is_sleep_paused("demo", &tid_a), "thread A remains in sleep checkpoint awaiting wake nudge");

        // Wake #1 arms 8s backoff, then Sleep #2 arrives BEFORE backoff elapses while thread B is running.
        th.hub.command(Command::SystemDidWake);
        th.attach_working(&tid_b, th.clock.now_unix(), true);
        th.hub.command(Command::SystemWillSleep);
        let merged = th.hub.store.load_sleep_checkpoint().expect("merged checkpoint");
        assert_eq!(merged.paused_threads.len(), 2, "re-sleep preserved unsent thread A and added thread B: {merged:?}");

        // Settle thread B as sleep-halted, wake #2, advance past 8s backoff -> both receive 1 nudge each.
        th.hub.on_agent("demo", &tid_b, 1, AgentEvent::TurnEnded {
            reason: EndReason::Interrupted, final_text: String::new(), structured: None, usage: None,
        });
        th.hub.checkpoints_pending.clear();
        th.sent.lock().unwrap().clear();
        th.hub.command(Command::SystemDidWake);
        th.clock.advance(Duration::from_secs(9));
        th.hub.tick();
        let msgs = th.sent.lock().unwrap().clone();
        assert_eq!(msgs.len(), 2, "both unsent threads resumed once after re-sleep: {msgs:?}");
        assert!(th.hub.store.load_sleep_checkpoint().is_none());
    }

    #[test]
    fn transient_error_retry_does_not_count_as_scheduled_failure_and_succeeds_cleanly() {
        let t0 = crate::clock::from_local(2026, 12, 23, 14, 0, 0);
        let mut th = make_hub("sched-transient-ok", t0);
        th.hub.cmd_schedule("demo", ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Hourly pulse".into(), prompt: "check".into(),
            preset: SchedulePreset::Hourly { minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }), None);
        let job_id = th.hub.projects["demo"].schedules.jobs[0].id.clone();
        th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id }, None);
        let tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("active tid");
        th.attach_working(&tid, t0, true);

        // Transient 503 error arms automatic retry -> MUST NOT increment consecutive_failures or clear active_tid!
        th.hub.on_agent("demo", &tid, 1, AgentEvent::TurnEnded {
            reason: EndReason::Error("HTTP 503 Service Unavailable".into()),
            final_text: String::new(),
            structured: None,
            usage: None,
        });
        let job = &th.hub.projects["demo"].schedules.jobs[0];
        assert_eq!(job.consecutive_failures, 0, "transient retry must not count as a failure");
        assert!(!job.paused);
        assert_eq!(job.active_tid.as_deref(), Some(tid.as_str()), "active_tid stays pinned during transient retry");

        // Retry completes cleanly -> job settles once with Clean outcome and 0 failures.
        let clean_reply = "All green.\n```loom-report\n{\"status\":\"done\",\"summary\":\"All green\",\"findings\":false}\n```";
        th.hub.on_agent("demo", &tid, 1, AgentEvent::TurnEnded {
            reason: EndReason::Completed,
            final_text: clean_reply.into(),
            structured: None,
            usage: None,
        });
        let job = &th.hub.projects["demo"].schedules.jobs[0];
        assert_eq!(job.consecutive_failures, 0);
        assert!(job.active_tid.is_none());
        assert!(matches!(job.last_outcome, Some(ScheduleOutcome::Clean { .. })));
    }

    #[test]
    fn live_mid_turn_cost_progress_interrupts_session_without_double_counting() {
        let t0 = crate::clock::from_local(2026, 12, 23, 14, 0, 0);
        let mut th = make_hub("sched-live-budget", t0);
        th.hub.cmd_schedule("demo", ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Heavy audit".into(), prompt: "audit".into(),
            preset: SchedulePreset::Hourly { minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }), None);
        let job_id = th.hub.projects["demo"].schedules.jobs[0].id.clone();
        th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id }, None);
        let tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("active tid");
        th.attach_working(&tid, t0, true);
        assert_eq!(th.hub.effective_scheduled_budget_usd("demo", &tid), Some(1.50));

        // Mid-turn CostProgress below cap does not interrupt.
        th.hub.on_agent("demo", &tid, 1, AgentEvent::CostProgress { cost_total_usd: 0.70 });
        assert_eq!(th.interrupts.load(Ordering::SeqCst), 0);

        // Mid-turn CostProgress crossing $1.50 interrupts live session immediately!
        th.hub.on_agent("demo", &tid, 1, AgentEvent::CostProgress { cost_total_usd: 1.55 });
        assert_eq!(th.interrupts.load(Ordering::SeqCst), 1, "live session interrupted mid-turn at cap");
        assert!(th.hub.projects["demo"].live[&tid].stop_deadline.is_some());

        // TurnEnded with final cumulative $1.55 settles BudgetParked, writes full $1.55 to usage.jsonl once, and never double-counts.
        th.hub.on_agent("demo", &tid, 1, AgentEvent::TurnEnded {
            reason: EndReason::Interrupted,
            final_text: String::new(),
            structured: None,
            usage: Some(loom_engine::TurnUsage { input: 100, output: 50, cost_total_usd: Some(1.55), ..Default::default() }),
        });
        assert!((th.hub.projects["demo"].schedules.month_spend_usd - 1.55).abs() < 1e-6, "no double-counting");
        let ledger = th.hub.store.usage("demo");
        assert_eq!(ledger.len(), 1, "one usage.jsonl row written");
        assert!((ledger[0].cost_usd.unwrap_or(0.0) - 1.55).abs() < 1e-6, "usage.jsonl records full $1.55 turn cost, got {:?}", ledger[0].cost_usd);
        assert!(matches!(th.hub.projects["demo"].schedules.jobs[0].pause_reason, Some(SchedulePauseReason::RunBudget { .. })));
    }

    #[test]
    fn research_scheduled_run_with_explicit_findings_escalates_instead_of_auto_resolving() {
        let t0 = crate::clock::from_local(2026, 12, 23, 14, 0, 0);
        let mut th = make_hub("sched-explicit-finding", t0);
        th.hub.cmd_schedule("demo", ScheduleOp::UpdateGuardrails(ScheduleGuardrails { quiet_hours: QuietHours::Off, ..Default::default() }), None);
        th.hub.cmd_schedule("demo", ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Security audit".into(), prompt: "audit crates".into(),
            preset: SchedulePreset::Daily { hour: 2, minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }), None);
        let job_id = th.hub.projects["demo"].schedules.jobs[0].id.clone();
        th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id }, None);
        let tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("active tid");
        th.attach_working(&tid, t0, true);
        th.events.lock().unwrap().clear();

        // Read-only Research run reports status=done + findings=true -> MUST escalate, NEVER auto-resolve!
        let reply = "Found advisories.\n```loom-report\n{\"status\":\"done\",\"summary\":\"3 critical advisories found\",\"findings\":true}\n```";
        th.hub.on_agent("demo", &tid, 1, AgentEvent::TurnEnded {
            reason: EndReason::Completed,
            final_text: reply.into(),
            structured: None,
            usage: None,
        });
        let p = &th.hub.projects["demo"];
        assert_eq!(p.threads[&tid].state.kind(), StateKind::WaitingOnYou, "finding must escalate into Needs you, not Resolved");
        assert!(matches!(p.schedules.jobs[0].last_outcome, Some(ScheduleOutcome::Finding { .. })));
        assert!(th.events.lock().unwrap().iter().any(|e| matches!(e, UiEvent::Notify { kind: NotifyKind::NeedsInput, .. })), "finding alerts outside quiet hours");
    }

    #[test]
    fn startup_failures_and_usage_limits_clear_active_tid_and_trip_breaker() {
        let t0 = crate::clock::from_local(2026, 12, 23, 14, 0, 0);
        let mut th = make_hub("sched-startup-fail", t0);
        th.hub.cmd_schedule("demo", ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Audit".into(), prompt: "audit".into(),
            preset: SchedulePreset::Hourly { minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }), None);
        let job_id = th.hub.projects["demo"].schedules.jobs[0].id.clone();

        for (i, err) in ["workspace could not be created", "Could not start worker", "message delivery uncertain"].iter().enumerate() {
            th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id: job_id.clone() }, None);
            let tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("active tid");
            th.hub.set_state("demo", &tid, &Ev::TurnError((*err).into()));
            let job = &th.hub.projects["demo"].schedules.jobs[0];
            assert!(job.active_tid.is_none(), "failure #{i} must clear active_tid");
            assert_eq!(job.consecutive_failures, (i + 1) as u8);
            assert_eq!(job.paused, i == 2);
        }
        assert!(matches!(th.hub.projects["demo"].schedules.jobs[0].pause_reason, Some(SchedulePauseReason::FailureBreaker { failures: 3, .. })));

        // Usage limit park must also clear active_tid so the job is never wedged.
        th.hub.cmd_schedule("demo", ScheduleOp::SetPaused { job_id: job_id.clone(), paused: false }, None);
        th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id }, None);
        let lim_tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("lim tid");
        th.attach_working(&lim_tid, t0, true);
        th.hub.on_agent("demo", &lim_tid, 1, AgentEvent::TurnEnded {
            reason: EndReason::UsageLimit { resets_at: Some(t0 + 3600) }, final_text: String::new(), structured: None, usage: None,
        });
        assert!(th.hub.projects["demo"].schedules.jobs[0].active_tid.is_none(), "usage-limit park must not wedge active_tid");
        assert_eq!(th.hub.projects["demo"].threads[&lim_tid].state.kind(), StateKind::WaitingOnYou);
    }

    #[test]
    fn run_now_on_paused_job_runs_once_and_preserves_pause_and_reason() {
        let t0 = crate::clock::from_local(2026, 12, 23, 14, 0, 0);
        let mut th = make_hub("sched-run-now-paused", t0);
        th.hub.cmd_schedule("demo", ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Monthly audit".into(), prompt: "audit".into(),
            preset: SchedulePreset::Hourly { minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }), None);
        let job_id = th.hub.projects["demo"].schedules.jobs[0].id.clone();
        // Pause due to MonthlyBudget cap.
        let p = th.hub.projects.get_mut("demo").unwrap();
        p.schedules.month_spend_usd = 15.0;
        p.schedules.enforce_monthly_cap();
        let original_reason = p.schedules.jobs[0].pause_reason.clone();
        assert!(p.schedules.jobs[0].paused && matches!(original_reason, Some(SchedulePauseReason::MonthlyBudget { .. })));

        // Run now executes once while keeping paused + pause_reason intact.
        th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id }, None);
        let tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("manual run launched");
        assert!(th.hub.projects["demo"].schedules.jobs[0].paused, "job stays paused during manual run");
        th.attach_working(&tid, t0, true);
        let reply = "Done.\n```loom-report\n{\"status\":\"done\",\"summary\":\"All clear\",\"findings\":false}\n```";
        th.hub.on_agent("demo", &tid, 1, AgentEvent::TurnEnded { reason: EndReason::Completed, final_text: reply.into(), structured: None, usage: None });
        let job = &th.hub.projects["demo"].schedules.jobs[0];
        assert!(job.paused, "job remains paused after manual Run now finishes");
        assert_eq!(job.pause_reason, original_reason, "pause_reason preserved verbatim");
        assert!(!job.pending_manual && job.active_tid.is_none());
    }

    #[test]
    fn wake_nudge_skips_completed_user_stopped_and_redirected_threads() {
        let t0 = crate::clock::from_local(2026, 12, 23, 2, 0, 0);
        let mut th = make_hub("sched-wake-gate", t0);
        th.hub.wake_backoff = Duration::from_secs(8);
        let tid_done = th.hub.create_thread("demo", threads::NewThread::new("Done before sleep", "a", ThreadOrigin::User)).expect("done");
        let tid_user = th.hub.create_thread("demo", threads::NewThread::new("User stopped", "b", ThreadOrigin::User)).expect("user");
        let tid_sleep = th.hub.create_thread("demo", threads::NewThread::new("Sleep halted", "c", ThreadOrigin::User)).expect("sleep");
        th.attach_working(&tid_done, t0, true);
        th.attach_working(&tid_user, t0, true);
        th.attach_working(&tid_sleep, t0, true);

        th.hub.command(Command::SystemWillSleep);
        // Thread A completes before interrupt; Thread B is stopped by user; Thread C is halted by sleep.
        let reply = "Finished.\n```loom-report\n{\"status\":\"done\",\"summary\":\"Done\"}\n```";
        th.hub.on_agent("demo", &tid_done, 1, AgentEvent::TurnEnded { reason: EndReason::Completed, final_text: reply.into(), structured: None, usage: None });
        th.hub.on_agent("demo", &tid_user, 1, AgentEvent::TurnEnded { reason: EndReason::Interrupted, final_text: String::new(), structured: None, usage: None });
        th.hub.set_state("demo", &tid_user, &Ev::TurnInterrupted);
        th.hub.on_agent("demo", &tid_sleep, 1, AgentEvent::TurnEnded { reason: EndReason::Interrupted, final_text: String::new(), structured: None, usage: None });

        th.sent.lock().unwrap().clear();
        th.hub.command(Command::SystemDidWake);
        th.clock.advance(Duration::from_secs(9));
        th.hub.tick();
        let msgs = th.sent.lock().unwrap().clone();
        assert_eq!(msgs.len(), 1, "only the thread still halted by macOS sleep may receive the wake nudge, got {msgs:?}");
        assert!(msgs[0].contains(WAKE_RESUME_NUDGE));
    }

    #[test]
    fn in_progress_scheduled_report_is_not_auto_resolved_as_clean() {
        let t0 = crate::clock::from_local(2026, 12, 23, 14, 0, 0);
        let mut th = make_hub("sched-in-progress", t0);
        th.hub.cmd_schedule("demo", ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Audit".into(), prompt: "audit".into(),
            preset: SchedulePreset::Daily { hour: 2, minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }), None);
        let job_id = th.hub.projects["demo"].schedules.jobs[0].id.clone();
        th.hub.cmd_schedule("demo", ScheduleOp::RunNow { job_id }, None);
        let tid = th.hub.projects["demo"].schedules.jobs[0].active_tid.clone().expect("active tid");
        th.attach_working(&tid, t0, true);

        let reply = "Halfway.\n```loom-report\n{\"status\":\"in_progress\",\"summary\":\"Halfway through audit\",\"findings\":false}\n```";
        th.hub.on_agent("demo", &tid, 1, AgentEvent::TurnEnded { reason: EndReason::Completed, final_text: reply.into(), structured: None, usage: None });
        let p = &th.hub.projects["demo"];
        assert_ne!(p.threads[&tid].state.kind(), StateKind::Resolved, "in_progress must never auto-resolve as clean");
        assert!(!matches!(p.schedules.jobs[0].last_outcome, Some(ScheduleOutcome::Clean { .. })), "in_progress must not be recorded as Clean");
    }
}
