//! Async pre-land Advisor runner: spawns one read-only `Provider::oneshot` in a thread's worktree
//! after a code thread finishes with commits (or on demand via `Command::RunAdvisor`), books usage
//! in `usage.jsonl`, persists `threads/<tid>/advisor.json`, escalates qualifying findings into
//! Safeguards (`Origin::Advisor`), and emits `UiEvent::AdvisorReview`. Never consumes a worker
//! slot, never changes `ThreadState`, and never wakes the Coordinator.

use super::*;
use crate::advisor::{
    AdvisorRecord, Finding, MAX_TOOL_TURNS, MIN_TIMEOUT_SECS, PacketInputs, RESPONSE_SCHEMA,
    ReviewStatus, ScopedContext,
};
use crate::report::Report;
use std::path::PathBuf;

struct LaunchSpec {
    head: String,
    manual: bool,
    verify_receipt: Option<String>,
    snap_files: Vec<String>,
}

type CancelSlot = Arc<Mutex<(bool, Option<Arc<dyn Cancel>>)>>;

pub(crate) struct AdvisorRun {
    pub seq: u64,
    pub head: String,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub started: i64,
    pub started_mono: MonoInstant,
    pub manual: bool,
    pub cancel: CancelSlot,
}

impl Hub {
    pub(crate) fn emit_advisor(&self, slug: &str, tid: &str, record: AdvisorRecord) {
        self.emit(UiEvent::AdvisorReview { slug: slug.to_owned(), tid: tid.to_owned(), record });
    }

    /// Automatic pre-land review after a code thread finishes a `done` turn with commits.
    /// Zero drag on worker execution: runs off the hub thread after the turn has settled.
    pub(crate) fn maybe_auto_advisor(
        &mut self,
        slug: &str,
        tid: &str,
        turn_model: &str,
        verify_receipt: Option<String>,
        snap_files: Vec<String>,
    ) {
        let Some(p) = self.projects.get(slug) else { return };
        if p.meta.status != ProjectStatus::Active {
            return;
        }
        if p.advisors.contains_key(tid) {
            return;
        }
        let eff = self.eff(&p.meta);
        let Some(t) = p.threads.get(tid).cloned() else { return };
        if t.branch().is_none()
            || t.base_oid().is_none()
            || t.git.ahead == 0
            || t.git.landed
            || t.state.kind() == StateKind::Resolved
        {
            return;
        }
        let check_model = if turn_model.is_empty() { t.model.as_str() } else { turn_model };
        if !crate::advisor::should_auto_run(eff.advisor_review, check_model, &eff.advisor) {
            return;
        }
        let Some(head) = t.git.head.clone().or_else(|| self.thread_head(slug, tid)) else {
            return;
        };
        self.carry_forward_on_clean_rebase(slug, tid);
        if self.store.advisor(slug, tid).is_some_and(|r| r.status == ReviewStatus::Done && r.head == head) {
            return;
        }
        let _ = self.launch_advisor(slug, tid, &t, LaunchSpec { head, manual: false, verify_receipt, snap_files });
    }

    /// Auto-pilot Stage 2 pre-land Advisor runner: always runs on active Auto-pilot threads even
    /// when `advisor_review == Off` or worker/Advisor share the same model. Returns `Ok(true)`
    /// when launched, `Ok(false)` when already in flight, or `Err(reason)` on failure.
    pub(crate) fn launch_autopilot_advisor(
        &mut self,
        slug: &str,
        tid: &str,
        verify_receipt: Option<String>,
        snap_files: Vec<String>,
    ) -> Result<(), String> {
        let Some(p) = self.projects.get(slug) else {
            return Err("project not found".into());
        };
        if p.meta.status != ProjectStatus::Active {
            return Err("project is not active".into());
        }
        if p.advisors.contains_key(tid) {
            return Ok(());
        }
        let Some(t) = p.threads.get(tid).cloned() else {
            return Err(format!("thread {tid} not found"));
        };
        if t.branch().is_none() || t.base_oid().is_none() || t.git.ahead == 0 {
            return Err("no committed branch changes to review".into());
        }
        let Some(head) = t.git.head.clone().or_else(|| self.thread_head(slug, tid)) else {
            return Err("could not read branch head".into());
        };
        let (verify_receipt, snap_files) = if verify_receipt.is_none() && snap_files.is_empty() {
            latest_ground_truth_receipts(&self.store.thread_dir(slug, tid))
        } else {
            (verify_receipt, snap_files)
        };
        self.launch_advisor(slug, tid, &t, LaunchSpec { head, manual: false, verify_receipt, snap_files })?;
        Ok(())
    }

