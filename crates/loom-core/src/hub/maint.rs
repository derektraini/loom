//! Timers, crash recovery, process bookkeeping, project lifecycle, and review/merge.

use super::*;
use crate::coordinator::prompt::Event;
use crate::git::MergeOutcome;
use crate::thread_fsm::Ev;
use loom_engine::Effort;

const WEEK: i64 = 7 * 86_400;

/// One live child process group, recorded so a crashed app's orphans can be reaped at next launch.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct ChildRow {
    pgid: i32,
    slug: String,
    tid: String,
    hub_pid: u32,
    started: i64,
}

/// Off-actor output of [`Hub::load_review`]: git facts, diff, merge blocker, merge command,
/// modified existing test summaries, and per-turn verification evidence.
pub(crate) struct ReviewData {
    pub facts: GitFacts,
    pub new_base: Option<String>,
    pub diff: String,
    pub blocker: Option<String>,
    pub merge_cmd: String,
    pub modified_tests: Vec<String>,
    pub verification: crate::artifacts::VerificationBundle,
}

struct ReviewJob {
    slug: String,
    tid: String,
    seq: u64,
    cwd: PathBuf,
    repo_path: Option<PathBuf>,
    orig_base_oid: Option<String>,
    branch: Option<String>,
    base: Option<String>,
    thread_dir: PathBuf,
    outbox_dir: PathBuf,
    library_artifacts_dir: PathBuf,
}

struct ReviewQueue {
    jobs: VecDeque<ReviewJob>,
    latest_seq: HashMap<(String, String), u64>,
    closed: bool,
}