    /// User-triggered on-demand "Second opinion" from Review. Bypasses `AdvisorReview::Off` and
    /// same-model skipping, and re-reviews even if a review already exists for the current head.
    pub(crate) fn run_advisor(&mut self, slug: &str, tid: &str) {
        if !self.accepting(slug) {
            return;
        }
        let Some(p) = self.projects.get(slug) else { return };
        if p.advisors.contains_key(tid) {
            return;
        }
        let Some(mut t) = p.threads.get(tid).cloned() else {
            self.toast(THREAD_GONE);
            return;
        };
        if t.branch().is_none() || t.base_oid().is_none() {
            self.toast("Second opinion is only available for code threads with a branch.");
            return;
        }
        if p.live.get(tid).is_some_and(|l| l.in_turn) {
            self.toast("The thread is still working. Wait for the turn to finish first.");
            return;
        }
        let (facts, new_base) = self.refresh_git_facts(slug, tid, &t);
        if let Some(oid) = new_base {
            if let Workspace::Worktree { base_oid, .. } = &mut t.workspace {
                *base_oid = Some(oid);
            }
            if let Some(tm) = self.thread_mut(slug, tid) {
                let keep_landed = tm.state.kind() == StateKind::Resolved
                    && (tm.git.landed || tm.pr.as_ref().is_some_and(|p| p.state == crate::pr::PrState::Merged));
                tm.git = facts.clone();
                if keep_landed {
                    tm.git.landed = true;
                }
            }
            self.save_thread(slug, tid);
            self.emit_threads(slug);
        }
        if facts.ahead == 0 {
            self.toast("This thread has no commits ahead of its base to review.");
            return;
        }
        let Some(head) = facts.head.or_else(|| self.thread_head(slug, tid)) else {
            self.toast("Could not read the thread's branch head.");
            return;
        };
        let (verify_receipt, snap_files) = latest_ground_truth_receipts(&self.store.thread_dir(slug, tid));
        let _ = self.launch_advisor(slug, tid, &t, LaunchSpec { head, manual: true, verify_receipt, snap_files });
    }

    fn launch_advisor(&mut self, slug: &str, tid: &str, t: &ThreadMeta, spec_in: LaunchSpec) -> Result<(), String> {
        let LaunchSpec { head, manual, verify_receipt, snap_files } = spec_in;
        let Some(eff) = self.eff_of(slug) else { return Err("project not found".into()) };
        let choice = eff.advisor;
        let provider = self.provider_for(&choice.provider).inspect_err(|why| {
            if manual {
                self.toast(format!("Could not run Advisor review: {why}"));
            }
        })?;
        let Some(base_oid) = t.base_oid().map(str::to_owned) else {
            return Err("thread has no pinned base commit".into());
        };
        let thread_dir = self.store.thread_dir(slug, tid);
        let system_file = thread_dir.join("advisor").join("system.md");
        let prior = self
            .store
            .advisor(slug, tid)
            .filter(|r| r.status == ReviewStatus::Done && !r.head.is_empty() && r.head != head);
        let safeguards = self.checks_of(slug, tid);
        let project_env = self.projects.get(slug).map(|p| p.meta.env.clone()).unwrap_or_default();
        let mut env = crate::model::merged_env(&self.cfg.env, &project_env);
        env.extend([
            ("LOOM_ROLE".into(), "advisor".into()),
            ("LOOM_PROJECT".into(), slug.to_owned()),
            ("LOOM_THREAD_ID".into(), tid.to_owned()),
        ]);
        let cancel: CancelSlot = Arc::new(Mutex::new((false, None)));
        let seq = self.register_advisor_run(slug, tid, head, &choice, manual, cancel.clone())?;
        let job = AdvisorWorkerJob {
            tx: self.tx.clone(), slug: slug.to_owned(), tid: tid.to_owned(), seq,
            title: t.title.clone(), worktree: PathBuf::from(&t.cwd), prompt_path: thread_dir.join("prompt.md"),
            base_oid, base_branch: t.base().unwrap_or_default().to_owned(), safeguards, verify_receipt, snap_files,
            prior, system_file, model: choice.model, effort: choice.effort, env,
            max_budget_usd: self.cfg.max_budget_usd, timeout_secs: self.cfg.coordinator_timeout_secs.max(MIN_TIMEOUT_SECS),
            cancel, provider,
        };
        std::thread::Builder::new()
            .name(format!("loom-advisor-{tid}"))
            .spawn(move || run_advisor_worker(job))
            .map_err(|e| format!("Failed to spawn advisor thread: {e}"))?;
        Ok(())
    }