/// Dedicated bounded worker thread for off-actor `Hub::load_review` git queries.
/// Coalesces repeated requests for the same `(slug, tid)` in place and skips `git::diff` /
/// `git::merge_blocker` early if a newer request supersedes the in-flight job mid-run.
pub(crate) struct ReviewWorker {
    state: Arc<(Mutex<ReviewQueue>, std::sync::Condvar)>,
    hub_tx: Sender<HubMsg>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl ReviewWorker {
    fn spawn(hub_tx: Sender<HubMsg>) -> Self {
        let state = Arc::new((
            Mutex::new(ReviewQueue { jobs: VecDeque::new(), latest_seq: HashMap::new(), closed: false }),
            std::sync::Condvar::new(),
        ));
        let bg = Arc::clone(&state);
        let tx = hub_tx.clone();
        let join = match std::thread::Builder::new()
            .name("loom-review".into())
            .spawn(move || {
                loop {
                    let job = {
                        let (lock, cv) = &*bg;
                        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while q.jobs.is_empty() && !q.closed {
                            q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                        if q.closed && q.jobs.is_empty() {
                            break;
                        }
                        q.jobs.pop_front()
                    };
                    let Some(job) = job else { continue };
                    let key = (job.slug.clone(), job.tid.clone());
                    let seq = job.seq;
                    let is_stale = || {
                        let q = bg.0.lock().unwrap_or_else(|e| e.into_inner());
                        q.closed || q.latest_seq.get(&key) != Some(&seq)
                    };
                    if is_stale() {
                        continue;
                    }
                    let Some(data) = compute_review_cancellable(&job, &is_stale) else {
                        continue;
                    };
                    if is_stale() {
                        continue;
                    }
                    let _ = tx.send(HubMsg::ReviewLoaded {
                        slug: job.slug,
                        tid: job.tid,
                        seq: job.seq,
                        orig_base_oid: job.orig_base_oid,
                        data,
                    });
                }
            }) {
            Ok(h) => Some(h),
            Err(e) => {
                eprintln!("loom-hub: failed to spawn review worker: {e}");
                state.0.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
                None
            }
        };
        Self { state, hub_tx, join }
    }

    fn enqueue(&self, job: ReviewJob) {
        let (lock, cv) = &*self.state;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        if q.closed {
            if self.join.is_none() {
                let data = ReviewData { facts: GitFacts::default(), new_base: None, diff: String::new(), blocker: Some("Review worker thread failed to start.".into()), merge_cmd: String::new(), modified_tests: Vec::new(), verification: crate::artifacts::VerificationBundle::default() };
                let _ = self.hub_tx.send(HubMsg::ReviewLoaded { slug: job.slug, tid: job.tid, seq: job.seq, orig_base_oid: job.orig_base_oid, data });
            }
            return;
        }
        q.latest_seq.insert((job.slug.clone(), job.tid.clone()), job.seq);
        if let Some(existing) = q.jobs.iter_mut().find(|j| j.slug == job.slug && j.tid == job.tid) {
            *existing = job;
        } else {
            q.jobs.push_back(job);
        }
        cv.notify_one();
    }

    fn cancel_thread(&self, slug: &str, tid: &str, seq: u64) {
        let (lock, _) = &*self.state;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.latest_seq.insert((slug.to_owned(), tid.to_owned()), seq);
        q.jobs.retain(|j| !(j.slug == slug && j.tid == tid));
    }

    fn shutdown(mut self) {
        {
            let (lock, cv) = &*self.state;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            q.closed = true;
            q.jobs.clear();
            cv.notify_all();
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

struct SearchJob {
    slug: String,
    ui_seq: u64,
    job_seq: u64,
    store: Store,
    threads: Vec<(String, String)>,
    query: String,
}

struct SearchQueue {
    latest: Option<SearchJob>,
    latest_seq: u64,
    closed: bool,
}

/// Dedicated bounded worker thread for off-actor `⌘K` `Messages` full-text search.
/// Keeps only the latest pending job and cancels mid-scan when a newer `job_seq` supersedes it.
pub(crate) struct SearchWorker {
    state: Arc<(Mutex<SearchQueue>, std::sync::Condvar)>,
    hub_tx: Sender<HubMsg>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl SearchWorker {
    fn spawn(hub_tx: Sender<HubMsg>) -> Self {
        let state = Arc::new((
            Mutex::new(SearchQueue { latest: None, latest_seq: 0, closed: false }),
            std::sync::Condvar::new(),
        ));
        let bg = Arc::clone(&state);
        let tx = hub_tx.clone();
        let join = match std::thread::Builder::new()
            .name("loom-search".into())
            .spawn(move || {
                loop {
                    let job = {
                        let (lock, cv) = &*bg;
                        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while q.latest.is_none() && !q.closed {
                            q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                        if q.closed && q.latest.is_none() {
                            break;
                        }
                        q.latest.take()
                    };
                    let Some(job) = job else { continue };
                    let job_seq = job.job_seq;
                    let is_stale = || {
                        let q = bg.0.lock().unwrap_or_else(|e| e.into_inner());
                        q.closed || q.latest_seq != job_seq
                    };
                    if is_stale() {
                        continue;
                    }
                    let Some(result) = crate::search::search_project(
                        &job.store,
                        &job.slug,
                        &job.threads,
                        &job.query,
                        40,
                        is_stale,
                    ) else {
                        continue;
                    };
                    if is_stale() {
                        continue;
                    }
                    let _ = tx.send(HubMsg::SearchMessagesDone {
                        slug: job.slug,
                        ui_seq: job.ui_seq,
                        job_seq,
                        query: job.query,
                        result,
                    });
                }
            }) {
            Ok(h) => Some(h),
            Err(e) => {
                eprintln!("loom-hub: failed to spawn search worker: {e}");
                state.0.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
                None
            }
        };
        Self { state, hub_tx, join }
    }

    fn enqueue(&self, job: SearchJob) {
        let (lock, cv) = &*self.state;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        if q.closed {
            if self.join.is_none() {
                let result = crate::search::SearchResult { hits: Vec::new(), fallback_note: Some("Search worker thread failed to start.".into()) };
                let _ = self.hub_tx.send(HubMsg::SearchMessagesDone { slug: job.slug, ui_seq: job.ui_seq, job_seq: job.job_seq, query: job.query, result });
            }
            return;
        }
        q.latest_seq = job.job_seq;
        q.latest = Some(job);
        cv.notify_one();
    }

    fn cancel(&self, seq: u64) {
        let (lock, _) = &*self.state;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.latest_seq = seq;
        q.latest = None;
    }

    fn shutdown(mut self) {
        {
            let (lock, cv) = &*self.state;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            q.closed = true;
            q.latest = None;
            cv.notify_all();
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn compute_review_cancellable(job: &ReviewJob, is_stale: &dyn Fn() -> bool) -> Option<ReviewData> {
    let cwd = job.cwd.as_path();
    let repo_path = job.repo_path.as_deref();
    let orig_base_oid = job.orig_base_oid.as_deref();
    let branch = job.branch.as_deref();
    let base = job.base.as_deref();
    let (mut facts, new_base) = match (repo_path, orig_base_oid, base, branch) {
        (Some(rp), Some(oid), Some(base), Some(_)) => {
            let (facts, eff) = crate::git::facts_and_base(cwd, oid, rp, base);
            let changed = (eff != oid).then_some(eff);
            (facts, changed)
        }
        _ => (GitFacts::default(), None),
    };
    if is_stale() {
        return None;
    }
    if facts.head.is_none() && branch.is_some() {
        facts.head = crate::git::resolve_head_oid(cwd).ok();
    }
    if is_stale() {
        return None;
    }
    let eff_base = new_base.as_deref().or(orig_base_oid);
    let (diff, blocker, merge_cmd) = match (repo_path, eff_base, branch, base) {
        (Some(rp), Some(oid), Some(branch), Some(base)) => {
            let diff = crate::git::diff(cwd, oid).unwrap_or_else(|e| format!("Could not compute the diff: {e}"));
            if is_stale() {
                return None;
            }
            let blocker = crate::git::merge_blocker(rp, base).or_else(|| facts.dirty.then(|| "The thread has uncommitted changes; ask it to commit first.".to_owned()));
            let merge_cmd = crate::git::merge_command(rp, base, branch);
            (diff, blocker, merge_cmd)
        }
        _ => (String::new(), Some("This thread has no branch to review.".to_owned()), String::new()),
    };
    if is_stale() {
        return None;
    }
    let modified_tests = crate::advisor::modified_existing_test_summaries_in_worktree(cwd, &diff);
    let verification = crate::artifacts::collect_verification(&job.thread_dir, &job.outbox_dir, &job.library_artifacts_dir);
    Some(ReviewData { facts, new_base, diff, blocker, merge_cmd, modified_tests, verification })
}

impl Hub {
    fn tick_project(&mut self, slug: &str, now: i64, mono_now: MonoInstant) {
        self.flush_coord_stream(slug);
        self.flush_btw_stream(slug);
        self.flush_improve_streams(slug);
        let tids: Vec<String> = self.projects[slug].live.iter().filter(|(_, l)| l.stream.dirty).map(|(t, _)| t.clone()).collect();
        for tid in tids {
            self.flush_thread_stream(slug, &tid);
        }
        if self.reports_ready(slug) {
            self.flush_reports(slug);
        }
        let grace = Duration::from_secs(self.cfg.idle_grace_secs);
        let idle: Vec<String> = self.projects[slug].live.iter().filter(|(_, l)| !l.holds_slot() && l.idle_since.is_some_and(|t| mono_now.saturating_duration_since(t) >= grace)).map(|(t, _)| t.clone()).collect();
        for tid in idle {
            self.close_session(slug, &tid);
        }
        let expired_gaps: Vec<String> = self.projects.get_mut(slug).map(|p| {
            p.live.iter_mut().filter_map(|(tid, l)| {
                (!l.in_turn && l.gap_since.is_some_and(|t| mono_now.saturating_duration_since(t) > Duration::from_secs(30))).then(|| {
                    l.pending_turns = 0;
                    l.gap_since = None;
                    l.idle_since = Some(mono_now);
                    tid.clone()
                })
            }).collect()
        }).unwrap_or_default();
        for tid in expired_gaps {
            if self.projects.get(slug).is_some_and(|p| p.meta.status == ProjectStatus::Active && p.rt.get(&tid).is_some_and(|rt| !rt.outbox.is_empty())) {
                self.dispatch_outbox(slug, &tid);
            }
        }
        let overdue: Vec<String> = self.projects[slug].live.iter().filter(|(_, l)| l.in_turn && l.stop_deadline.is_some_and(|d| mono_now >= d)).map(|(t, _)| t.clone()).collect();
        for tid in overdue {
            self.force_stop(slug, &tid);
        }
        let dead: Vec<String> = self.projects.get_mut(slug).map(|p| p.live.iter_mut().filter_map(|(t, l)| (l.in_turn && mono_now.saturating_duration_since(l.stream.last_emit) > Duration::from_secs(10) && l.session.as_mut().is_some_and(|s| !s.is_alive())).then(|| t.clone())).collect()).unwrap_or_default();
        for tid in dead {
            if let Some(l) = self.projects.get_mut(slug).and_then(|p| p.live.remove(&tid)) {
                self.unregister_child(l.pgid);
            }
            self.settle_transcript(slug, &tid);
            self.tr_note(slug, &tid, "The worker process disappeared. Nothing was re-sent; send a message to continue.");
            self.set_state(slug, &tid, &Ev::Lost("The worker process disappeared".into()));
            self.hold_failure(slug, &tid, "the worker process disappeared");
            self.checkpoint(slug, &tid, CheckpointKind::Turn, "Interrupted: the worker process disappeared");
        }
        let mut resume: Vec<(i64, String)> = self.projects[slug].threads.values().filter_map(|t| Some((t.state.park()?.armed().filter(|r| now >= r + self.cfg.limit_grace_secs)?, t.id.clone()))).collect();
        resume.sort();
        let (auto, active) = (self.eff(&self.projects[slug].meta).auto_continue_on_limit, self.projects[slug].meta.status == ProjectStatus::Active);
        if auto && active && now - self.last_limit_resume >= LIMIT_RESUME_GAP_SECS
            && let Some((_, tid)) = resume.first()
        {
            self.last_limit_resume = now;
            self.resume_from_park(slug, tid, true, None);
        }
        self.run_transient_retries(slug, now);
        self.tick_schedules(slug, now);
        self.emit_activity(slug);
        self.watch_stalls(slug, now);
    }

    pub(crate) fn tick(&mut self) {
        let now = self.now();
        let mono_now = self.mono_now();
        self.check_presence();
        self.flush_wake_resumes();
        let slugs: Vec<String> = self.projects.keys().cloned().collect();
        for slug in &slugs {
            self.tick_project(slug, now, mono_now);
        }
        if now - self.last_sweep >= 3600 {
            self.last_sweep = now;
            for slug in &slugs {
                self.sweep_idle(slug, now);
                self.collect_checkpoints(slug, now);
                self.collect_raw_logs(slug, now);
            }
            self.sweep_builds(now);
        }
        if now - self.last_dream_sweep >= 3600 {
            let trigger = if self.last_dream_sweep == 0 { DreamTrigger::InboxOnly } else { DreamTrigger::Hourly };
            self.last_dream_sweep = now;
            for slug in &slugs {
                self.maybe_curate(slug, trigger);
            }
        } else {
            for slug in &slugs {
                let retry = self.projects.get(slug).and_then(|p| {
                    let coord_holds_inbox = p.coord.as_ref().is_some_and(|r| r.q.inbox_taken > 0) || p.queue.iter().any(|q| q.inbox_taken > 0);
                    (!coord_holds_inbox).then_some(p.dream_retry).flatten()
                });
                if let Some(trigger) = retry {
                    self.maybe_curate(slug, trigger);
                }
            }
        }
        if now - self.last_routing_sweep >= crate::routing::HARVEST_INTERVAL_SECS {
            self.last_routing_sweep = now;
            for slug in &slugs {
                self.harvest_routing(slug, crate::routing::HarvestTrigger::Hourly);
            }
        }
        self.start_queued();
    }

    /// Tell the UI which threads have a turn in flight and what each is doing, when that changed.
    /// The last-event time alone is refreshed at most every five seconds.
    pub(crate) fn emit_activity(&mut self, slug: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let mut items: Vec<crate::activity::ThreadActivity> = p
            .live
            .iter()
            .filter(|(_, l)| l.in_turn && l.session.is_some())
            .map(|(tid, l)| crate::activity::ThreadActivity {
                tid: tid.clone(),
                action: l.action.clone(),
                action_since: l.action_since,
                turn_started: l.turn_started,
                last_event: l.last_event,
                queued: p.rt.get(tid).map_or(0, |rt| rt.held.len()),
                steps: p.threads.get(tid).and_then(|t| t.steps.as_ref()).and_then(|s| s.glance(Some(l.turn_started))),
                wait: l.planned_wait.as_ref().map(|w| (w.job.clone(), w.until)),
                perm_review: l.active_perm_review(),
            })
            .collect();
        items.sort_by(|a, b| a.tid.cmp(&b.tid));
        let same = items.len() == p.activity_sent.len()
            && items.iter().zip(&p.activity_sent).all(|(a, b)| a.tid == b.tid && a.action == b.action && a.action_since == b.action_since && a.turn_started == b.turn_started && a.queued == b.queued && a.steps == b.steps && a.wait == b.wait && a.perm_review == b.perm_review && a.last_event - b.last_event < 5);
        if same {
            return;
        }
        p.activity_sent = items.clone();
        self.emit(UiEvent::Activity { slug: slug.to_owned(), items });
    }

    /// Resume a thread parked on a usage limit: `auto` when the reset (plus grace) arrived,
    /// otherwise the user pressed Resume. The provider session continues from the turn the limit
    /// stopped; only this app-written nudge (or `custom_nudge`, from `switch_parked_model`) is
    /// sent, never the user's message again.
    pub(crate) fn resume_from_park(&mut self, slug: &str, tid: &str, auto: bool, custom_nudge: Option<String>) {
        let Some(t) = self.thread_mut(slug, tid) else { return };
        if t.state.park().is_none() {
            return;
        }
        // A handoff being prepared takes the pending turn to the other provider instead.
        if self.handoff_preparing(slug, tid) {
            if !auto {
                self.toast("Resume has to wait: a handoff of this thread is being prepared.");
            }
            return;
        }
        let Some(t) = self.thread_mut(slug, tid) else { return };
        // The message below ends the park; until then it no longer resumes by itself.
        if let ThreadState::WaitingOnYou(Wait::Limit(park)) = &mut t.state {
            park.auto = false;
        }
        // Once per limit: not re-armed until a turn completes normally.
        t.limit_continued = true;
        self.save_thread(slug, tid);
        let text = if auto { "Resumed after the limit reset" } else { "Resumed by you" };
        self.tr_note(slug, tid, format!("{text}."));
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: text.to_owned() });
        let nudge = custom_nudge.as_deref().unwrap_or("The usage limit has reset. Continue where you left off.");
        self.send_to_thread(slug, tid, nudge);
    }

    fn sweep_idle(&mut self, slug: &str, now: i64) {
        let stale: Vec<String> = self.projects.get(slug).map(|p| p.threads.values().filter(|t| t.state.kind() == StateKind::Idle && now - t.updated >= WEEK).map(|t| t.id.clone()).collect()).unwrap_or_default();
        for tid in stale {
            self.set_state(slug, &tid, &Ev::Resolve("Done: no activity for 7 days".into()));
        }
    }

    /// Remove raw CLI archives (`raw.jsonl*`) from threads that have
    /// been Done for [`RAW_LOG_KEEP_SECS`] (30 days), so total disk use stays bounded across
    /// threads while keeping the normalized transcript intact.
    fn collect_raw_logs(&self, slug: &str, now: i64) {
        const RAW_LOG_KEEP_SECS: i64 = 30 * 86_400;
        let Some(p) = self.projects.get(slug) else { return };
        for t in p.threads.values() {
            let live = p.live.get(&t.id).is_some_and(|l| l.holds_slot());
            if live {
                continue;
            }
            let expired = t.state.resolved_at().is_some_and(|r| now - r >= RAW_LOG_KEEP_SECS);
            if expired {
                self.store.remove_raw_logs(slug, &t.id);
            }
        }
    }

    /// Hourly, off the hub thread (`crate::builds::sweep`): make each Rust repository's seed from
    /// its newest done build, and remove build output from the worktrees of threads merged or
    /// marked done long enough ago (Loom Settings > Workflow). Only threads with a Loom-made
    /// worktree and no turn in flight are listed. One plan per worktree folder in use (a project
    /// can have its own), always with the Loom folder. One sweep at a time.
    fn sweep_builds(&mut self, now: i64) {
        if self.builds_sweeping {
            return;
        }
        let delay = self.cfg.build_cleanup.delay_secs();
        let plan_for = |root: PathBuf| crate::builds::SweepPlan { root, reuse: self.cfg.reuse_builds, repos: Vec::new(), research: Vec::new(), now };
        let loom_root = self.store.worktree_root(&self.cfg);
        let mut plans: BTreeMap<PathBuf, crate::builds::SweepPlan> = BTreeMap::from([(loom_root.clone(), plan_for(loom_root.clone()))]);
        for (slug, p) in &self.projects {
            let root = self.store.project_worktree_root(&self.cfg, &p.meta);
            // The environment the project's threads get, so the sweep asks the same rustc.
            let env = crate::model::merged_env(&self.cfg.env, &p.meta.env);
            for r in &p.meta.repos {
                let done = p
                    .threads
                    .values()
                    .filter(|t| t.state.kind() == StateKind::Resolved && t.branch().is_some() && t.imported.is_none() && t.repo() == Some(r.name.as_str()))
                    // Never the repository's own checkout, and never a thread with work in flight.
                    .filter(|t| std::path::Path::new(&t.cwd) != std::path::Path::new(&r.path) && !p.live.get(&t.id).is_some_and(|l| l.holds_slot()))
                    .map(|t| crate::builds::DoneThread { tid: t.id.clone(), worktree: PathBuf::from(&t.cwd), due: delay.is_some_and(|d| t.state.resolved_at().is_some_and(|at| now - at >= d)) })
                    .collect();
                plans.entry(root.clone()).or_insert_with(|| plan_for(root.clone())).repos.push(crate::builds::RepoPlan { slug: slug.clone(), repo: r.name.clone(), path: PathBuf::from(&r.path), env: env.clone(), done });
            }
            // Sweep ignored build outputs inside resolved or long-idle research threads' `work/` clones.
            for t in p.threads.values().filter(|t| t.repo().is_none() && t.imported.is_none() && !p.live.get(&t.id).is_some_and(|l| l.holds_slot())) {
                let due = match t.state.kind() {
                    StateKind::Resolved => delay.is_some_and(|d| t.state.resolved_at().unwrap_or(t.updated) <= now - d),
                    StateKind::Idle => delay.is_some_and(|d| now - t.updated >= d),
                    StateKind::Queued
                    | StateKind::ReadyForReview
                    | StateKind::Stopped
                    | StateKind::Working
                    | StateKind::Landing
                    | StateKind::WaitingOnYou
                    | StateKind::Failed => false,
                };
                if due {
                    plans.entry(loom_root.clone()).or_insert_with(|| plan_for(loom_root.clone())).research.push(crate::builds::ResearchWork {
                        slug: slug.clone(),
                        tid: t.id.clone(),
                        work_dir: PathBuf::from(&t.cwd),
                        due: true,
                    });
                }
            }
        }
        // A folder with nothing to clean up and no seed to make or remove is skipped.
        let plans: Vec<crate::builds::SweepPlan> = plans.into_values().filter(|pl| pl.repos.iter().any(|r| !r.done.is_empty()) || !pl.research.is_empty() || crate::builds::loom_dir(&pl.root).exists()).collect();
        if plans.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        self.builds_sweeping = std::thread::Builder::new()
            .name("loom-builds".into())
            .spawn(move || {
                let mut report = crate::builds::SweepReport::default();
                for plan in &plans {
                    report.absorb(crate::builds::sweep(plan));
                }
                let _ = tx.send(HubMsg::BuildsSwept(report));
            })
            .is_ok();
    }

    /// The sweep's receipt: one toast when build output was removed, and a line in
    /// `run/builds.jsonl` with what it did and what it kept, and why. A seed note the last sweep
    /// already logged (a clone that cannot work on this volume) is not logged again.
    pub(crate) fn on_builds_swept(&mut self, report: crate::builds::SweepReport) {
        self.builds_sweeping = false;
        let repeat = report.seed_notes.is_empty() || report.seed_notes == self.build_notes;
        self.build_notes = report.seed_notes.clone();
        if report.removed.is_empty() && report.seeded.is_empty() && repeat {
            return;
        }
        let _ = self.store.append_jsonl(&self.store.run_dir().join("builds.jsonl"), &serde_json::json!({"ts": self.now(), "report": report}));
        if !report.removed.is_empty() {
            let who = crate::words::plural(report.removed.len(), "done thread");
            self.toast(if report.freed > 0 { format!("Freed {}: removed build output from {who}.", crate::words::size(report.freed)) } else { format!("Removed build output from {who}.") });
        }
    }

    // ---- crash recovery ---------------------------------------------------------------------

    /// Reconcile what a crash (or quit) left behind from pre-scanned recovery inputs.
    /// Nothing uncertain is ever replayed.
    fn apply_recovery_job(&mut self, slug: &str, job: RecoveryJob, scan: TranscriptScan) {
        let RecoveryJob { tid, state, pending_prompt, waiting_legacy } = job;
        let (items, queued) = match scan {
            TranscriptScan::Quiet { queued } => (None, queued),
            TranscriptScan::Full { items, maybe_handoff, folded } => {
                // Cut off mid-turn: leave the file as every Loom reads it.
                let _ = folded.then(|| self.store.write_rows(&self.store.transcript_path(slug, &tid), &items));
                let items = if maybe_handoff { self.recover_handoffs_items(slug, &tid, items) } else { items };
                let queued: VecDeque<(u64, String)> = items.iter().filter(|i| i.delivery() == Some(Delivery::Queued)).map(|i| (i.n, i.text().to_owned())).collect();
                (Some(items), queued)
            }
        };
        if !queued.is_empty()
            && let Some(p) = self.projects.get_mut(slug)
        {
            p.rt.entry(tid.clone()).or_default().held = queued;
        }
        let mid_send = items.as_ref().is_some_and(|it| it.iter().any(|i| i.delivery() == Some(Delivery::Sending)));
        match state {
            _ if waiting_legacy => {
                if mid_send {
                    self.halt_in_flight_thread(slug, &tid, items.unwrap_or_default());
                } else {
                    let prov = self.projects.get(slug).and_then(|p| p.threads.get(&tid)).map(|t| t.provider.as_str()).unwrap_or("claude");
                    self.set_state(slug, &tid, &Ev::Halted(format!("Ran on {prov}, which Loom no longer runs. Continue it on pi.")));
                }
            }
            StateKind::Queued => {
                let items = items.unwrap_or_default();
                let pending: Vec<(u64, String)> = items.iter().filter(|i| i.delivery() == Some(Delivery::Pending)).map(|i| (i.n, i.text().to_owned())).collect();
                if !mid_send && (pending_prompt || !pending.is_empty()) {
                    if let Some(p) = self.projects.get_mut(slug) {
                        let rt = p.rt.entry(tid.clone()).or_default();
                        rt.items = items;
                        rt.load_state = TranscriptLoad::Loaded;
                        rt.outbox = pending.into();
                    }
                } else {
                    self.halt_in_flight_thread(slug, &tid, items);
                }
            }
            StateKind::Working | StateKind::Landing => self.halt_in_flight_thread(slug, &tid, items.unwrap_or_default()),
            StateKind::ReadyForReview | StateKind::Idle | StateKind::Stopped | StateKind::WaitingOnYou | StateKind::Failed | StateKind::Resolved if mid_send => {
                self.halt_in_flight_thread(slug, &tid, items.unwrap_or_default());
            }
            StateKind::WaitingOnYou => {
                if let Some(mut items) = items
                    && items.iter_mut().fold(false, |any, i| expire_permission(&mut i.body) | any)
                {
                    let unsaved = self.store.write_rows(&self.store.transcript_path(slug, &tid), &items).is_err();
                    if let Some(rt) = self.projects.get_mut(slug).and_then(|p| p.rt.get_mut(&tid))
                        && rt.is_loaded()
                    {
                        rt.file.unsaved = unsaved;
                        rt.items = items;
                    }
                    self.set_state(slug, &tid, &Ev::Halted("Interrupted when Loom quit".into()));
                }
            }
            StateKind::ReadyForReview | StateKind::Idle | StateKind::Stopped | StateKind::Failed | StateKind::Resolved => {}
        }
    }

    pub(crate) fn apply_recovery(
        &mut self,
        slug: &str,
        jobs: Vec<RecoveryJob>,
        scanned: Vec<TranscriptScan>,
        running_turns: Vec<(PathBuf, serde_json::Value)>,
        uncertain: Vec<String>,
    ) {
        for (job, scan) in jobs.into_iter().zip(scanned) {
            self.apply_recovery_job(slug, job, scan);
        }
        let mut interrupted = false;
        let mut interrupted_user_id: Option<(u64, String)> = None;
        for (path, mut v) in running_turns {
            v["state"] = "interrupted".into();
            let _ = self.store.write_json(&path, &v);
            interrupted = true;
            if v["event"] == "user_message" {
                let turn_n = v["n"].as_u64().unwrap_or(0);
                if let Some(eid) = v["event_id"].as_str()
                    && interrupted_user_id.as_ref().is_none_or(|(n, _)| turn_n >= *n)
                {
                    interrupted_user_id = Some((turn_n, eid.to_owned()));
                }
            }
        }
        let interrupted_text: Option<String> = interrupted_user_id
            .and_then(|(_, eid)| eid.strip_prefix("m-").and_then(|s| s.parse::<u64>().ok()))
            .and_then(|entry_n| self.projects.get(slug)?.conv.iter().find(|c| c.n == entry_n && matches!(c.body, ConvBody::User { .. })).map(|c| c.text().to_owned()))
            .filter(|t| !t.trim().is_empty());
        let ledger = self.store.project_dir(slug).join("dispatch.jsonl");
        for u in &uncertain {
            let key = u.rsplit('(').next().unwrap_or("").trim_end_matches(')').to_owned();
            let _ = self.store.append_jsonl(&ledger, &DispatchRow { key, action: String::new(), state: DispatchState::Uncertain, detail: "interrupted before confirmation".into(), ts: self.now() });
        }
        if interrupted || !uncertain.is_empty() {
            let mut text = String::from("Loom quit while the coordinator was working on your last message. It was not re-sent automatically.");
            if !uncertain.is_empty() {
                text.push_str(&format!(" These actions may or may not have run and were not retried: {}.", uncertain.join(", ")));
            }
            self.conv_push(slug, ConvBody::System { text, interrupted: interrupted_text, memory_diff: None });
        }
    }

    fn halt_in_flight_thread(&mut self, slug: &str, tid: &str, mut items: Vec<TranscriptItem>) {
        // A turn was in flight. Its outcome is unknown, so it is not resumed or re-sent.
        if settle_after_crash(&mut items) {
            let unsaved = self.store.write_rows(&self.store.transcript_path(slug, tid), &items).is_err();
            if let Some(rt) = self.projects.get_mut(slug).and_then(|p| p.rt.get_mut(tid))
                && rt.is_loaded()
            {
                rt.file.unsaved = unsaved;
                rt.items = items;
            }
        }
        if let Some(t) = self.thread_mut(slug, tid) {
            t.pending_prompt = false;
        }
        self.tr_note(slug, tid, "Loom quit while this thread was working. Nothing was re-sent; send a message to continue from where it stopped.");
        self.set_state(slug, tid, &Ev::Halted("Interrupted when Loom quit".into()));
        // Whatever the cut-off turn left in the worktree is part of the thread's history.
        self.checkpoint(slug, tid, CheckpointKind::Turn, "Interrupted when Loom quit");
    }

    // ---- child process bookkeeping ----------------------------------------------------------

    fn children_path(&self) -> PathBuf {
        self.store.run_dir().join("children.json")
    }

    pub(crate) fn register_child(&self, pgid: i32, slug: &str, tid: &str) {
        let mut rows: Vec<ChildRow> = self.store.read_json(&self.children_path()).unwrap_or_default();
        rows.retain(|r| r.pgid != pgid);
        rows.push(ChildRow { pgid, slug: slug.to_owned(), tid: tid.to_owned(), hub_pid: std::process::id(), started: self.now() });
        let _ = self.store.write_json(&self.children_path(), &rows);
    }

    pub(crate) fn unregister_child(&self, pgid: i32) {
        let mut rows: Vec<ChildRow> = self.store.read_json(&self.children_path()).unwrap_or_default();
        let before = rows.len();
        rows.retain(|r| r.pgid != pgid);
        if rows.len() != before {
            let _ = self.store.write_json(&self.children_path(), &rows);
        }
    }

    /// Liveness check at launch: worker process groups left by a hub that is no longer running
    /// are terminated, so a stale worker can never keep editing after its app is gone.
    pub(crate) fn reap_stale_children(&self) {
        let rows: Vec<ChildRow> = self.store.read_json(&self.children_path()).unwrap_or_default();
        if rows.is_empty() {
            return;
        }
        let before = rows.len();
        let mut kept = Vec::new();
        for r in rows {
            // SAFETY: signal 0 only checks that the pid exists; it sends nothing.
            let hub_alive = r.hub_pid != std::process::id() && unsafe { libc::kill(r.hub_pid as i32, 0) } == 0;
            if hub_alive {
                // Another running Loom owns it.
                kept.push(r);
            } else if r.pgid > 1 && loom_engine::proc::is_alive(r.pgid) {
                loom_engine::proc::terminate(r.pgid);
            }
        }
        if kept.len() != before {
            let _ = self.store.write_json(&self.children_path(), &kept);
        }
    }

    /// Hold a `caffeinate -i` assertion while any thread is working (setting, default on).
    pub(crate) fn update_keep_awake(&mut self) {
        let working = self.cfg.keep_awake && !self.stopping && self.projects.values().any(|p| p.live.values().any(|l| l.holds_slot()));
        match (working, self.caffeinate.is_some()) {
            (true, false) => {
                // Long-lived, and started while worktree preparation may be running git on another
                // thread: the spawn must not overlap any other (`loom_engine::proc::spawn_locked`).
                let bin = self.caffeinate_bin.as_deref().unwrap_or_else(|| std::path::Path::new("/usr/bin/caffeinate"));
                self.caffeinate = loom_engine::proc::spawn_locked(std::process::Command::new(bin).args(["-i", "-w", &std::process::id().to_string()]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())).ok();
            }
            (false, true) => {
                if let Some(mut c) = self.caffeinate.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
            _ => {}
        }
    }

    pub(crate) fn stop_everything(&mut self) {
        self.stopping = true;
        let slugs: Vec<String> = self.projects.keys().cloned().collect();
        for slug in slugs {
            self.halt_project(&slug);
        }
        self.shutdown_review_worker();
        self.shutdown_search_worker();
        self.shutdown_checkpoint_worker();
        if let Some(pm) = self.power_monitor.take() {
            pm.shutdown();
        }
        for handle in self.delete_handles.drain(..) {
            let _ = handle.join();
        }
        self.update_keep_awake();
    }

    fn shutdown_review_worker(&mut self) {
        if let Some(worker) = self.review_worker.take() {
            worker.shutdown();
        }
    }

    fn shutdown_search_worker(&mut self) {
        if let Some(worker) = self.search_worker.take() {
            worker.shutdown();
        }
    }

    pub(crate) fn search_messages(&mut self, slug: &str, ui_seq: u64, query: String) {
        self.search_seq += 1;
        let job_seq = self.search_seq;
        let Some(p) = self.projects.get(slug) else {
            if let Some(w) = &self.search_worker {
                w.cancel(job_seq);
            }
            self.emit(UiEvent::MessageSearch { slug: slug.to_owned(), seq: ui_seq, query, hits: Vec::new(), fallback_note: None });
            return;
        };
        if query.trim().is_empty() {
            if let Some(w) = &self.search_worker {
                w.cancel(job_seq);
            }
            self.emit(UiEvent::MessageSearch { slug: slug.to_owned(), seq: ui_seq, query, hits: Vec::new(), fallback_note: None });
            return;
        }
        let mut threads: Vec<(i64, String, String)> = p
            .threads
            .values()
            .map(|t| (t.updated, t.id.clone(), t.title.clone()))
            .collect();
        threads.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let threads: Vec<(String, String)> = threads.into_iter().map(|(_, id, title)| (id, title)).collect();
        let store = Store::with_fs(self.store.home.clone(), Arc::clone(self.store.fs()));
        let worker = self.search_worker.get_or_insert_with(|| SearchWorker::spawn(self.tx.clone()));
        worker.enqueue(SearchJob { slug: slug.to_owned(), ui_seq, job_seq, store, threads, query });
    }

    pub(crate) fn on_search_messages_done(
        &mut self,
        slug: String,
        ui_seq: u64,
        job_seq: u64,
        query: String,
        result: crate::search::SearchResult,
    ) {
        if job_seq != self.search_seq {
            return;
        }
        self.emit(UiEvent::MessageSearch {
            slug,
            seq: ui_seq,
            query,
            hits: result.hits,
            fallback_note: result.fallback_note,
        });
    }

    /// Stop the coordinator turn and close every worker process of a project, synchronously.
    fn halt_live_worker(&mut self, slug: &str, tid: &str, mut live: Live, joins: &mut Vec<std::thread::JoinHandle<()>>) {
        let pgid = live.pgid;
        let had_session = live.session.is_some();
        if let Some(mut s) = live.session.take() {
            if live.in_turn {
                let _ = s.interrupt();
            }
            joins.push(std::thread::spawn(move || s.close()));
        }
        self.unregister_child(pgid);
        self.expire_permissions(slug, tid);
        if live.preparing && !had_session {
            self.set_state(slug, tid, &Ev::Enqueued);
        } else if live.in_turn || live.pending_turns > 0 {
            let pending: Vec<(u64, String)> = self
                .projects
                .get_mut(slug)
                .and_then(|p| p.rt.get_mut(tid))
                .map(|rt| {
                    rt.after_interrupt = false;
                    rt.outbox.drain(..).collect()
                })
                .unwrap_or_default();
            for (n, _) in &pending {
                self.set_delivery(slug, tid, *n, Delivery::Queued);
            }
            if !pending.is_empty()
                && let Some(rt) = self.rt(slug, tid)
            {
                for item in pending.into_iter().rev() {
                    rt.held.push_front(item);
                }
            }
            let why = if self.stopping { "Loom quit while this thread was working. Nothing was re-sent; send a message to continue from where it stopped." } else { "Stopped because the project was paused. Nothing will be re-sent on resume." };
            self.tr_note(slug, tid, why);
            self.set_state(slug, tid, &Ev::Halted(if self.stopping { "Interrupted when Loom quit".into() } else { "Paused".into() }));
            self.checkpoint(slug, tid, CheckpointKind::Turn, if self.stopping { "Interrupted when Loom quit" } else { "Stopped: the project was paused" });
        }
    }

    fn halt_project(&mut self, slug: &str) {
        self.cancel_handoffs(slug);
        self.cancel_advisors(slug);
        self.cancel_btw(slug, false);
        self.cancel_all_improves(slug, !self.stopping);
        self.cancel_project_queries(slug, !self.stopping);
        let paused = self.cancel_coord(slug, (!self.stopping).then_some("paused"));
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.queue.extend(paused);
        let dropped: Vec<String> = p
            .queue
            .drain(..)
            .filter_map(|q| match q.event {
                Event::UserMessage { text, .. } | Event::Repair { original: text, .. } => Some(clip(&text, 80)),
                Event::GithubDigest { original: text, .. } | Event::ThreadDigest { original: text, .. } | Event::ReadBatch { original: text, .. } if q.origin == Origin::User && !text.trim().is_empty() => Some(clip(&text, 80)),
                Event::ThreadReports { body } => { p.checkin.pending.push(crate::checkin::PendingReport::other(body)); None }
                Event::CatchUp { body, away_secs } => {
                    p.checkin.pending.push(crate::checkin::PendingReport::other(body));
                    p.checkin.batch.catch_up = Some(away_secs);
                    None
                }
                Event::GithubDigest { .. } | Event::ThreadDigest { .. } | Event::ReadBatch { .. } | Event::ProjectCreated | Event::RemoteOpDone { .. } | Event::ProjectQueryDone { .. } => None,
            })
            .collect();
        let mono_now = self.clock.monotonic();
        p.checkin.due = (!p.checkin.pending.is_empty()).then_some(mono_now);
        let lives: Vec<(String, Live)> = p.live.drain().collect();
        self.save_checkin(slug);
        if !dropped.is_empty() && !self.stopping {
            self.note(slug, format!("Paused before the coordinator answered: {}. Send it again after resuming if you still need it.", dropped.iter().map(|d| format!("\"{d}\"")).collect::<Vec<_>>().join(", ")));
        }
        let mut joins = Vec::new();
        for (tid, live) in lives {
            self.halt_live_worker(slug, &tid, live, &mut joins);
        }
        for j in joins {
            let _ = j.join();
        }
    }

    // ---- project lifecycle ------------------------------------------------------------------

    pub(crate) fn pause(&mut self, slug: &str) {
        self.halt_project(slug);
        self.deactivate_project_autopilot(slug);
        self.clear_stalls(slug);
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.meta.status = ProjectStatus::Paused;
        let meta = p.meta.clone();
        self.save_project(slug);
        self.emit(UiEvent::Project(meta));
        self.emit_projects();
        self.emit_coord(slug);
        self.update_keep_awake();
    }

    pub(crate) fn resume(&mut self, slug: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        // Resume accepts messages again; it does not replay anything that was interrupted.
        p.meta.status = ProjectStatus::Active;
        let meta = p.meta.clone();
        self.save_project(slug);
        self.emit(UiEvent::Project(meta));
        self.emit_projects();
        self.start_queued();
    }

    pub(crate) fn archive(&mut self, slug: &str) {
        self.halt_project(slug);
        self.flush_checkpoints_for_project(slug);
        let Some(mut p) = self.projects.remove(slug) else { return };
        p.meta.status = ProjectStatus::Archived;
        let _ = self.store.save_project(&p.meta);
        let dest = self.store.archive_dir().join(slug);
        let _ = std::fs::create_dir_all(self.store.archive_dir());
        if let Err(e) = std::fs::rename(self.store.project_dir(slug), &dest) {
            self.toast(format!("Could not archive: {e}"));
            self.projects.insert(slug.to_owned(), p);
            return;
        }
        self.emit(UiEvent::ProjectGone { slug: slug.to_owned() });
        self.emit_projects();
    }

    pub(crate) fn unarchive(&mut self, slug: &str) {
        let src = self.store.archive_dir().join(slug);
        if let Err(e) = std::fs::rename(&src, self.store.project_dir(slug)) {
            self.toast(format!("Could not unarchive: {e}"));
            return;
        }
        if let Ok(mut meta) = self.store.load_project(slug) {
            meta.status = ProjectStatus::Active;
            let _ = self.store.save_project(&meta);
        }
        self.load_project(slug);
        self.emit_projects();
    }

    /// Delete the project's own records. Branches are always kept. Worktrees are removed only on
    /// request, only when clean, and only when no running process holds them; dirty or held ones
    /// are left in place and listed in a recovery manifest with plain-English holder sentences.
    /// Process inspection and worktree removal run off the hub thread.
    ///
    /// With worktrees to remove, each repository's `teardown_cmd` runs first, off the hub thread
    /// and before anything is stopped. If one fails the project stays as it is and the UI is told
    /// (`UiEvent::DeleteBlocked`): the user cancels, or sends the delete again with
    /// `skip_teardown` (Delete Anyway), which never runs the failed teardown a second time.
    pub(crate) fn delete(&mut self, slug: &str, worktrees: DeleteWorktrees) {
        let remove = worktrees != DeleteWorktrees::Keep;
        let teardown_left = if worktrees == DeleteWorktrees::RemoveWithoutTeardown { self.teardown_left.remove(slug) } else { None };
        if worktrees == DeleteWorktrees::Remove && self.preflight_teardown(slug) {
            return;
        }
        self.delete_now(slug, remove, teardown_left);
    }

    /// Start the teardowns of a delete that removes worktrees. `false`: no repository has one, so
    /// the delete goes straight on.
    fn preflight_teardown(&mut self, slug: &str) -> bool {
        let archived = !self.projects.contains_key(slug);
        let dir = if archived { self.store.archive_dir().join(slug) } else { self.store.project_dir(slug) };
        let threads: Vec<ThreadMeta> = match self.projects.get(slug) {
            Some(p) => p.threads.values().cloned().collect(),
            None => std::fs::read_dir(dir.join("threads")).map(|rd| rd.flatten().filter_map(|e| self.store.read_json(&e.path().join("thread.json")).ok()).collect()).unwrap_or_default(),
        };
        let Some(project) = self.store.read_json::<Project>(&dir.join("project.json")).ok() else { return false };
        let has_teardown = |t: &ThreadMeta| t.branch().is_some() && t.imported.is_none() && t.repo().and_then(|r| project.repos.iter().find(|x| x.name == r)).is_some_and(|r| !r.teardown_cmd.trim().is_empty());
        if !threads.iter().any(has_teardown) {
            return false;
        }
        let env = crate::model::merged_env(&self.cfg.env, &project.env);
        let (tx, slug_owned) = (self.tx.clone(), slug.to_owned());
        let spawned = std::thread::Builder::new().name(format!("loom-teardown-{slug}")).spawn(move || {
            let candidates = delete_candidates(&threads, &project.repos);
            let results = run_teardowns(&candidates, &slug_owned, &env, true);
            let left = candidates.iter().filter(|c| !c.3).filter_map(|c| Some((c.0.id.clone(), worktree_status(&c.1)?))).collect();
            let failures = candidates.iter().zip(results).filter_map(|(c, (_, warn))| warn.map(|w| (c.0.title.clone(), w))).collect();
            let _ = tx.send(HubMsg::TeardownChecked { slug: slug_owned, failures, left });
        });
        if let Err(e) = spawned {
            self.toast(format!("Could not start the teardown ({e}). Retry."));
        }
        true
    }

    /// The teardowns of a delete finished: go on, or hold the delete for the user's choice.
    pub(crate) fn on_teardown_checked(&mut self, slug: &str, failures: Vec<(String, String)>, left: HashMap<String, String>) {
        if failures.is_empty() {
            self.delete_now(slug, true, Some(left));
        } else {
            self.teardown_left.insert(slug.to_owned(), left);
            self.emit(UiEvent::DeleteBlocked { slug: slug.to_owned(), failures });
        }
    }

    /// The delete itself. `teardown_left`: this delete's teardowns already ran, and these thread
    /// worktrees, clean before that, had this [`worktree_status`] right after. That much is the
    /// teardown's to remove. Anything else that is there now is the user's, and keeps the worktree.
    fn delete_now(&mut self, slug: &str, remove_worktrees: bool, teardown_left: Option<HashMap<String, String>>) {
        let running: HashSet<String> = self.projects.get(slug).map(|p| p.live.iter().filter(|(_, l)| l.in_turn || l.preparing).map(|(t, _)| t.clone()).collect()).unwrap_or_default();
        self.halt_project(slug);
        self.flush_checkpoints_for_project(slug);
        let archived = !self.projects.contains_key(slug);
        let dir = if archived { self.store.archive_dir().join(slug) } else { self.store.project_dir(slug) };
        let threads: Vec<ThreadMeta> = match self.projects.remove(slug) {
            Some(p) => p.threads.into_values().collect(),
            None => std::fs::read_dir(dir.join("threads")).map(|rd| rd.flatten().filter_map(|e| self.store.read_json(&e.path().join("thread.json")).ok()).collect()).unwrap_or_default(),
        };
        let project: Option<Project> = self.store.read_json::<Project>(&dir.join("project.json")).ok();
        let repos: Vec<Repo> = project.as_ref().map(|p| p.repos.clone()).unwrap_or_default();
        self.prune_checkpoints(slug, &repos);
        let seeds_root = project.as_ref().map_or_else(|| self.store.worktree_root(&self.cfg), |p| self.store.project_worktree_root(&self.cfg, p));
        let job = DeleteWorkerJob {
            slug: slug.to_owned(),
            dir,
            seeds_root,
            store: self.store.clone(),
            now: self.now(),
            tx: self.tx.clone(),
            threads,
            repos,
            running,
            remove_worktrees,
            teardown_left,
            self_pid: std::process::id() as i32,
        };
        self.emit(UiEvent::ProjectGone { slug: slug.to_owned() });
        self.emit_projects();
        match std::thread::Builder::new().name(format!("loom-delete-{slug}")).spawn(move || run_delete_project_worker(job)) {
            Ok(handle) => self.delete_handles.push(handle),
            Err(e) => {
                self.toast(format!("Could not start background delete thread ({e}). Retry."));
                self.emit_projects();
            }
        }
    }

    pub(crate) fn on_project_deleted(&mut self, _slug: &str, toasts: Vec<String>) {
        self.delete_handles.retain(|h| !h.is_finished());
        for t in toasts {
            self.toast(t);
        }
        self.emit_projects();
    }

    // ---- review and merge -------------------------------------------------------------------

    pub(crate) fn load_review(&mut self, slug: &str, tid: &str) {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        self.review_seq = self.review_seq.wrapping_add(1);
        let seq = self.review_seq;
        let key = (slug.to_owned(), tid.to_owned());
        self.review_inflight.insert(key, seq);

        let repo_path = t.repo().and_then(|r| self.projects.get(slug).and_then(|p| p.meta.repo(r))).map(|r| PathBuf::from(&r.path));
        let orig_base_oid = t.base_oid().map(str::to_owned);
        let branch = t.branch().map(str::to_owned);
        let base = t.base().map(str::to_owned);

        // Threads without a branch run no git commands; complete inline while still fencing any
        // older in-flight load via `review_inflight`.
        if branch.is_none() {
            if let Some(worker) = &self.review_worker {
                worker.cancel_thread(slug, tid, seq);
            }
            let data = ReviewData {
                facts: GitFacts::default(),
                new_base: None,
                diff: String::new(),
                blocker: Some("This thread has no branch to review.".to_owned()),
                merge_cmd: String::new(),
                modified_tests: Vec::new(),
                verification: crate::artifacts::VerificationBundle::default(),
            };
            self.on_review_loaded(slug, tid, seq, orig_base_oid, data);
            return;
        }

        let thread_dir = self.store.thread_dir(slug, tid);
        let outbox_dir = self.store.outbox_dir(slug, tid);
        let library_artifacts_dir = self.store.library_dir(slug).join("artifacts").join(tid);
        let worker = self.review_worker.get_or_insert_with(|| ReviewWorker::spawn(self.tx.clone()));
        worker.enqueue(ReviewJob {
            slug: slug.to_owned(),
            tid: tid.to_owned(),
            seq,
            cwd: PathBuf::from(&t.cwd),
            repo_path,
            orig_base_oid,
            branch,
            base,
            thread_dir,
            outbox_dir,
            library_artifacts_dir,
        });
    }

    pub(crate) fn on_review_loaded(&mut self, slug: &str, tid: &str, seq: u64, orig_base_oid: Option<String>, data: ReviewData) {
        let key = (slug.to_owned(), tid.to_owned());
        if self.review_inflight.get(&key) != Some(&seq) {
            return;
        }
        self.review_inflight.remove(&key);

        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        if let Some(oid) = data.new_base
            && t.base_oid() == orig_base_oid.as_deref()
            && let Some(tm) = self.thread_mut(slug, tid)
            && let Workspace::Worktree { base_oid, .. } = &mut tm.workspace
        {
            *base_oid = Some(oid);
        }
        // Preserve `git.landed` for Resolved threads whose PR was squash/rebase-merged on GitHub
        // (where local `git_facts` may report `landed == false` because base was not fast-forwarded
        // or the PR was squashed).
        let keep_landed = t.state.kind() == StateKind::Resolved && (t.git.landed || t.pr.as_ref().is_some_and(|p| p.state == crate::pr::PrState::Merged));
        let landed = data.facts.landed || keep_landed;
        if let Some(tm) = self.thread_mut(slug, tid) {
            tm.git = data.facts.clone();
            tm.git.landed = landed;
        }
        self.carry_forward_on_clean_rebase(slug, tid);
        // Landing by observation: merged outside the app counts, including a thread that was
        // previously closed by hand as "Marked done". Never clobber an in-flight merge job; it
        // records its own outcome when it finishes.
        if data.facts.landed
            && !self.merge_in_flight(slug, tid)
            && matches!(t.state, ThreadState::ReadyForReview { .. } | ThreadState::Idle { .. } | ThreadState::Failed { .. } | ThreadState::Stopped { .. } | ThreadState::Landing)
        {
            self.set_state(slug, tid, &Ev::Landed);
        } else {
            if landed
                && let Some(ThreadState::Resolved { why, .. }) = self.thread_mut(slug, tid).map(|tm| &mut tm.state)
                && why == "Marked done"
            {
                *why = "Merged".into();
            }
            self.save_thread(slug, tid);
            self.emit_threads(slug);
        }
        let declared_writes = crate::checkpoint::union_declared_writes(&self.store.read_turn_changes(slug, tid));
        self.emit(UiEvent::Review { slug: slug.to_owned(), tid: tid.to_owned(), diff: data.diff, blocker: data.blocker, merge_cmd: data.merge_cmd, modified_tests: data.modified_tests, declared_writes, verification: data.verification });
        self.emit_comments(slug, tid);
        // Opening Review also re-reads the thread's pull request, when it has one.
        self.refresh_pr(slug, tid);
    }

    /// Canonical key for a repository checkout path, so symlinked or unnormalized paths pointing
    /// at the same checkout serialize merges together.
    pub(crate) fn merge_repo_key(repo_path: &str) -> PathBuf {
        std::fs::canonicalize(repo_path).unwrap_or_else(|_| PathBuf::from(repo_path))
    }

    /// True while a background merge job is in flight for `(slug, tid)`.
    pub(crate) fn merge_in_flight(&self, slug: &str, tid: &str) -> bool {
        self.merges_in_flight.contains_key(&(slug.to_owned(), tid.to_owned()))
    }

    /// True while the thread is `Landing` or still has a background merge job in flight.
    pub(crate) fn is_landing(&self, slug: &str, tid: &str) -> bool {
        self.merge_in_flight(slug, tid)
            || self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.state.kind() == StateKind::Landing)
    }

    /// True while another merge job is already running against the same repository checkout.
    pub(crate) fn repo_merge_in_flight(&self, repo_path: &str) -> bool {
        let key = Self::merge_repo_key(repo_path);
        self.merges_in_flight.values().any(|p| *p == key)
    }

    /// Record a background merge job started for `(slug, tid)` against `repo_path`.
    pub(crate) fn begin_merge_flight(&mut self, slug: &str, tid: &str, repo_path: &str) {
        self.merges_in_flight.insert((slug.to_owned(), tid.to_owned()), Self::merge_repo_key(repo_path));
    }

    /// Clear the in-flight merge record for `(slug, tid)` when its background job finishes.
    pub(crate) fn end_merge_flight(&mut self, slug: &str, tid: &str) {
        self.merges_in_flight.remove(&(slug.to_owned(), tid.to_owned()));
    }

    /// The user pressed Merge. Runs off the hub thread; never pushes, never forces.
    ///
    /// - `MergeTarget::GitHubPr`: merges an open pull request on GitHub (`merge_pr`), or checks
    ///   GitHub first (`check_and_merge`) so an already-merged PR reconciles cleanly and a missing
    ///   PR refuses without silently falling back to a local merge.
    /// - `MergeTarget::LocalOnly`: explicitly merges locally into the base branch (`git::merge`).
    ///
    /// Every merge goes through here: unsettled safeguards at the thread's head refuse it, named,
    /// with no bypass. Allowed while a project is paused (merging spawns no worker and spends no
    /// tokens), provided the thread is not working, preparing, queued, or holding pending outbox
    /// messages.
    fn validate_merge_target(&mut self, slug: &str, tid: &str) -> Option<(ThreadMeta, Repo, String, String)> {
        let t = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned()?;
        if self.is_landing(slug, tid) {
            return None;
        }
        if self.rebase_fetching.contains(&(slug.to_owned(), tid.to_owned())) {
            self.toast("This thread is rebasing. Wait for the rebase to finish before merging.");
            return None;
        }
        let busy = t.state.kind() == StateKind::Working
            || self.prep_inflight.contains(&(slug.to_owned(), tid.to_owned()))
            || self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.holds_slot());
        if busy {
            self.toast("The thread is still working. Stop it or wait before merging.");
            return None;
        }
        let has_outbox = self.projects.get(slug).and_then(|p| p.rt.get(tid)).is_some_and(|rt| !rt.outbox.is_empty());
        if t.state.kind() == StateKind::Queued || has_outbox {
            self.toast("This thread has a pending message waiting to run. Wait for it to finish before merging.");
            return None;
        }
        let gate_started = self.clock.monotonic();
        let refusal = self.check_refusal(slug, tid);
        let gate_ms = self.clock.monotonic().saturating_duration_since(gate_started).as_millis() as u64;
        let gate_out = if refusal.is_none() { PipelineOutcome::Resolved } else { PipelineOutcome::Churn };
        self.record_pipeline(slug, PipelineEvent::new(tid, TurnPhase::Gate, "land", gate_ms, gate_out).with_cost(Some(0.0)));
        if let Some(refusal) = refusal {
            self.toast(refusal);
            self.emit_checks(slug, tid);
            return None;
        }
        if let Some(refusal) = self.link_refusal(slug, &t) {
            self.toast(refusal);
            return None;
        }
        let repo = t.repo().and_then(|r| self.projects.get(slug).and_then(|p| p.meta.repo(r))).cloned()?;
        let (branch, base) = (t.branch()?.to_owned(), t.base()?.to_owned());
        if self.repo_merge_in_flight(&repo.path) {
            self.toast(format!("Another merge is already running in {}. Wait for it to finish, then try again.", repo.name));
            return None;
        }
        if self.git_facts(slug, &t).dirty {
            self.toast("The thread has uncommitted changes; ask it to commit first.");
            return None;
        }
        Some((t, repo, branch, base))
    }

    pub(crate) fn merge(&mut self, slug: &str, tid: &str, target: super::MergeTarget) {
        self.proceed_merge(slug, tid, target, super::LandRebaseState::Check);
    }

    pub(crate) fn proceed_merge(&mut self, slug: &str, tid: &str, target: super::MergeTarget, rebase_state: super::LandRebaseState) {
        self.flush_checkpoints_for(slug, tid);
        let Some((t, repo, branch, base)) = self.validate_merge_target(slug, tid) else { return };
        let check_rebase = rebase_state == super::LandRebaseState::Check;
        let push_rebased = rebase_state == super::LandRebaseState::Rebased;
        match target {
            super::MergeTarget::GitHubPr => {
                if let Some(pr) = self.live_pr(slug, &t) {
                    if check_rebase && pr.state == crate::pr::PrState::Open && self.needs_host_rebase_before_land(slug, &t) {
                        self.start_host_rebase(slug, tid, super::HostRebasePurpose::Merge(target));
                        return;
                    }
                    return self.merge_pr(slug, &t, &repo.path, (&branch, &base), pr, push_rebased);
                }
                if self.pull_requests_on(slug) {
                    return self.check_and_merge(slug, &t, &repo.path, &branch, &base, false);
                }
                if let Some(pr) = t.pr.as_ref().filter(|p| p.state == crate::pr::PrState::Merged) {
                    self.toast(format!("Pull request #{} is already merged on GitHub. Turn on Pull requests in Settings to mark this thread merged.", pr.number));
                } else {
                    self.toast("Pull requests are turned off for this project. Enable Pull requests in Settings, or use Merge locally.");
                }
                return;
            }
            super::MergeTarget::LocalOnly => {
                if let Some(pr) = t.pr.as_ref().filter(|p| p.state == crate::pr::PrState::Merged) {
                    self.toast(format!("Pull request #{} is already merged on GitHub. Turn on Pull requests in Settings to mark this thread merged.", pr.number));
                    return;
                }
                if check_rebase && !self.pull_requests_on(slug) && self.needs_host_rebase_before_land(slug, &t) {
                    self.start_host_rebase(slug, tid, super::HostRebasePurpose::Merge(target));
                    return;
                }
                if self.pull_requests_on(slug) {
                    return self.check_and_merge(slug, &t, &repo.path, &branch, &base, true);
                }
            }
        }
        self.begin_merge_flight(slug, tid, &repo.path);
        self.set_state(slug, tid, &Ev::MergeStarted);
        let (tx, s, th) = (self.tx.clone(), slug.to_owned(), tid.to_owned());
        std::thread::spawn(move || {
            let repo_path = std::path::Path::new(&repo.path);
            let unsigned = crate::pr::unsigned_commit_count(repo_path, &branch, &base);
            let result = crate::git::merge(repo_path, &base, &branch).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::Merged { slug: s, tid: th, result, unsigned });
        });
    }

    pub(crate) fn on_merged(&mut self, slug: &str, tid: &str, result: Result<MergeOutcome, String>, unsigned: usize) {
        self.end_merge_flight(slug, tid);
        match result {
            Ok(MergeOutcome::Merged) => {
                if let Some(tm) = self.thread_mut(slug, tid) {
                    tm.git.landed = true;
                }
                if unsigned > 0 {
                    let commits = crate::words::plural(unsigned, "commit");
                    let warn = format!(
                        "Merged into the base branch locally, but {commits} remain unsigned (this repository has commit.gpgsign=true). Re-sign before pushing, or enable Pull requests in Settings for Sign-at-Land."
                    );
                    self.toast(warn.clone());
                    self.tr_note(slug, tid, warn);
                } else {
                    self.tr_note(slug, tid, "Merged into the base branch locally. Nothing was pushed.");
                }
                self.set_state(slug, tid, &Ev::MergeDone);
                self.settle_remote_ops_for_thread(slug, tid, "Thread merged locally.");
                self.on_thread_landed(slug, tid, "Merged into the local base branch.".to_owned());
                self.emit_base_ahead(slug);
            }
            Ok(MergeOutcome::Conflict(paths)) => {
                let list = paths.join(", ");
                self.tr_note(slug, tid, format!("The merge hit conflicts in {list} and was aborted. The base branch is unchanged."));
                self.set_state(slug, tid, &Ev::MergeConflict(clip(&list, 160)));
            }
            Err(e) => {
                self.toast(format!("Merge not started: {e}"));
                // Back to review; nothing changed.
                self.set_state(slug, tid, &Ev::TurnCompleted { status: crate::report::ReportStatus::Done, question: None, has_changes: true, has_decision: false });
            }
        }
        self.load_review(slug, tid);
    }

    /// Whether any off-actor background job (merge, worktree prep, PR checkout, checkpoint, inline nit edit, or coordinator turn) is in flight.
    pub(crate) fn has_background_work(&self) -> bool {
        !self.merges_in_flight.is_empty() || !self.rebase_fetching.is_empty() || !self.prep_inflight.is_empty() || !self.pr_checkouts_in_flight.is_empty() || !self.checkpoints_pending.is_empty() || !self.review_edit_inflight.is_empty()
            || self.projects.values().any(|p| p.coord.is_some() || p.btw.is_some() || !p.improves.is_empty() || p.project_queries.values().any(|r| !r.cancelled) || p.proactive_ideas_pending || p.read_batch_in_flight.is_some() || (p.meta.status == ProjectStatus::Active && !p.queue.is_empty()) || p.live.values().any(|l| l.preparing))
    }

    /// Nothing in flight or about to start (see [`UiEvent::Idle`]).
    pub(crate) fn is_idle(&self) -> bool {
        // A paused project runs nothing; its kept reports wait for a resume.
        !self.has_background_work() && self.projects.values().all(|p| {
            p.meta.status != ProjectStatus::Active
                || (p.checkin.due.is_none() && p.checkin.pending.is_empty() && !p.curating && p.handoffs.is_empty() && p.advisors.is_empty()
                && p.threads.values().all(|t| !matches!(t.state, ThreadState::Queued { .. } | ThreadState::Working | ThreadState::Landing)))
        })
    }

    /// Apply a Loom Settings change: written to `config.json` first, then used. A field the file
    /// does not hold yet is written with the edit, and the rest of the file is kept as it is.
    pub(crate) fn update_config(&mut self, edit: ConfigEdit) {
        let mut saved = self.store.load_config();
        edit.apply_to(&mut saved);
        match self.store.save_config(&saved) {
            Ok(()) => {
                let before = self.cfg.clone();
                edit.apply_to(&mut self.cfg);
                self.update_keep_awake();
                // A new binary override takes effect now for the real CLI
                // (injected test providers stay as they are).
                if self.probe_state.real && before.pi_bin != self.cfg.pi_bin {
                    self.providers.insert("pi".to_owned(), super::real_provider(&self.cfg));
                    self.refresh_probes();
                    self.emit(UiEvent::Providers(self.probes.clone()));
                }
                // Projects that inherit a changed default use it at once (the UI resolves the same
                // defaults from `AppSettings`). A higher default cap may free queued threads, and a
                // new thread provider changes which plan meters a project's Usage tab shows.
                if before.default_threads != self.cfg.default_threads {
                    let slugs: Vec<String> = self.projects.keys().cloned().collect();
                    for slug in slugs {
                        if before.default_threads.provider != self.cfg.default_threads.provider {
                            self.emit_usage(&slug);
                        }
                        self.on_default_model_changed_for_routing(&slug);
                    }
                }
                if before.project_defaults() != self.cfg.project_defaults() {
                    self.start_queued();
                }
            }
            Err(e) => self.toast(format!("Loom Settings were not saved: {e:#}")),
        }
        self.emit_app_settings();
    }

    pub(crate) fn emit_app_settings(&self) {
        self.emit(UiEvent::AppSettings(AppSettings { cfg: self.cfg.clone(), home: self.store.home.clone(), worktree_root: self.store.worktree_root(&self.cfg), gh: self.gh_found.clone() }));
    }
}

/// Maximum raw `inbox.jsonl` candidates drained in a single offline dreaming pass.
const DREAM_INBOX_BATCH: usize = 64;
/// Minimum interval between routine hourly/over-budget dreaming passes (seconds).
const CURATE_COOLDOWN_SECS: i64 = 3600;
/// Maximum read-only tool-use turns (`Read`, `Glob`, `Grep`) for one memory dreaming pass.
const MAX_CURATE_TOOL_TURNS: u32 = 8;
/// Cap on the inline `MEMORY.md` index included in the dreaming prompt; full topic files live
/// under `memory/` and can be inspected on demand with `Read`/`Grep`.
const CURATE_INDEX_MAX_CHARS: usize = 24_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DreamTrigger {
    /// Called on demand from `Action::Remember`: run when over budget.
    OverBudgetOnly,
    /// Called on startup sweep: run only when `inbox.jsonl` is non-empty.
    InboxOnly,
    /// Called on hourly sweep: run when over budget or when `inbox.jsonl` is non-empty.
    Hourly,
}

/// The curator's instructions: incremental, ground-truth atomic patch dreaming, subsystem hubs, and candidate consolidation.
const CURATE_SYSTEM: &str = r#"You run an incremental memory dreaming pass for a project. You are given a compact memory inventory, the MEMORY.md index, deterministic lint findings, live thread statuses, recent git history, and (when present) pending memory candidates proposed by recent threads. Use Read, Glob, and Grep to inspect full sections under `memory/` (or other files inside the project data directory); rely on `<memory_lint>`, `<thread_status>`, and `<recent_git_log>` for repository ground truth rather than reading paths outside the current working directory.

Emit ONLY structured atomic operations, subsystem hub notes, and/or accepted candidates in one JSON object:
{"ops": [...], "files": [{"file": "hubs/<slug>.md", "content": "..."}], "remember": [...], "summary": "<one-line summary>"}

Allowed `op` values in `ops` (for topic files — never rewrite whole topic files in `files`):
- `merge`: merge duplicate/overlapping entries into `target_title` in `file` (`source_titles`, optional `source_file` when merging across files, optional `hook`, required `content`, optional `kind`, `paths`, `rejected_alternatives`).
- `update_hook`: tighten an entry's one-line index hook (`file`, `title`, `hook`).
- `add_paths`: attach repo-relative path globs to scope an entry (`file`, `title`, `paths`, optional `replace: true` to replace existing or dead globs; never allowed on `preferences.md` or `requirements.md`).
- `demote_archive`: move a historical or low-value entry from an active topic file into `archive.md` (`file`, `title`, optional `reason`).
- `mark_verified`: record ground-truth verification for an entry, e.g. updating a stale `(t-NNNN, pending)` entry after checking thread status or git log (`file`, `title`, optional `verified`, optional `hook`, optional `content`).
- `forget`: remove an obsolete or contradicted entry and write a tombstone (optional `file`, required `title`, optional `reason`).

In `files`, include ONLY subsystem synthesis hub notes under `hubs/<slug>.md` (3–6 concise hubs, each <= 4,000 chars, <= 20,000 chars total, linking to topic sections via `[Title](../decisions.md#slug)`; pass empty `content` to delete an obsolete hub). Topic-file entries in `files` are rejected.

In `remember`, include only worthwhile pending candidates from `<memory_candidates>` to save (`file`, `title`, optional `hook`, `content`, `kind`, optional `paths`, `rejected_alternatives`), omitting noise or duplicates of existing entries.

Rules:
- Never invent facts and never drop a still-valid decision, requirement, or user preference.
- Prefer `demote_archive` over `forget` for historical facts that should leave the active index without losing history.
- Keep `ops` focused and minimal; return `{"ops": [], "summary": "no changes needed"}` if nothing needs tidying."#;

const CURATE_SCHEMA: &str = r#"{"type":"object","properties":{"ops":{"type":"array","items":{"type":"object","properties":{"op":{"type":"string","enum":["merge","update_hook","add_paths","demote_archive","mark_verified","forget"]},"file":{"type":"string"},"source_file":{"type":"string"},"title":{"type":"string"},"target_title":{"type":"string"},"source_titles":{"type":"array","items":{"type":"string"}},"hook":{"type":"string"},"content":{"type":"string"},"kind":{"type":"string"},"paths":{"type":"array","items":{"type":"string"}},"replace":{"type":"boolean"},"rejected_alternatives":{"type":"array","items":{"type":"string"}},"verified":{"type":"string"},"reason":{"type":"string"}},"required":["op"]}},"files":{"type":"array","items":{"type":"object","properties":{"file":{"type":"string"},"content":{"type":"string"}},"required":["file","content"]}},"remember":{"type":"array","items":{"type":"object","properties":{"file":{"type":"string"},"title":{"type":"string"},"hook":{"type":"string"},"content":{"type":"string"},"kind":{"type":"string"},"paths":{"type":"array","items":{"type":"string"}},"rejected_alternatives":{"type":"array","items":{"type":"string"}},"source":{"type":"string"},"source_turn":{"type":"integer"},"cue":{"type":"string"},"evidence":{"type":"string"},"confidence":{"type":"string"}},"required":["title","content"]}},"summary":{"type":"string"}}}"#;

fn append_curate_git_and_candidates(
    prompt: &mut String,
    repos: &[(String, std::path::PathBuf)],
    deduped: &[crate::memory::Candidate],
) {
    if !repos.is_empty() {
        prompt.push_str("\n<recent_git_log>\n");
        for (name, path) in repos.iter().take(4) {
            prompt.push_str(&format!("Repo {name} ({}):\n", path.display()));
            match crate::git::git(path, &["log", "-n", "15", "--oneline"]) {
                Ok(out) if out.ok && !out.stdout.trim().is_empty() => {
                    prompt.push_str(out.stdout.trim_end());
                    prompt.push('\n');
                }
                _ => prompt.push_str("(git log unavailable)\n"),
            }
        }
        prompt.push_str("</recent_git_log>\n");
    }
    if !deduped.is_empty() {
        prompt.push_str("\n<memory_candidates>\nPending memory candidates from recent threads (deduplicated; accept worthwhile ones in \"remember\", ignore noise or duplicates):\n");
        for c in deduped {
            let mut extra = String::new();
            if !c.paths.is_empty() {
                extra.push_str(&format!(" [paths: {}]", c.paths.join(", ")));
            }
            if !c.rejected_alternatives.is_empty() {
                extra.push_str(&format!(" (rejected: {})", c.rejected_alternatives.join("; ")));
            }
            prompt.push_str(&format!("- from {} [{}] {}: {}{}\n", c.thread, c.kind.as_str(), c.title, clip(&c.content, 400), extra));
        }
        prompt.push_str("</memory_candidates>\n");
    }
}

fn build_curate_prompt(
    mem: &crate::memory::Memory,
    repos: &[(String, std::path::PathBuf)],
    thread_states: &std::collections::BTreeMap<String, (String, String)>,
    deduped: &[crate::memory::Candidate],
) -> String {
    let over_budget = mem.over_budget();
    let mut prompt = String::from("Run a ground-truth memory dreaming pass using atomic operations.\n\n<memory_inventory>\n");
    for (f, text) in mem.bounded_hubs() {
        prompt.push_str(&format!("- memory/hubs/{f}: {} bytes (subsystem hub)\n", text.len()));
    }
    for f in mem.active_files() {
        let raw = mem.read(&f);
        let count = mem.sections(&f).len();
        prompt.push_str(&format!("- memory/{f}: {count} entries, {} bytes\n", raw.len()));
    }
    let archive_count = mem.sections(crate::memory::ARCHIVE_FILE).len();
    if archive_count > 0 {
        prompt.push_str(&format!("- memory/{}: {archive_count} archived entries\n", crate::memory::ARCHIVE_FILE));
    }
    prompt.push_str("</memory_inventory>\n\n<memory_index>\n");
    let idx = mem.index();
    if idx.chars().count() > CURATE_INDEX_MAX_CHARS {
        prompt.push_str(&clip(&idx, CURATE_INDEX_MAX_CHARS));
        prompt.push_str("\n(index truncated; use Read/Grep on memory/<file> for full sections)\n");
    } else {
        prompt.push_str(&idx);
    }
    prompt.push_str("\n</memory_index>\n");
    let repo_roots: Vec<std::path::PathBuf> = repos.iter().map(|(_, p)| p.clone()).collect();
    let resolved_threads: std::collections::HashSet<String> = thread_states.iter().filter(|(_, (state, _))| state.starts_with("resolved")).map(|(tid, _)| tid.clone()).collect();
    let findings = mem.lint_repos(&repo_roots, &resolved_threads);
    if !findings.is_empty() {
        prompt.push('\n');
        prompt.push_str(&crate::memory::format_lint_findings(&findings));
    }
    let refs = mem.referenced_threads();
    if !refs.is_empty() {
        prompt.push_str("\n<thread_status>\n");
        for tid in refs.iter().take(50) {
            match thread_states.get(tid) {
                Some((state, title)) => prompt.push_str(&format!("- {tid}: {state} (\"{}\")\n", clip(title, 60))),
                None => prompt.push_str(&format!("- {tid}: not found in project\n")),
            }
        }
        prompt.push_str("</thread_status>\n");
    }
    append_curate_git_and_candidates(&mut prompt, repos, deduped);
    let event_body = match (over_budget, !deduped.is_empty()) {
        (true, true) => "The index is over its budget and there are pending memory candidates. Inspect relevant files if needed, return atomic patch operations in \"ops\", maintain concise subsystem hubs under hubs/<slug>.md in \"files\", and consolidate worthwhile candidates in \"remember\".",
        (true, false) => "The index is over its budget. Inspect relevant files if needed, return atomic patch operations in \"ops\" to deduplicate, scope, archive, verify, or forget entries, and maintain concise subsystem hubs under hubs/<slug>.md in \"files\".",
        (false, true) => "Consolidate the pending memory candidates. Accept worthwhile entries in \"remember\" and ignore noise or duplicates.",
        (false, false) => "Review memory and return atomic patch operations in \"ops\" or hub updates under hubs/<slug>.md in \"files\" if needed.",
    };
    prompt.push_str(&format!("\n<event type=\"curate_memory\">\n{event_body}\n</event>\n"));
    prompt
}

struct CuratedApplyOutcome {
    ops_requested: usize,
    ops_applied: usize,
    patched: usize,
    files_touched: Vec<String>,
    errors: Vec<String>,
    write_failed: bool,
}

fn apply_curated_hub_files(
    mem: &crate::memory::Memory,
    files: &[serde_json::Value],
    now: i64,
    batch: &mut crate::memory::HistoryBatch,
    out: &mut CuratedApplyOutcome,
) {
    for f in files.iter().take(12) {
        let (Some(raw_name), Some(content)) = (f["file"].as_str(), f["content"].as_str()) else { continue };
        let trimmed_name = raw_name.trim();
        let Some(hub_rel) = trimmed_name.strip_prefix("hubs/") else {
            out.write_failed = true;
            out.errors.push(format!("whole-file topic rewrite `{trimmed_name}` in `files` is not supported; use atomic `ops` instead"));
            continue;
        };
        if hub_rel.contains("..") {
            out.errors.push(format!("invalid hub path `{trimmed_name}`"));
            continue;
        }
        if content.trim().is_empty() {
            if matches!(mem.delete_hub_in_batch(hub_rel, now, batch), Ok(true)) {
                out.ops_applied += 1;
                out.files_touched.push(format!("hubs/{hub_rel}"));
            }
        } else if content.trim() != mem.read_hub(hub_rel).trim() && mem.write_hub_in_batch(hub_rel, content, now, batch).is_ok() {
            out.ops_applied += 1;
            out.files_touched.push(format!("hubs/{hub_rel}"));
        }
    }
}

fn apply_curated_answer(
    mem: &crate::memory::Memory,
    answer: &serde_json::Value,
    now: i64,
    batch: &mut crate::memory::HistoryBatch,
) -> CuratedApplyOutcome {
    let mut out = CuratedApplyOutcome { ops_requested: 0, ops_applied: 0, patched: 0, files_touched: Vec::new(), errors: Vec::new(), write_failed: false };
    if let Some(files) = answer.get("files").and_then(serde_json::Value::as_array) {
        apply_curated_hub_files(mem, files, now, batch, &mut out);
    }
    if let Some(raw_ops) = answer.get("ops").and_then(serde_json::Value::as_array) {
        out.ops_requested = raw_ops.len();
        let mut ops = Vec::with_capacity(raw_ops.len().min(crate::memory::MAX_DREAM_OPS));
        for (idx, item) in raw_ops.iter().take(crate::memory::MAX_DREAM_OPS).enumerate() {
            match serde_json::from_value::<crate::memory::DreamOp>(item.clone()) {
                Ok(op) => ops.push(op),
                Err(e) => out.errors.push(format!("op[{idx}]: {e}")),
            }
        }
        if raw_ops.len() > crate::memory::MAX_DREAM_OPS {
            out.errors.push(format!("{} op(s) beyond MAX_DREAM_OPS ({}) ignored", raw_ops.len() - crate::memory::MAX_DREAM_OPS, crate::memory::MAX_DREAM_OPS));
        }
        let report = mem.apply_dream_ops_in_batch(&ops, now, batch);
        out.ops_applied += report.applied;
        for f in report.files_touched {
            if !out.files_touched.contains(&f) {
                out.files_touched.push(f);
            }
        }
        out.errors.extend(report.errors);
    }
    if let Some(raw_patches) = answer.get("patches").and_then(serde_json::Value::as_array) {
        let patches: Vec<crate::memory::MemoryPatch> = raw_patches.iter().take(120).filter_map(|v| serde_json::from_value::<crate::memory::MemoryPatch>(v.clone()).ok()).collect();
        if !patches.is_empty() {
            match mem.apply_patches_in_batch(&patches, now, batch) {
                Ok(n) => out.patched = n,
                Err(e) => {
                    out.write_failed = true;
                    out.errors.push(format!("apply_patches: {e}"));
                }
            }
        }
    }
    out
}

fn apply_curated_remembers(
    mem: &crate::memory::Memory,
    entries: &[serde_json::Value],
    candidate_titles: &std::collections::HashSet<String>,
    inbox_taken: usize,
    now: i64,
    batch: &mut crate::memory::HistoryBatch,
    out: &mut CuratedApplyOutcome,
) -> usize {
    let mut entries_saved = 0usize;
    let inbox_snapshot = if inbox_taken > 0 { mem.peek_inbox(inbox_taken) } else { Vec::new() };
    let str_opt = |v: &serde_json::Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    for entry in entries.iter().take(DREAM_INBOX_BATCH) {
        let Some(title) = entry["title"].as_str().map(str::trim).filter(|s| !s.is_empty()) else { continue };
        let Some(content) = entry["content"].as_str().map(str::trim).filter(|s| !s.is_empty()) else { continue };
        if !candidate_titles.contains(&crate::memory::norm_title(title)) || mem.is_tombstoned(title) {
            continue;
        }
        let kind = entry["kind"].as_str().map(crate::memory::MemoryKind::parse).filter(|k| *k != crate::memory::MemoryKind::Unset).unwrap_or(crate::memory::MemoryKind::Reference);
        let file = crate::memory::safe_file(entry["file"].as_str(), Some(&kind));
        let paths: Vec<String> = entry["paths"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
        let rejected: Vec<String> = entry["rejected_alternatives"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
        let cand = crate::memory::infer_candidate_provenance(title, &inbox_snapshot);
        let source = str_opt(&entry["source"]).or_else(|| str_opt(&entry["source_thread"])).or(cand.source);
        let source_turn = entry["source_turn"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|&n| n > 0).or(cand.source_turn);
        let cue = str_opt(&entry["cue"]).or(cand.cue);
        let evidence = str_opt(&entry["evidence"]).or(cand.evidence);
        let confidence = entry["confidence"].as_str().and_then(crate::memory::MemoryConfidence::parse).or(cand.confidence);
        let verified = str_opt(&entry["verified"]).or(cand.verified);
        let meta = crate::memory::SectionMeta {
            hook: entry["hook"].as_str(),
            paths: &paths,
            rejected_alternatives: &rejected,
            source: source.as_deref(),
            source_turn,
            cue: cue.as_deref(),
            evidence: evidence.as_deref(),
            confidence,
            verified: verified.as_deref(),
        };
        match mem.remember_with_meta_in_batch(&file, title, content, kind, meta, now, batch) {
            Ok(()) => {
                entries_saved += 1;
                if !out.files_touched.contains(&file) {
                    out.files_touched.push(file);
                }
            }
            Err(e) => {
                out.write_failed = true;
                out.errors.push(format!("remember \"{title}\": {e}"));
            }
        }
    }
    entries_saved
}

impl Hub {
    fn prepare_curate_batch(&mut self, slug: &str, trigger: DreamTrigger, now: i64) -> Option<(Vec<crate::memory::Candidate>, usize, Vec<Repo>, AgentChoice)> {
        let mem = self.memory(slug);
        let defaults = self.cfg.project_defaults();
        let p = self.projects.get_mut(slug)?;
        let set = p.meta.effective(&defaults);
        let coord_holds_inbox = p.coord.as_ref().is_some_and(|r| r.q.inbox_taken > 0) || p.queue.iter().any(|q| q.inbox_taken > 0);
        let effective_trigger = match (p.dream_retry, trigger) {
            (Some(DreamTrigger::Hourly), _) | (_, DreamTrigger::Hourly) => DreamTrigger::Hourly,
            (Some(DreamTrigger::InboxOnly), _) | (_, DreamTrigger::InboxOnly) => DreamTrigger::InboxOnly,
            (None | Some(DreamTrigger::OverBudgetOnly), DreamTrigger::OverBudgetOnly) => DreamTrigger::OverBudgetOnly,
        };
        if !set.memory_enabled || p.curating || now - p.last_curated < CURATE_COOLDOWN_SECS || p.meta.status != ProjectStatus::Active {
            return None;
        }
        if coord_holds_inbox {
            p.dream_retry = Some(effective_trigger);
            return None;
        }
        p.dream_retry = None;
        let over_budget = mem.over_budget();
        let raw_inbox = mem.peek_inbox(DREAM_INBOX_BATCH);
        let inbox_taken = raw_inbox.len();
        let deduped: Vec<crate::memory::Candidate> = crate::memory::dedupe_candidates(&raw_inbox).into_iter().filter(|c| !mem.is_tombstoned(&c.title)).collect();
        if inbox_taken > 0 && deduped.is_empty() {
            mem.drop_inbox(inbox_taken);
        }
        let has_candidates = !deduped.is_empty();
        let should_run = match effective_trigger {
            DreamTrigger::Hourly => has_candidates || over_budget,
            DreamTrigger::InboxOnly => has_candidates,
            DreamTrigger::OverBudgetOnly => over_budget,
        };
        should_run.then(|| (deduped, if has_candidates { inbox_taken } else { 0 }, p.meta.repos.clone(), set.coordinator))
    }

    pub(crate) fn maybe_curate(&mut self, slug: &str, trigger: DreamTrigger) {
        let now = self.now();
        let Some((deduped, effective_inbox_taken, repos, choice)) = self.prepare_curate_batch(slug, trigger, now) else { return };
        let Ok(provider) = self.provider_for(&choice.provider) else { return };
        let mono_now = self.clock.monotonic();
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.curating = true;
        p.curating_started = Some(mono_now);
        p.curating_inbox = effective_inbox_taken;
        p.last_curated = now;
        let repo_paths: Vec<(String, std::path::PathBuf)> = repos.iter().map(|r| (r.name.clone(), std::path::PathBuf::from(&r.path))).collect();
        let thread_states: std::collections::BTreeMap<String, (String, String)> = p.threads.iter().map(|(tid, t)| {
            let state = if let ThreadState::Resolved { why, .. } = &t.state && !why.trim().is_empty() {
                format!("resolved ({})", clip(why.trim(), 40))
            } else {
                format!("{:?}", t.state.kind()).to_ascii_lowercase()
            };
            (tid.clone(), (state, t.title.clone()))
        }).collect();
        let (project_dir, memory_dir) = (self.store.project_dir(slug), self.store.memory_dir(slug));
        let system_file = project_dir.join("coordinator").join("curate.md");
        let _ = self.store.write_atomic(&system_file, CURATE_SYSTEM.as_bytes());
        let candidate_titles: std::collections::HashSet<String> = deduped.iter().map(|c| crate::memory::norm_title(&c.title)).collect();
        let (max_budget_usd, timeout_secs, tx, slug) = (self.cfg.max_budget_usd, self.cfg.coordinator_timeout_secs, self.tx.clone(), slug.to_owned());
        std::thread::spawn(move || {
            let mem = crate::memory::Memory::new(memory_dir);
            let prompt = build_curate_prompt(&mem, &repo_paths, &thread_states, &deduped);
            let spec = loom_engine::Oneshot {
                cwd: project_dir,
                prompt,
                system_prompt_file: Some(system_file),
                json_schema: Some(CURATE_SCHEMA.to_owned()),
                model: choice.model,
                effort: Effort::parse(&choice.effort),
                tools: vec!["Read".into(), "Glob".into(), "Grep".into()],
                max_tool_turns: Some(MAX_CURATE_TOOL_TURNS),
                env: vec![("LOOM_ROLE".into(), "curator".into()), ("LOOM_PROJECT".into(), slug.clone())],
                max_budget_usd,
                timeout_secs,
            };
            let result = provider.oneshot(&spec, &mut |_| {}, &mut |_| {}).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::Curated { slug, inbox_taken: effective_inbox_taken, candidate_titles, result });
        });
    }

    fn record_curated_failure(
        &mut self,
        slug: &str,
        choice: AgentChoice,
        summary: Option<String>,
        err: String,
        toast_msg: String,
    ) {
        let now = self.now();
        let mem = self.memory(slug);
        let _ = mem.append_curation_log(&crate::memory::CurationLogEntry {
            ts: now,
            status: "failed".into(),
            provider: choice.provider,
            model: choice.model,
            ops_requested: 0,
            ops_applied: 0,
            ops_failed: 0,
            files_touched: Vec::new(),
            summary,
            error: Some(err),
        });
        self.note(slug, toast_msg.clone());
        self.toast(toast_msg);
    }

    fn report_curated_result(&mut self, slug: &str, out: &CuratedApplyOutcome, entries_saved: usize, summary: Option<String>) {
        let total_applied = out.ops_applied + entries_saved + out.patched;
        if total_applied > 0 {
            self.emit_memory(slug);
            let f_count = out.files_touched.len();
            let file_word = if f_count == 1 { "file" } else { "files" };
            let skipped = if out.errors.is_empty() { String::new() } else { format!(" ({} skipped)", out.errors.len()) };
            let toast_msg = match (out.ops_applied, entries_saved, out.patched) {
                (0, 0, n) => format!("Memory paths backfilled ({n} entr{}){skipped}. Undo it in Project Settings › General › Memory.", if n == 1 { "y" } else { "ies" }),
                (o, 0, 0) => format!("Memory was tidied ({o} {} across {f_count} {file_word}){skipped}. Undo it in Project Settings › General › Memory.", if o == 1 { "change" } else { "changes" }),
                (0, e, 0) => format!("Memory consolidated ({e} {}){skipped}. Undo it in Project Settings › General › Memory.", if e == 1 { "entry" } else { "entries" }),
                (o, e, n) => format!("Memory updated ({} {}){skipped}. Undo it in Project Settings › General › Memory.", o + e + n, if o + e + n == 1 { "change" } else { "changes" }),
            };
            let note_msg = match summary {
                Some(ref s) => format!("{toast_msg} {s}"),
                None => toast_msg.clone(),
            };
            self.note(slug, note_msg);
            self.toast(toast_msg);
        } else if !out.errors.is_empty() {
            let msg = format!("Memory curation applied 0 changes ({} failed): {}", out.errors.len(), clip(&out.errors[0], 160));
            self.note(slug, msg.clone());
            self.toast(msg);
        } else {
            let msg = match summary {
                Some(s) => format!("Memory curation checked the index: {s}"),
                None => "Memory curation checked the index: no changes needed.".into(),
            };
            self.note(slug, msg);
        }
    }

    fn commit_curated_outcome(
        &mut self,
        slug: &str,
        choice: AgentChoice,
        inbox_taken: usize,
        entries_saved: usize,
        summary: Option<String>,
        out: CuratedApplyOutcome,
    ) {
        let now = self.now();
        let mem = self.memory(slug);
        let total_applied = out.ops_applied + entries_saved + out.patched;
        let status = match (total_applied > 0, out.errors.is_empty()) {
            (true, true) => "ok",
            (true, false) => "partial",
            (false, true) => "noop",
            (false, false) => "failed",
        };
        if !out.write_failed && inbox_taken > 0 {
            mem.drop_inbox(inbox_taken);
            if let Some(p) = self.projects.get_mut(slug) {
                if let Some(run) = p.coord.as_mut() {
                    run.q.inbox_skip = run.q.inbox_skip.saturating_sub(inbox_taken);
                }
                for q in &mut p.queue {
                    q.inbox_skip = q.inbox_skip.saturating_sub(inbox_taken);
                }
            }
        }
        let _ = mem.append_curation_log(&crate::memory::CurationLogEntry {
            ts: now,
            status: status.into(),
            provider: choice.provider,
            model: choice.model,
            ops_requested: out.ops_requested,
            ops_applied: total_applied,
            ops_failed: out.errors.len(),
            files_touched: out.files_touched.clone(),
            summary: summary.clone(),
            error: (!out.errors.is_empty()).then(|| clip(&out.errors.join("; "), 400)),
        });
        self.report_curated_result(slug, &out, entries_saved, summary);
    }

    pub(crate) fn on_curated(
        &mut self,
        slug: &str,
        inbox_taken: usize,
        candidate_titles: &std::collections::HashSet<String>,
        result: Result<TurnEnd, String>,
    ) {
        let (now, mono_now) = (self.now(), self.clock.monotonic());
        let defaults = self.cfg.project_defaults();
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.curating = false;
        let duration_ms = p.curating_started.take().map(|started| mono_now.saturating_duration_since(started).as_millis() as u64);
        p.curating_inbox = 0;
        let choice = p.meta.effective(&defaults).coordinator;
        let end = match result {
            Ok(end) => end,
            Err(err) => {
                let msg = format!("Memory curation failed: {}", clip(&err, 200));
                self.record_curated_failure(slug, choice, None, err, msg);
                return;
            }
        };
        let row = crate::usage::row(now, "coordinator", None, &choice.provider, &choice.model, &end.usage, end.usage.cost_total_usd)
            .with_telemetry(Some(&choice.effort), duration_ms, Some(crate::model::RoutedBy::Default));
        let _ = self.store.append_usage(slug, &row);
        self.emit_usage(slug);
        if end.reason != loom_engine::EndReason::Completed {
            let err = format!("curator ended with {:?}", end.reason);
            let msg = format!("Memory curation failed ({err}).");
            self.record_curated_failure(slug, choice, None, err, msg);
            return;
        }
        let answer = end.structured.clone().or_else(|| crate::coordinator::envelope::json_from_text(&end.final_text));
        let summary = answer.as_ref().and_then(|v| v["summary"].as_str()).map(|s| clip(s.trim(), 200)).filter(|s| !s.is_empty());
        let has_any = answer.as_ref().is_some_and(|a| {
            ["ops", "remember", "patches", "files"].iter().any(|k| a.get(*k).and_then(serde_json::Value::as_array).is_some())
        });
        let Some(answer) = answer.filter(|_| has_any) else {
            let err = "invalid curator response: missing ops array".to_owned();
            let msg = format!("Memory curation failed: {err}.");
            self.record_curated_failure(slug, choice, summary, err, msg);
            return;
        };
        let mem = self.memory(slug);
        let mut batch = crate::memory::HistoryBatch::new();
        let mut out = apply_curated_answer(&mem, &answer, now, &mut batch);
        let entries_saved = if !candidate_titles.is_empty()
            && let Some(entries) = answer.get("remember").and_then(serde_json::Value::as_array)
        {
            apply_curated_remembers(&mem, entries, candidate_titles, inbox_taken, now, &mut batch, &mut out)
        } else {
            0
        };
        self.commit_curated_outcome(slug, choice, inbox_taken, entries_saved, summary, out);
    }
}

pub(crate) struct RecoveryJob {
    pub tid: String,
    pub state: StateKind,
    pub pending_prompt: bool,
    pub waiting_legacy: bool,
}

pub(crate) enum TranscriptScan {
    Quiet { queued: VecDeque<(u64, String)> },
    /// `folded`: the file holds replaced rows (`store::fold_transcript`).
    Full { items: Vec<TranscriptItem>, maybe_handoff: bool, folded: bool },
}

fn bytes_contain(haystack: &[u8], needle: &[u8]) -> bool {
    let Some((&first, rest)) = needle.split_first() else { return true };
    let Some(limit) = haystack.len().checked_sub(needle.len()).map(|l| l + 1) else { return false };
    let mut i = 0;
    while i < limit {
        let Some(off) = haystack[i..limit].iter().position(|&b| b == first) else {
            return false;
        };
        let at = i + off;
        if haystack[at + 1..at + needle.len()] == *rest {
            return true;
        }
        i = at + 1;
    }
    false
}

/// Zero-allocation probe for `kind` and `status` on candidate transcript lines so huge tool
/// output lines containing words like "queued" never allocate a `serde_json::Value` tree.
#[derive(serde::Deserialize)]
struct RecoveryProbe<'a> {
    #[serde(default, borrow)]
    kind: Option<std::borrow::Cow<'a, str>>,
    #[serde(default, borrow)]
    status: Option<std::borrow::Cow<'a, str>>,
}

/// Single-pass SIMD multi-pattern matchers for transcript crash-recovery tokens.
/// A JSON line cannot deserialize to `HandoffStatus::Preparing`, `Delivery::Queued`,
/// `Delivery::Sending`, or `ReqStatus::Open` without containing the corresponding quoted ASCII
/// literal or a `\u` escape.
static QUIET_RECOVERY_RE: std::sync::LazyLock<Option<regex::bytes::Regex>> = std::sync::LazyLock::new(|| {
    regex::bytes::Regex::new(r#"\\u|\{"supersedes":true,|"preparing"|"queued"|"sending""#).ok()
});
static WAITING_RECOVERY_RE: std::sync::LazyLock<Option<regex::bytes::Regex>> = std::sync::LazyLock::new(|| {
    regex::bytes::Regex::new(r#"\\u|\{"supersedes":true,|"preparing"|"queued"|"sending"|"open""#).ok()
});
static HANDOFF_RE: std::sync::LazyLock<Option<regex::bytes::Regex>> = std::sync::LazyLock::new(|| {
    regex::bytes::Regex::new(r#"\\u|"preparing""#).ok()
});

/// Inspect one thread's `transcript.jsonl` once for startup crash recovery, reusing `buf`
/// across threads on a worker to avoid per-file `fstat` and large-buffer page-fault churn.
/// Quiet threads only need preparing handoffs and queued user messages; a single SIMD pass over
/// the raw bytes jumps straight to matching lines without splitting or parsing the rest.
/// Read a whole file into a pre-allocated reusable buffer without `fstat()` or per-file
/// heap churn (a single `read()` + EOF check whenever the file fits in `buf.len()`).
pub(crate) fn read_file_reusing<'a>(path: &std::path::Path, buf: &'a mut Vec<u8>) -> Option<&'a [u8]> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    if buf.is_empty() {
        buf.resize(8 * 1024, 0);
    }
    let mut total = 0usize;
    loop {
        if total == buf.len() {
            buf.resize(buf.len() * 2, 0);
        }
        match f.read(&mut buf[total..]) {
            Ok(0) => return Some(&buf[..total]),
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
}

fn full_scan(raw: &[u8], maybe_handoff: bool) -> TranscriptScan {
    let (text, folded) = store::fold_transcript(raw);
    TranscriptScan::Full { items: store::read_rows_from_str(&text), maybe_handoff, folded }
}

pub(crate) fn scan_transcript_into(path: &std::path::Path, state: StateKind, buf: &mut Vec<u8>) -> TranscriptScan {
    let Some(raw) = read_file_reusing(path, buf) else {
        return TranscriptScan::Quiet { queued: VecDeque::new() };
    };
    if matches!(state, StateKind::Working | StateKind::Landing | StateKind::Queued) {
        let maybe_handoff = HANDOFF_RE.as_ref().is_none_or(|re| re.is_match(raw));
        return full_scan(raw, maybe_handoff);
    }
    let Some(re) = (if state == StateKind::WaitingOnYou { WAITING_RECOVERY_RE.as_ref() } else { QUIET_RECOVERY_RE.as_ref() }) else {
        return TranscriptScan::Quiet { queued: VecDeque::new() };
    };
    let mut queued = VecDeque::new();
    let mut last_line_start: Option<usize> = None;
    for m in re.find_iter(raw) {
        let line_start = raw[..m.start()].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        if last_line_start == Some(line_start) {
            continue;
        }
        last_line_start = Some(line_start);
        // A replaced row: what the lines say one by one is out of date.
        if m.start() == line_start && m.as_bytes().starts_with(b"{") {
            return full_scan(raw, true);
        }
        let line_end = raw[m.end()..].iter().position(|&b| b == b'\n').map_or(raw.len(), |i| m.end() + i);
        let lb = raw[line_start..line_end].strip_suffix(b"\r").unwrap_or(&raw[line_start..line_end]);
        let Ok(line) = std::str::from_utf8(lb) else { continue };
        let Ok(probe) = serde_json::from_str::<RecoveryProbe<'_>>(line) else { continue };
        let hit_handoff = probe.kind.as_deref() == Some("handoff") && probe.status.as_deref() == Some("preparing");
        let hit_perm = state == StateKind::WaitingOnYou && probe.kind.as_deref() == Some("permission") && probe.status.as_deref() == Some("open");
        let hit_sending = probe.kind.as_deref() == Some("user") && probe.status.as_deref() == Some("sending");
        let hit_queued = probe.kind.as_deref() == Some("user") && probe.status.as_deref() == Some("queued");
        if !(hit_handoff || hit_perm || hit_sending || hit_queued) {
            continue;
        }
        let item = <TranscriptItem as store::Line>::parse(line);
        if matches!(item.body, Item::Handoff { status: HandoffStatus::Preparing, .. })
            || item.delivery() == Some(Delivery::Sending)
            || (state == StateKind::WaitingOnYou && matches!(item.body, Item::Permission(PermissionAsk { status: ReqStatus::Open, .. })))
        {
            return full_scan(raw, true);
        }
        if item.delivery() == Some(Delivery::Queued) {
            queued.push_back((item.n, item.text().to_owned()));
        }
    }
    TranscriptScan::Quiet { queued }
}

/// Open directory descriptor for fast `openat` tail checks on `coordinator/turns/*.json`.
#[cfg(unix)]
pub(crate) struct TurnDirFd(libc::c_int);

#[cfg(unix)]
impl TurnDirFd {
    pub(crate) fn open(dir: &std::path::Path) -> Option<Self> {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: `c` is a valid NUL-terminated path; the returned fd is checked for >= 0
        // and closed in `Drop`.
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
        (fd >= 0).then_some(TurnDirFd(fd))
    }

    fn read_tail(&self, name: &std::ffi::OsStr, buf: &mut [u8; 64]) -> Option<usize> {
        use std::os::unix::ffi::OsStrExt;
        let bytes = name.as_bytes();
        if bytes.is_empty() || bytes.contains(&0) {
            return None;
        }
        // Stack buffer avoids a heap CString allocation for every turn journal filename.
        let mut stack = [0u8; 128];
        let heap;
        let ptr: *const libc::c_char = if bytes.len() < stack.len() {
            stack[..bytes.len()].copy_from_slice(bytes);
            stack[bytes.len()] = 0;
            stack.as_ptr().cast()
        } else {
            heap = std::ffi::CString::new(bytes).ok()?;
            heap.as_ptr()
        };
        // SAFETY: `self.0` is a valid open directory fd owned by `self`, `ptr` points to a
        // NUL-terminated filename alive for this call, and the returned fd is closed below.
        let fd = unsafe { libc::openat(self.0, ptr, libc::O_RDONLY | libc::O_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        // SAFETY: `fd` is a valid open fd and `buf` is writable memory of `buf.len()` bytes.
        let n = unsafe {
            let off = libc::lseek(fd, -(buf.len() as libc::off_t), libc::SEEK_END);
            if off < 0 {
                libc::lseek(fd, 0, libc::SEEK_SET);
            }
            let n = libc::read(fd, buf.as_mut_ptr().cast(), buf.len());
            libc::close(fd);
            n
        };
        (n > 0).then_some(n as usize)
    }
}

#[cfg(unix)]
impl Drop for TurnDirFd {
    fn drop(&mut self) {
        // SAFETY: `self.0` is exclusively owned by `self`.
        unsafe { libc::close(self.0) };
    }
}

/// Return true when a pretty-printed turn journal file provably ends with a non-`"running"`
/// top-level `"state"` field (e.g. `,\n  "state": "done"\n}`). Because raw newlines are illegal
/// inside JSON strings and `serde_json::to_string_pretty` sorts top-level keys alphabetically
/// (putting `"state"` last), a trailing 2-space-indented `"state"` before the single closing `}`
/// is guaranteed to be the final top-level `"state"` key.
fn tail_is_settled_state(tail: &[u8]) -> bool {
    let trimmed = tail.trim_ascii_end();
    let Some(before_brace) = trimmed.strip_suffix(b"\n}") else { return false };
    let Some(before_quote) = before_brace.strip_suffix(b"\"") else { return false };
    let Some(nl) = before_quote.iter().rposition(|&b| b == b'\n') else { return false };
    let line = &before_quote[nl + 1..];
    let Some(val) = line.strip_prefix(b"  \"state\": \"") else { return false };
    // Must follow a comma on the previous line (not inside a nested object or string).
    if nl == 0 || before_quote[nl - 1] != b',' {
        return false;
    }
    !val.is_empty() && val.iter().all(|b| b.is_ascii_lowercase() || *b == b'_') && val != b"running"
}

/// Check one `coordinator/turns/<name>` file for `"state": "running"`, using `openat` tail seek
/// when available to skip reading the full ~50 KB journal.
pub(crate) fn check_turn_entry(
    turns_dir: &std::path::Path,
    #[cfg(unix)] dirfd: Option<&TurnDirFd>,
    name: &std::ffi::OsStr,
) -> Option<(PathBuf, serde_json::Value)> {
    #[cfg(unix)]
    if let Some(dfd) = dirfd {
        let mut buf = [0u8; 64];
        if let Some(n) = dfd.read_tail(name, &mut buf)
            && tail_is_settled_state(&buf[..n])
        {
            return None;
        }
    }
    let p = turns_dir.join(name);
    #[cfg(not(unix))]
    {
        use std::io::{Read, Seek, SeekFrom};
        if let Ok(mut f) = std::fs::File::open(&p) {
            let mut buf = [0u8; 64];
            let n = if f.seek(SeekFrom::End(-64)).is_ok() {
                f.read(&mut buf).ok()
            } else {
                let _ = f.seek(SeekFrom::Start(0));
                f.read(&mut buf).ok()
            };
            if let Some(n) = n
                && tail_is_settled_state(&buf[..n])
            {
                return None;
            }
        }
    }
    let bytes = std::fs::read(&p).ok()?;
    if !bytes_contain(&bytes, b"running") && !bytes_contain(&bytes, b"\\u") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    (v["state"] == "running").then_some((p, v))
}

/// Find every `"state": "intent"` row in `dispatch.jsonl` that has no later non-intent row for
/// the same `key`, in O(N) time instead of O(N^2).
pub(crate) fn scan_uncertain_dispatches(ledger: &std::path::Path) -> Vec<String> {
    let Ok(s) = std::fs::read_to_string(ledger) else { return Vec::new() };

    #[derive(serde::Deserialize)]
    struct FastRow<'a> {
        #[serde(default, borrow)]
        key: Option<std::borrow::Cow<'a, str>>,
        #[serde(default, borrow)]
        state: Option<std::borrow::Cow<'a, str>>,
        #[serde(default, borrow)]
        action: Option<std::borrow::Cow<'a, str>>,
    }

    type OptStr<'a> = Option<std::borrow::Cow<'a, str>>;
    let mut intents: Vec<(OptStr<'_>, OptStr<'_>)> = Vec::new();
    let mut settled: std::collections::HashSet<OptStr<'_>> = std::collections::HashSet::new();
    let mut fallback = false;
    for line in s.lines() {
        match serde_json::from_str::<FastRow<'_>>(line) {
            Ok(row) => {
                if row.state.as_deref() == Some("intent") {
                    intents.push((row.key, row.action));
                } else {
                    settled.insert(row.key);
                }
            }
            Err(_) => {
                // Only fall back when the line IS valid JSON with non-string fields (not a torn line).
                if serde_json::from_str::<serde_json::Value>(line).is_ok() {
                    fallback = true;
                    break;
                }
            }
        }
    }
    if !fallback {
        return intents
            .into_iter()
            .filter(|(k, _)| !settled.contains(k))
            .map(|(k, a)| format!("{} ({})", a.as_deref().unwrap_or("?"), k.as_deref().unwrap_or("?")))
            .collect();
    }
    let rows: Vec<serde_json::Value> = s.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    rows.iter()
        .filter(|r| r["state"] == "intent")
        .filter(|r| !rows.iter().any(|d| d["key"] == r["key"] && d["state"] != "intent"))
        .map(|r| format!("{} ({})", r["action"].as_str().unwrap_or("?"), r["key"].as_str().unwrap_or("?")))
        .collect()
}

/// What a project delete does with thread worktrees (`Command::Delete`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeleteWorktrees {
    Keep,
    /// Run each `teardown_cmd` first; a failure holds the delete.
    Remove,
    /// Delete Anyway: remove them without running a teardown again.
    RemoveWithoutTeardown,
}

/// A thread worktree a project delete may remove: the thread, its folder, its repository, and
/// whether it holds uncommitted changes.
type Candidate<'a> = (&'a ThreadMeta, PathBuf, Option<Repo>, bool);

/// Every uncommitted change in a worktree, each untracked file on its own line. Empty: clean.
/// `None`: git could not tell.
fn worktree_status(wt: &std::path::Path) -> Option<String> {
    crate::git::git(wt, &["status", "--porcelain", "--untracked-files=all"]).ok().filter(|o| o.ok).map(|o| o.stdout.trim().to_owned())
}

fn delete_candidates<'a>(threads: &'a [ThreadMeta], repos: &[Repo]) -> Vec<Candidate<'a>> {
    threads
        .iter()
        .filter(|t| t.branch().is_some() && t.imported.is_none())
        .filter_map(|t| {
            let wt = PathBuf::from(&t.cwd);
            if !wt.exists() {
                return None;
            }
            let repo = t.repo().and_then(|r| repos.iter().find(|x| x.name == r)).cloned();
            let dirty = worktree_status(&wt).is_none_or(|s| !s.is_empty());
            Some((t, wt, repo, dirty))
        })
        .collect()
}

fn repo_has_teardown(r: &Repo) -> bool {
    !r.teardown_cmd.trim().is_empty()
}

/// Run each clean candidate's repository `teardown_cmd`, all in parallel so slow or hung ones
/// cannot serialize N x 30 s. Per candidate: whether one ran, and its failure excerpt.
fn run_teardowns(candidates: &[Candidate<'_>], slug: &str, env: &[(String, String)], run: bool) -> Vec<(bool, Option<String>)> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = candidates
            .iter()
            .map(|(t, wt, repo, dirty)| {
                scope.spawn(move || {
                    if run && !*dirty && let Some(r) = repo.as_ref().filter(|r| repo_has_teardown(r)) {
                        let mut env = env.to_vec();
                        env.push(("LOOM_PROJECT".to_owned(), slug.to_owned()));
                        env.push(("LOOM_THREAD_ID".to_owned(), t.id.clone()));
                        if let Some(offset) = t.port_offset() {
                            env.push(("LOOM_PORT_OFFSET".to_owned(), offset.to_string()));
                        }
                        return (true, run_teardown_cmd(&r.teardown_cmd, wt, &env));
                    }
                    (false, None)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or((false, None))).collect()
    })
}

/// Maximum wall-clock time a `Repo.teardown_cmd` may run before being killed so it cannot
/// block worktree removal or freeze the Hub.
pub(crate) const TEARDOWN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Run a repository's optional `teardown_cmd` in a thread worktree before worktree removal,
/// bounded by [`TEARDOWN_TIMEOUT`]. Returns `None` on success (or empty command) and
/// `Some(warning)` on failure or timeout, never blocking cleanup.
pub(crate) fn run_teardown_cmd(cmd: &str, cwd: &std::path::Path, env: &[(String, String)]) -> Option<String> {
    run_teardown_cmd_with_timeout(cmd, cwd, env, TEARDOWN_TIMEOUT)
}

struct DeleteWorkerJob {
    slug: String,
    dir: PathBuf,
    seeds_root: PathBuf,
    store: Store,
    now: i64,
    tx: Sender<HubMsg>,
    threads: Vec<ThreadMeta>,
    repos: Vec<Repo>,
    running: HashSet<String>,
    remove_worktrees: bool,
    teardown_left: Option<HashMap<String, String>>,
    self_pid: i32,
}

fn remove_clean_worktree(r: &Repo, t: &ThreadMeta, wt: &std::path::Path, ran_teardown: bool) -> bool {
    let mut removed = crate::git::git(std::path::Path::new(&r.path), &["worktree", "remove", &t.cwd]).map(|o| o.ok).unwrap_or(false);
    if !removed && ran_teardown && repo_has_teardown(r) {
        let untracked_only = crate::git::git(wt, &["status", "--porcelain"])
            .map(|o| o.ok && !o.stdout.trim().is_empty() && o.stdout.lines().all(|l| l.starts_with("?? ")))
            .unwrap_or(false);
        if untracked_only && crate::git::git(wt, &["clean", "-fd"]).map(|o| o.ok).unwrap_or(false) {
            removed = crate::git::git(std::path::Path::new(&r.path), &["worktree", "remove", &t.cwd]).map(|o| o.ok).unwrap_or(false);
        }
    }
    removed
}

fn run_delete_project_worker(job: DeleteWorkerJob) {
    let mut toasts = Vec::new();
    let mut candidates = delete_candidates(&job.threads, &job.repos);
    if let Some(left) = &job.teardown_left {
        for c in candidates.iter_mut().filter(|c| c.3 && !job.running.contains(&c.0.id)) {
            c.3 = !left.get(&c.0.id).is_some_and(|after| worktree_status(&c.1).as_ref() == Some(after));
        }
    }
    let ran_teardown = job.teardown_left.is_some();
    let procs = job.remove_worktrees.then(crate::procs::ProcessTable::capture);
    let mut manifest = Vec::new();
    for (t, wt, repo, dirty) in candidates {
        let mut kept = true;
        let mut kept_reason: Option<String> = None;
        let mut holders = Vec::new();
        if job.remove_worktrees && !dirty {
            match &procs {
                Some(None) => kept_reason = Some("The running programs could not be listed.".into()),
                Some(Some(table)) => {
                    holders = table.holders_of(&wt);
                    holders.retain(|h| !(h.idle_shell && table.is_descendant_of(h.pid, job.self_pid)));
                    if let Some(sentence) = crate::procs::holder_sentence("this worktree", &holders) {
                        toasts.push(format!("Kept worktree for \"{}\": {sentence}", t.title));
                        kept_reason = Some(sentence);
                    } else if let Some(r) = &repo {
                        kept = !remove_clean_worktree(r, t, &wt, ran_teardown);
                    }
                }
                None => {}
            }
        } else if job.remove_worktrees && dirty {
            kept_reason = Some("The worktree has uncommitted changes.".into());
        }
        let mut entry = serde_json::json!({"thread": t.id, "title": t.title, "branch": t.branch(), "worktree": t.cwd, "worktree_kept": kept, "dirty": dirty, "repo": repo.map(|r| r.path)});
        if let Some(reason) = kept_reason {
            entry["kept_reason"] = serde_json::Value::String(reason);
        }
        if !holders.is_empty() {
            entry["holders"] = serde_json::to_value(&holders).unwrap_or(serde_json::Value::Null);
        }
        manifest.push(entry);
    }
    if !manifest.is_empty() {
        let path = job.store.home.join("deleted").join(format!("{}-{}.json", job.slug, job.now));
        let _ = job.store.write_json(&path, &serde_json::json!({"project": job.slug, "note": "Branches were kept. Worktrees marked worktree_kept=true are still on disk.", "threads": manifest}));
        toasts.push(format!("Project deleted. Branches were kept; details in {}", path.display()));
    }
    if let Err(e) = std::fs::remove_dir_all(&job.dir) {
        toasts.push(format!("Could not delete project files: {e}"));
    }
    crate::builds::remove_project_seeds(&job.seeds_root, &job.slug);
    let _ = job.tx.send(HubMsg::ProjectDeleted { slug: job.slug, toasts });
}

fn spawn_teardown_stderr_drain(mut stderr: std::process::ChildStderr) -> std::sync::mpsc::Receiver<String> {
    use std::io::Read;
    let (err_tx, err_rx) = std::sync::mpsc::channel::<String>();
    let _ = std::thread::Builder::new().name("loom-teardown-stderr".into()).spawn(move || {
        let mut kept = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut chunk) {
            if n == 0 {
                break;
            }
            if kept.len() < 4096 {
                let take = (4096 - kept.len()).min(n);
                kept.extend_from_slice(&chunk[..take]);
            }
        }
        let _ = err_tx.send(String::from_utf8_lossy(&kept).into_owned());
    });
    err_rx
}

fn kill_teardown_pgid(pgid: u32) {
    #[cfg(unix)]
    {
        let pgid = pgid as libc::pid_t;
        if pgid > 0 {
            // SAFETY: `pgid` is the child's own process group created via `process_group(0)`.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
}

/// Like [`run_teardown_cmd`], with an explicit timeout (used by tests to verify kill-on-timeout).
pub fn run_teardown_cmd_with_timeout(
    cmd: &str,
    cwd: &std::path::Path,
    env: &[(String, String)],
    timeout: std::time::Duration,
) -> Option<String> {
    use std::process::Stdio;
    if cmd.trim().is_empty() {
        return None;
    }
    let mut command = std::process::Command::new("/bin/sh");
    command.arg("-c").arg(cmd).current_dir(cwd).envs(env.iter().cloned()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = match loom_engine::proc::spawn_locked(&mut command) {
        Ok(c) => c,
        Err(e) => return Some(format!("failed to run: {e}")),
    };
    let err_rx = child.stderr.take().map(spawn_teardown_stderr_drain);
    let pgid = child.id();
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                kill_teardown_pgid(pgid);
                if status.success() {
                    return None;
                }
                let err_buf = err_rx.and_then(|rx| rx.recv_timeout(std::time::Duration::from_millis(200)).ok()).unwrap_or_default();
                let msg = err_buf.trim();
                return Some(if msg.is_empty() { format!("exited with {status}") } else { clip(msg, 300) });
            }
            Ok(None) if std::time::Instant::now() >= deadline => {
                kill_teardown_pgid(pgid);
                let _ = child.kill();
                let _ = child.wait();
                return Some(format!("timed out after {}s", timeout.as_secs().max(1)));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(e) => {
                kill_teardown_pgid(pgid);
                let _ = child.kill();
                let _ = child.wait();
                return Some(format!("wait failed: {e}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curate_schema_is_valid_json() {
        let tidy: serde_json::Value = serde_json::from_str(CURATE_SCHEMA).expect("CURATE_SCHEMA valid JSON");
        assert!(tidy["properties"]["ops"].is_object());
        assert!(tidy["properties"]["files"].is_object());
        assert!(tidy["properties"]["remember"].is_object());
    }

    fn make_curate_test_hub(name: &str) -> Hub {
        let home = crate::store::temp_home(name);
        let store = crate::store::Store::new(home.clone());
        let proj = crate::model::Project {
            id: format!("{name}-id"),
            slug: "demo".into(),
            name: "Demo".into(),
            goal: "Test".into(),
            created: 1_700_000_000,
            ..crate::model::Project::default()
        };
        store.save_project(&proj).unwrap();
        let (sink, _rx) = crate::hub::channel_sink();
        let mut opts = crate::hub::HubOptions::new(home, sink);
        opts.exclusive = false;
        let (tx, _hub_rx) = std::sync::mpsc::channel();
        let mut hub = Hub::new(opts, tx);
        hub.startup();
        hub
    }

    #[test]
    fn on_curated_shares_one_history_batch_for_unified_undo_including_new_hubs() {
        let mut hub = make_curate_test_hub("maint_unified_undo");
        let mem = hub.memory("demo");
        mem.ensure().unwrap();
        mem.remember_with_meta(
            "decisions.md",
            "Existing rule",
            "Original decision body.",
            crate::memory::MemoryKind::Decision,
            crate::memory::SectionMeta { hook: Some("old hook"), ..Default::default() },
            1,
        )
        .unwrap();
        mem.remember_with_meta(
            "reference.md",
            "Unscoped ref",
            "Lives in `crates/loom-core/src/hub/mod.rs`.",
            crate::memory::MemoryKind::Reference,
            crate::memory::SectionMeta { hook: Some("ref hook"), ..Default::default() },
            2,
        )
        .unwrap();
        let cand = crate::memory::Candidate {
            thread: "t-0001".into(),
            title: "New pitfall".into(),
            kind: crate::memory::MemoryKind::Pitfall,
            content: "Watch out for race condition.".into(),
            paths: Vec::new(),
            rejected_alternatives: Vec::new(),
            source: Some("t-0001".into()),
            verified: None,
            ts: 3,
            ..Default::default()
        };
        mem.push_candidate(&cand).unwrap();

        let decisions_before = mem.read("decisions.md");
        let reference_before = mem.read("reference.md");
        let hist_before = mem.history_len();

        let structured = serde_json::json!({
            "files": [{"file": "hubs/architecture.md", "content": "# Architecture\n\nConcise hub.\n"}],
            "ops": [{"op": "update_hook", "file": "decisions.md", "title": "Existing rule", "hook": "tighter hook"}],
            "patches": [{"op": "add_paths", "file": "reference.md", "title": "Unscoped ref", "paths": ["crates/loom-core/src/hub/**"]}],
            "remember": [{"file": "pitfalls.md", "title": "New pitfall", "hook": "race pitfall", "content": "Watch out for race condition.", "kind": "pitfall"}],
            "summary": "Unified pass"
        });
        let end = loom_engine::TurnEnd {
            reason: loom_engine::EndReason::Completed,
            final_text: String::new(),
            structured: Some(structured),
            usage: Default::default(),
            exit_code: Some(0),
        };
        let mut candidate_titles = std::collections::HashSet::new();
        candidate_titles.insert(crate::memory::norm_title("New pitfall"));

        hub.on_curated("demo", 1, &candidate_titles, Ok(end));

        assert_eq!(mem.history_len(), hist_before + 1, "entire dreaming pass must create exactly one history batch");
        assert!(mem.read_hub("architecture.md").contains("Concise hub."));
        assert_eq!(mem.sections("decisions.md")[0].hook, "tighter hook");
        assert_eq!(mem.sections("reference.md")[0].paths, vec!["crates/loom-core/src/hub/**"]);
        assert_eq!(mem.sections("pitfalls.md").len(), 1);

        // One single Undo must revert ops, newly created hub file, patches, and remembered topic file.
        assert!(mem.undo().unwrap().is_some());
        assert_eq!(mem.history_len(), hist_before);
        assert!(mem.read_hub("architecture.md").is_empty(), "newly created hub file must be removed by undo");
        assert!(!mem.dir.join("hubs/architecture.md").exists());
        assert_eq!(mem.read("decisions.md"), decisions_before);
        assert_eq!(mem.read("reference.md"), reference_before);
        assert!(!mem.dir.join("pitfalls.md").exists(), "newly created topic file from remember must be removed by undo");
    }

    #[test]
    fn on_curated_rejects_legacy_non_hub_files_loudly_and_preserves_inbox() {
        let mut hub = make_curate_test_hub("maint_legacy_files_error");
        let mem = hub.memory("demo");
        mem.ensure().unwrap();
        mem.remember_with_meta(
            "decisions.md",
            "Keep me",
            "Original content.",
            crate::memory::MemoryKind::Decision,
            crate::memory::SectionMeta { hook: Some("hook"), ..Default::default() },
            1,
        )
        .unwrap();
        let cand = crate::memory::Candidate {
            thread: "t-0002".into(),
            title: "Pending cand".into(),
            kind: crate::memory::MemoryKind::Decision,
            content: "Do not drain me on legacy response.".into(),
            paths: Vec::new(),
            rejected_alternatives: Vec::new(),
            source: Some("t-0002".into()),
            verified: None,
            ts: 2,
            ..Default::default()
        };
        mem.push_candidate(&cand).unwrap();

        let legacy_answer = serde_json::json!({
            "files": [{"file": "decisions.md", "content": "# Decisions\n\n## Rewritten\n\nOops.\n"}],
            "summary": "Legacy rewrite"
        });
        let end = loom_engine::TurnEnd {
            reason: loom_engine::EndReason::Completed,
            final_text: String::new(),
            structured: Some(legacy_answer),
            usage: Default::default(),
            exit_code: Some(0),
        };
        let mut candidate_titles = std::collections::HashSet::new();
        candidate_titles.insert(crate::memory::norm_title("Pending cand"));

        hub.on_curated("demo", 1, &candidate_titles, Ok(end));

        let log = mem.curation_log();
        let last = log.last().expect("curation log entry");
        assert_eq!(last.status, "failed", "legacy non-hub files rewrite must fail loudly, not noop: {last:?}");
        assert!(last.error.as_deref().is_some_and(|e| e.contains("decisions.md")), "{last:?}");
        assert_eq!(mem.peek_inbox(10).len(), 1, "inbox.jsonl must not be drained on legacy rewrite error");
        assert!(mem.read("decisions.md").contains("## Keep me"), "topic file must not be overwritten");
    }
}