    fn register_advisor_run(
        &mut self,
        slug: &str,
        tid: &str,
        head: String,
        choice: &crate::model::AgentChoice,
        manual: bool,
        cancel: CancelSlot,
    ) -> Result<u64, String> {
        let now = self.now();
        let mono_now = self.clock.monotonic();
        let Some(p) = self.projects.get_mut(slug) else { return Err("project not found".into()) };
        p.advisor_seq += 1;
        let seq = p.advisor_seq;
        let run = AdvisorRun {
            seq,
            head,
            provider: choice.provider.clone(),
            model: choice.model.clone(),
            effort: choice.effort.clone(),
            started: now,
            started_mono: mono_now,
            manual,
            cancel,
        };
        let rec = running_record(&run);
        p.advisors.insert(tid.to_owned(), run);
        self.emit_advisor(slug, tid, rec);
        Ok(seq)
    }

    pub(crate) fn on_advisor_done(
        &mut self,
        slug: &str,
        tid: &str,
        seq: u64,
        (base_oid, patch_id, rules): (Option<String>, Option<String>, Vec<String>),
        result: Result<TurnEnd, String>,
    ) {
        let now = self.now();
        if !self.projects.get(slug).and_then(|p| p.advisors.get(tid)).is_some_and(|r| r.seq == seq) {
            return;
        }
        let Some(run) = self.projects.get_mut(slug).and_then(|p| p.advisors.remove(tid)) else {
            return;
        };
        let duration_ms = self.clock.monotonic().saturating_duration_since(run.started_mono).as_millis() as u64;
        let trigger = if run.manual { "manual" } else if self.autopilot_enabled_ignoring_pause(slug, tid) { "autopilot" } else { "auto" };
        let prev_findings = self
            .store
            .advisor(slug, tid)
            .filter(|r| r.status == ReviewStatus::Done)
            .map(|r| r.findings.len() as u32);
        let current_head = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| t.git.head.clone());
        let cost_usd = self.record_advisor_usage(slug, tid, now, duration_ms, &run, &result);
        let record = self.build_advisor_done_record(slug, tid, AdvisorDoneArgs { now, run, base_oid, patch_id, rules, cost_usd, result });
        let after_findings = record.findings.len() as u32;
        let findings_delta = if record.status == ReviewStatus::Done {
            Some((prev_findings.unwrap_or(0), after_findings))
        } else {
            None
        };
        let outcome = if record.status == ReviewStatus::Failed {
            if record.error.as_deref() == Some("Cancelled.") {
                PipelineOutcome::Superseded
            } else {
                PipelineOutcome::Churn
            }
        } else if current_head.as_deref().is_some_and(|h| h != record.head) {
            PipelineOutcome::Superseded
        } else if prev_findings.is_some_and(|before| after_findings > 0 && after_findings >= before) {
            PipelineOutcome::Churn
        } else {
            PipelineOutcome::Resolved
        };
        self.record_pipeline(
            slug,
            PipelineEvent::new(tid, TurnPhase::Advisor, trigger, duration_ms, outcome)
                .with_cost(cost_usd)
                .with_findings_delta(findings_delta),
        );
        let _ = self.store.save_advisor(slug, tid, &record);
        self.emit_advisor(slug, tid, record.clone());
        self.on_autopilot_advisor_done(slug, tid, &record);
    }

    fn record_advisor_usage(&mut self, slug: &str, tid: &str, now: i64, duration_ms: u64, run: &AdvisorRun, result: &Result<TurnEnd, String>) -> Option<f64> {
        let Ok(end) = result else { return None };
        let cost_usd = end.usage.cost_total_usd;
        let routed_by = if run.manual { crate::model::RoutedBy::User } else { crate::model::RoutedBy::Default };
        let row = crate::usage::row(now, "advisor", Some(tid), &run.provider, &run.model, &end.usage, cost_usd)
            .with_telemetry(Some(&run.effort), Some(duration_ms), Some(routed_by))
            .with_phase(Some(TurnPhase::Advisor));
        let _ = self.store.append_usage(slug, &row);
        self.emit_usage(slug);
        cost_usd
    }

    fn build_advisor_done_record(&mut self, slug: &str, tid: &str, args: AdvisorDoneArgs) -> AdvisorRecord {
        let AdvisorDoneArgs { now, run, base_oid, patch_id, rules, cost_usd, result } = args;
        let fail_why = match result {
            Ok(end) => match end.reason {
                loom_engine::EndReason::Completed => {
                    if let Some((verdict, mut findings)) = crate::advisor::parse_response(end.structured.as_ref(), &end.final_text) {
                        let dismissed = crate::advisor::load_dismissed(&self.store.thread_dir(slug, tid));
                        findings.retain(|f| !crate::advisor::is_dismissed(f, &dismissed));
                        let verdict = if findings.is_empty() { crate::advisor::Verdict::Clean } else { verdict };
                        let escalated = self.escalate_advisor_findings(slug, tid, Some(&run.head), &mut findings);
                        return AdvisorRecord {
                            rules, head: run.head, base_oid, patch_id, status: ReviewStatus::Done, verdict,
                            provider: run.provider, model: run.model, effort: run.effort, started: run.started,
                            finished: now, cost_usd, findings, escalated, error: None, manual: run.manual,
                        };
                    }
                    "The advisor reply did not match the review format.".to_owned()
                }
                loom_engine::EndReason::Error(e) => e,
                loom_engine::EndReason::Interrupted => "Cancelled.".into(),
                loom_engine::EndReason::UsageLimit { .. } => "Usage limit reached.".into(),
            },
            Err(why) => why,
        };
        if run.manual {
            self.toast(format!("Advisor review did not finish: {fail_why}"));
        }
        failed_record(run, now, cost_usd, fail_why)
    }

    /// Escalate qualifying Advisor findings (`Blocker` / `IrreversibleRisk`) into Safeguards
    /// (`Origin::Advisor`, `Status::Open`), capping concurrent unsettled Advisor safeguards at
    /// `MAX_ADVISOR_SAFEGUARDS` and surfacing any overflow visibly so nothing is dropped silently.
    fn escalate_advisor_findings(&mut self, slug: &str, tid: &str, head: Option<&str>, findings: &mut [Finding]) -> usize {
        if !self.projects.get(slug).is_some_and(|p| p.threads.contains_key(tid)) {
            return 0;
        }
        let mut all = self.store.checks(slug, tid);
        let before = all.len();
        let (escalated, capped) = crate::advisor::apply_escalations(&mut all, findings, head, self.now());
        if all.len() != before && self.store.save_checks(slug, tid, &all).is_ok() {
            self.emit(UiEvent::Checks { slug: slug.to_owned(), tid: tid.to_owned(), items: all });
        }
        if !capped.is_empty() {
            let note = format!(
                "Advisor found {} over the {}-check open safeguard cap (review before landing): {}",
                crate::words::plural(capped.len(), "more Blocker/IrreversibleRisk finding"),
                crate::advisor::MAX_ADVISOR_SAFEGUARDS,
                capped.join("; "),
            );
            self.tr_note(slug, tid, note.clone());
            self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: note.clone() });
            self.toast(note);
        }
        escalated
    }

    /// Cancel any in-flight Advisor reviews when pausing a project or shutting down.
    pub(crate) fn cancel_advisors(&mut self, slug: &str) {
        let runs: Vec<(String, AdvisorRun)> =
            self.projects.get_mut(slug).map(|p| p.advisors.drain().collect()).unwrap_or_default();
        let stopping = self.stopping;
        for (tid, run) in runs {
            {
                let mut g = run.cancel.lock().unwrap_or_else(|e| e.into_inner());
                g.0 = true;
                if let Some(c) = g.1.take() {
                    c.cancel();
                }
            }
            if !stopping {
                if let Some(prev) = self.store.advisor(slug, &tid) {
                    self.emit_advisor(slug, &tid, prev);
                } else {
                    let rec = failed_record(run, self.now(), None, "Cancelled.".into());
                    self.emit_advisor(slug, &tid, rec);
                }
            }
        }
    }
}

pub(crate) fn running_record(run: &AdvisorRun) -> AdvisorRecord {
    AdvisorRecord {
        head: run.head.clone(), status: ReviewStatus::Running, provider: run.provider.clone(),
        model: run.model.clone(), effort: run.effort.clone(), started: run.started, manual: run.manual,
        ..AdvisorRecord::default()
    }
}

fn failed_record(run: AdvisorRun, now: i64, cost_usd: Option<f64>, error: String) -> AdvisorRecord {
    AdvisorRecord {
        head: run.head, status: ReviewStatus::Failed, provider: run.provider, model: run.model,
        effort: run.effort, started: run.started, finished: now, cost_usd, error: Some(error), manual: run.manual,
        ..AdvisorRecord::default()
    }
}

/// Read only the ground-truth `verify` line and snapshot/deliverable filenames from the newest
/// `reports/*.md` file (never the worker's `summary`).
fn latest_ground_truth_receipts(thread_dir: &std::path::Path) -> (Option<String>, Vec<String>) {
    let reports_dir = thread_dir.join("reports");
    let Ok(rd) = std::fs::read_dir(&reports_dir) else {
        return (None, Vec::new());
    };
    let mut paths: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    paths.sort();
    let Some(last) = paths.last() else {
        return (None, Vec::new());
    };
    let Ok(raw) = std::fs::read_to_string(last) else {
        return (None, Vec::new());
    };
    let Ok(rep) = serde_json::from_str::<Report>(&raw) else {
        return (None, Vec::new());
    };
    let verify = rep.verify.filter(|v| !v.trim().is_empty());
    (verify, rep.files)
}

struct AdvisorDoneArgs {
    now: i64,
    run: AdvisorRun,
    base_oid: Option<String>,
    patch_id: Option<String>,
    rules: Vec<String>,
    cost_usd: Option<f64>,
    result: Result<TurnEnd, String>,
}

struct AdvisorWorkerJob {
    tx: std::sync::mpsc::Sender<HubMsg>,
    slug: String,
    tid: String,
    seq: u64,
    title: String,
    worktree: PathBuf,
    prompt_path: PathBuf,
    base_oid: String,
    base_branch: String,
    safeguards: Vec<crate::checks::Check>,
    verify_receipt: Option<String>,
    snap_files: Vec<String>,
    prior: Option<AdvisorRecord>,
    system_file: PathBuf,
    model: String,
    effort: String,
    env: Vec<(String, String)>,
    max_budget_usd: Option<f64>,
    timeout_secs: u64,
    cancel: CancelSlot,
    provider: Arc<dyn loom_engine::Provider>,
}

/// The repository's rule files for the packet, noting their names for the review record.
fn rules_for_packet(worktree: &std::path::Path, base: &str, names: &mut Vec<String>) -> Vec<(String, String)> {
    let rules = crate::advisor::read_repo_rules(worktree, base);
    *names = rules.iter().map(|(name, _)| name.clone()).collect();
    rules
}

struct PreparedPacket { packet: String, base: Option<String>, patch_id: Option<String>, rules: Vec<String> }

fn prepare_advisor_packet(job: &AdvisorWorkerJob) -> Result<PreparedPacket, String> {
    let diff_base = crate::git::effective_base(&job.worktree, &job.base_oid, &job.base_branch);
    let (diff_stat, diff) = crate::git::diff_range(&job.worktree, &diff_base).map_err(|e| format!("git diff failed: {e}"))?;
    if diff.trim().is_empty() { return Err("no committed diff between base and HEAD".into()); }
    let patch_id = crate::git::patch_id_of_diff(&diff);
    let inc = job.prior.as_ref().and_then(|prev| {
        let clean = crate::git::is_ancestor(&job.worktree, &prev.head, "HEAD")
            || prev.base_oid.as_deref() == Some(diff_base.as_str());
        if !clean { return None; }
        let (inc_stat, inc_diff) = crate::git::diff_range(&job.worktree, &prev.head).ok()?;
        (!inc_diff.trim().is_empty()).then_some((prev, inc_stat, inc_diff))
    });
    if let Some(parent) = job.system_file.parent() { let _ = std::fs::create_dir_all(parent); }
    std::fs::write(&job.system_file, crate::advisor::system_prompt_for(inc.is_some())).map_err(|e| format!("Could not prepare Advisor review: {e}"))?;
    let prompt_md = std::fs::read_to_string(&job.prompt_path).unwrap_or_default();
    let gate_receipt = crate::advisor::read_gate_receipt(&job.worktree);
    let repo_invariants = crate::advisor::detect_repo_invariants(&job.worktree);
    let mut rules = Vec::new();
    let repo_rules = rules_for_packet(&job.worktree, &diff_base, &mut rules);
    let active_diff = inc.as_ref().map_or(diff.as_str(), |(_, _, d)| d.as_str());
    let modified_existing_tests = crate::advisor::modified_existing_test_summaries_in_worktree(&job.worktree, active_diff);
    let dismissed = job.prompt_path.parent().map(crate::advisor::load_dismissed).unwrap_or_default();
    let prior_filtered: Vec<Finding> = inc.as_ref().map(|(prev, _, _)| {
        crate::advisor::filter_prior_findings(&prev.findings, &job.safeguards, &dismissed)
    }).unwrap_or_default();
    let scoped = inc.as_ref().map(|(prev, inc_stat, inc_diff)| ScopedContext {
        prev_head: &prev.head, prior_findings: &prior_filtered, inc_diff_stat: inc_stat, inc_diff,
    });
    let packet = crate::advisor::build_packet(&PacketInputs {
        title: &job.title, prompt_md: &prompt_md, safeguards: &job.safeguards, diff_stat: &diff_stat, diff: &diff,
        verify_receipt: job.verify_receipt.as_deref(), gate_receipt: gate_receipt.as_deref(), snap_files: &job.snap_files,
        repo_invariants: &repo_invariants, repo_rules: &repo_rules, modified_existing_tests: &modified_existing_tests, scoped,
    });
    Ok(PreparedPacket { packet, base: Some(diff_base), patch_id, rules })
}

fn run_advisor_worker(job: AdvisorWorkerJob) {
    let (mut reviewed_base, mut reviewed_patch_id, mut reviewed_rules) = (None, None, Vec::new());
    let result = prepare_advisor_packet(&job).and_then(|prep| {
        reviewed_base = prep.base;
        reviewed_patch_id = prep.patch_id;
        reviewed_rules = prep.rules;
        let spec = loom_engine::Oneshot {
            cwd: job.worktree, prompt: prep.packet, system_prompt_file: Some(job.system_file),
            json_schema: Some(RESPONSE_SCHEMA.to_owned()), model: job.model, effort: loom_engine::Effort::parse(&job.effort),
            tools: vec!["Read".into(), "Grep".into()], max_tool_turns: Some(MAX_TOOL_TURNS), env: job.env,
            max_budget_usd: job.max_budget_usd, timeout_secs: job.timeout_secs,
        };
        let cancel = job.cancel;
        let mut on_spawn = |c: Arc<dyn Cancel>| {
            let mut g = cancel.lock().unwrap_or_else(|e| e.into_inner());
            if g.0 { c.cancel(); }
            g.1 = Some(c);
        };
        job.provider.oneshot(&spec, &mut |_| {}, &mut on_spawn).map_err(|e| format!("{e:#}"))
    });
    let _ = job.tx.send(HubMsg::AdvisorDone {
        slug: job.slug, tid: job.tid, seq: job.seq, base_oid: reviewed_base, patch_id: reviewed_patch_id, rules: reviewed_rules, result,
    });
}
