//! Open PR: the opt-in push-and-open path beside the local merge, and Merge on a thread whose
//! PR is open, which merges it on GitHub (see `crate::pr`). With pull requests on, Merge on any
//! other thread asks GitHub about its branch first, so a PR already merged there is never merged
//! again on this Mac.

use super::{HostRebaseDone, HostRebasePurpose, Hub, HubMsg, LandRebaseState, RebaseFetched};
use crate::model::{PipelineEvent, PipelineOutcome, PrLandingMode, ProjectStatus, StateKind, ThreadMeta, ThreadState, TurnPhase, Workspace};
use crate::checkin::{PendingReport, ReportKind};
use crate::pr::{CheckSpec, Checked, DEFAULT_SIGN_TIMEOUT, MergeRemoteErr, MergeSpec, OpenErr, OpenOutcome, OpenSpec, PrProgress, PrState, PrTerminalNotice, PullRequest, RemoteMerge, SignPushSpec};
use crate::thread_fsm::Ev;

#[derive(Clone, Copy)]
enum OpenPrCaller {
    Manual,
    Autopilot { force_draft: bool },
}

struct HostRebaseCtx {
    slug: String,
    tid: String,
    base: String,
    purpose: HostRebasePurpose,
    duration_ms: u64,
    project_active: bool,
}

struct WorkerRebasePrompt<'a> {
    base: &'a str,
    target: &'a str,
    fetch_note: Option<String>,
    conflicts: &'a [String],
    extra_prompt: Option<String>,
}

impl Hub {
    /// Why Open PR cannot run for this thread right now, if it cannot.
    fn pr_refusal(&self, slug: &str, tid: &str) -> Option<String> {
        let p = self.projects.get(slug)?;
        if !self.eff(&p.meta).pull_requests {
            return Some("Pull requests are off for this project. Turn them on in Settings.".into());
        }
        let t = p.threads.get(tid)?;
        if t.branch().is_none() || t.base().is_none() {
            return Some("This thread has no branch to open a pull request for.".into());
        }
        if self.is_landing(slug, tid) {
            return Some("This thread is being merged. Wait for the merge to finish.".into());
        }
        if let Some(repo) = t.repo()
            && self.remote_in_flight.contains(&(slug.to_owned(), repo.to_owned()))
        {
            return Some(format!("Another remote operation is already running in {repo}. Wait for it to finish."));
        }
        // Fork-PR / checked-out PR push guard: never silently push to a foreign fork or open a
        // duplicate PR when this thread tracks a live PR from a different head branch.
        if let (Some(pr), Some(local_branch)) = (t.pr.as_ref().filter(|p| p.is_live()), t.branch()) {
            if let Some(head_ref) = pr.head_ref.as_deref() {
                if head_ref != local_branch {
                    return Some(format!(
                        "PR #{} tracks branch `{head_ref}`, not local branch `{local_branch}`. Push from a matching same-repo branch instead of pushing to a foreign fork or creating a duplicate PR.",
                        pr.number
                    ));
                }
            } else if t.origin == crate::model::ThreadOrigin::PullRequest {
                return Some(format!(
                    "PR #{} was checked out onto local branch `{local_branch}`. Push from a matching same-repo branch instead of pushing to a foreign fork or creating a duplicate PR.",
                    pr.number
                ));
            }
        }
        if p.live.get(tid).is_some_and(|l| l.in_turn) {
            return Some("The thread is still working. Stop it or wait before opening a pull request.".into());
        }
        let facts = self.git_facts(slug, t);
        if facts.dirty {
            return Some("The thread has uncommitted changes; ask it to commit first.".into());
        }
        if facts.ahead == 0 {
            return Some("The thread has no commits to push.".into());
        }
        None
    }

    /// The user pressed Open PR (or Push to PR). Runs off the hub thread. A press while one is
    /// already in flight for the thread is ignored: the first one's outcome answers both.
    /// Safeguards never gate Open PR (pushing lands nothing); they are included in the PR body.
    pub(crate) fn open_pr(&mut self, slug: &str, tid: &str) {
        let _ = self.open_pr_inner(slug, tid, OpenPrCaller::Manual);
    }

    /// Stage 6 Auto-pilot PR push: runs the same lease-pinned `push_and_open` path and returns
    /// any synchronous refusal so Auto-pilot can halt cleanly instead of waiting forever.
    /// Under `PrLandingMode::SignAndPushPr`, Stage 6 stays strictly Draft-only (never auto-signs
    /// or auto-marks ready for review).
    pub(crate) fn open_pr_for_autopilot(&mut self, slug: &str, tid: &str) -> Result<(), String> {
        let force_draft = self
            .projects
            .get(slug)
            .is_some_and(|p| self.eff(&p.meta).pr_landing_mode == PrLandingMode::SignAndPushPr);
        self.open_pr_inner(slug, tid, OpenPrCaller::Autopilot { force_draft })
    }

    fn open_pr_inner(&mut self, slug: &str, tid: &str, caller: OpenPrCaller) -> Result<(), String> {
        let key = (slug.to_owned(), tid.to_owned());
        if self.pr_in_flight.contains(&key) {
            return Ok(());
        }
        if let Some(why) = self.pr_refusal(slug, tid) {
            if matches!(caller, OpenPrCaller::Manual) {
                self.toast(why.clone());
            }
            self.emit_pr_progress(slug, tid, PrProgress::Failed(why.clone()));
            return Err(why);
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else {
            let why = "This thread no longer exists.".to_owned();
            self.emit_pr_progress(slug, tid, PrProgress::Failed(why.clone()));
            return Err(why);
        };
        // `pr_refusal` has already refused a thread without both.
        let (Some(branch), Some(base)) = (t.branch().map(str::to_owned), t.base().map(str::to_owned)) else {
            return Err("This thread has no branch to open a pull request for.".into());
        };
        let now = self.now();
        let checks = self.checks_of(slug, tid);
        let head = if checks.is_empty() { None } else { self.sync_thread_head(slug, tid) };
        let force_draft = matches!(caller, OpenPrCaller::Autopilot { force_draft: true });
        let draft = force_draft
            || t.state.kind() != StateKind::ReadyForReview
            || !crate::checks::unsettled(&checks, head.as_deref()).is_empty();
        let body = pr_body(&t.last_report, &checks, head.as_deref());
        let (tx, s, th, gh_bin) = (self.tx.clone(), slug.to_owned(), tid.to_owned(), self.gh_bin.clone());
        let expected_remote_oid = t.pr.as_ref().and_then(|p| p.head.clone());
        let current_base_oid = t.base_oid().map(str::to_owned);
        let trigger = if matches!(caller, OpenPrCaller::Autopilot { .. }) { "autopilot" } else { "manual" };
        self.pr_started_mono.insert(key.clone(), (self.clock.monotonic(), trigger));
        self.pr_in_flight.insert(key);
        self.emit_pr_progress(slug, tid, PrProgress::Pushing);
        self.emit_pr_note(slug, tid, if t.pr.as_ref().is_some_and(PullRequest::is_live) { "Pushing to the pull request…" } else { "Opening a pull request…" });
        std::thread::spawn(move || {
            let spec = OpenSpec {
                worktree: std::path::Path::new(&t.cwd),
                branch: &branch,
                base: &base,
                title: &t.title,
                body: &body,
                now,
                gh_bin: gh_bin.as_deref(),
                draft,
                expected_remote_oid: expected_remote_oid.as_deref(),
                current_base_oid: current_base_oid.as_deref(),
            };
            let opening = || {
                let _ = tx.send(HubMsg::PrProgress { slug: s.clone(), tid: th.clone(), progress: PrProgress::Opening });
            };
            let result = crate::pr::push_and_open(&spec, opening).map_err(|e| OpenErr::plain(format!("{e:#}")));
            let _ = tx.send(HubMsg::PrDone { slug: s, tid: th, opened: true, result });
        });
        Ok(())
    }

    /// Two-step PR landing (`Sign & push PR`): hard Safeguards gate -> host-side
    /// `sign_branch_commits` -> `reanchor_signed_head` -> lease push -> open Ready-for-review PR
    /// (or `gh pr ready` on an existing Draft PR). Leaves the thread open (`ReadyForReview`) so
    /// `Merge PR #N` can run separately once CI and reviews clear without re-signing.
    fn validate_sign_and_push(&mut self, slug: &str, tid: &str) -> Option<(ThreadMeta, String, String)> {
        let fail = |hub: &mut Self, why: String, toast: bool| -> Option<(ThreadMeta, String, String)> {
            if toast {
                hub.toast(why.clone());
            }
            hub.emit_pr_progress(slug, tid, PrProgress::Failed(why));
            None
        };
        if let Some(why) = self.pr_refusal(slug, tid) {
            return fail(self, why, true);
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else {
            return fail(self, "This thread no longer exists.".to_owned(), false);
        };
        if t.git.landed || t.pr.as_ref().is_some_and(|p| p.state == PrState::Merged) {
            return fail(self, "This thread has already landed.".to_owned(), true);
        }
        let has_outbox = self.projects.get(slug).and_then(|p| p.rt.get(tid)).is_some_and(|rt| !rt.outbox.is_empty());
        if t.state.kind() == StateKind::Queued || has_outbox {
            return fail(self, "This thread has a pending message waiting to run. Wait for it to finish first.".to_owned(), true);
        }
        let gate_started = self.clock.monotonic();
        let refusal = self.check_refusal(slug, tid);
        let gate_ms = self.clock.monotonic().saturating_duration_since(gate_started).as_millis() as u64;
        let gate_out = if refusal.is_none() { PipelineOutcome::Resolved } else { PipelineOutcome::Churn };
        self.record_pipeline(slug, PipelineEvent::new(tid, TurnPhase::Gate, "sign_and_push_pr", gate_ms, gate_out).with_cost(Some(0.0)));
        if let Some(refusal) = refusal {
            self.emit_checks(slug, tid);
            return fail(self, refusal, true);
        }
        let (Some(branch), Some(base)) = (t.branch().map(str::to_owned), t.base().map(str::to_owned)) else {
            return fail(self, "This thread has no branch to open a pull request for.".to_owned(), true);
        };
        Some((t, branch, base))
    }

    pub(crate) fn sign_and_push_pr(&mut self, slug: &str, tid: &str) {
        self.proceed_sign_and_push_pr(slug, tid, false);
    }

    pub(crate) fn proceed_sign_and_push_pr(&mut self, slug: &str, tid: &str, skip_host_rebase: bool) {
        let key = (slug.to_owned(), tid.to_owned());
        if self.pr_in_flight.contains(&key) || self.is_landing(slug, tid) || self.rebase_fetching.contains(&key) {
            return;
        }
        let Some((t, branch, base)) = self.validate_sign_and_push(slug, tid) else { return };
        if !skip_host_rebase && self.needs_host_rebase_before_land(slug, &t) {
            self.start_host_rebase(slug, tid, HostRebasePurpose::SignAndPushPr);
            return;
        }
        let now = self.now();
        let checks = self.checks_of(slug, tid);
        let head = self.sync_thread_head(slug, tid);
        let body = pr_body(&t.last_report, &checks, head.as_deref());
        let expected_remote_oid = t.pr.as_ref().and_then(|p| p.head.clone());
        let current_base_oid = t.base_oid().map(str::to_owned);
        let (tx, s, th, gh_bin) = (self.tx.clone(), slug.to_owned(), tid.to_owned(), self.gh_bin.clone());
        self.pr_started_mono.insert(key.clone(), (self.clock.monotonic(), "sign_and_push_pr"));
        self.pr_in_flight.insert(key);
        self.emit_pr_progress(slug, tid, PrProgress::Pushing);
        self.emit_pr_note(
            slug,
            tid,
            if t.pr.as_ref().is_some_and(PullRequest::is_live) {
                "Signing & pushing to the pull request…"
            } else {
                "Signing commits & opening a pull request…"
            },
        );
        std::thread::spawn(move || {
            let spec = SignPushSpec {
                worktree: std::path::Path::new(&t.cwd),
                branch: &branch,
                base: &base,
                title: &t.title,
                body: &body,
                now,
                gh_bin: gh_bin.as_deref(),
                expected_head: head.as_deref(),
                expected_remote_oid: expected_remote_oid.as_deref(),
                current_base_oid: current_base_oid.as_deref(),
                sign_timeout: DEFAULT_SIGN_TIMEOUT,
            };
            let (tx_p, s_p, th_p) = (tx.clone(), s.clone(), th.clone());
            let result = crate::pr::sign_and_push_pr(&spec, move |progress| {
                let _ = tx_p.send(HubMsg::PrProgress { slug: s_p.clone(), tid: th_p.clone(), progress });
            });
            let _ = tx.send(HubMsg::PrDone { slug: s, tid: th, opened: true, result });
        });
    }

    /// Mark a Draft PR ready for review (`gh pr ready`), gated on the thread reporting done
    /// (`ReadyForReview`) and every safeguard being settled (D6).
    pub(crate) fn mark_pr_ready(&mut self, slug: &str, tid: &str) {
        if !self.pull_requests_on(slug) {
            self.toast("Pull requests are off for this project. Turn them on in Settings.");
            return;
        }
        let key = (slug.to_owned(), tid.to_owned());
        if self.pr_in_flight.contains(&key) {
            return;
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        if t.state.kind() != StateKind::ReadyForReview {
            self.toast("Draft PR stays draft until the thread reports done.");
            return;
        }
        if let Some(refusal) = self.check_refusal(slug, tid) {
            self.toast(refusal);
            self.emit_checks(slug, tid);
            return;
        }
        let Some(pr) = t.pr.clone().filter(|p| p.state == PrState::Draft) else {
            self.toast("This thread has no draft pull request to mark ready.");
            return;
        };
        let now = self.now();
        let (tx, s, th, gh_bin) = (self.tx.clone(), slug.to_owned(), tid.to_owned(), self.gh_bin.clone());
        self.pr_in_flight.insert(key);
        self.emit_pr_note(slug, tid, &format!("Marking pull request #{} ready…", pr.number));
        std::thread::spawn(move || {
            let result = crate::pr::mark_ready(std::path::Path::new(&t.cwd), &pr.url, now, gh_bin.as_deref())
                .map(|pr| OpenOutcome { pr, force_pushed: false, base_oid: None, resigned: None })
                .map_err(|e| OpenErr::plain(format!("{e:#}")));
            let _ = tx.send(HubMsg::PrDone { slug: s, tid: th, opened: true, result });
        });
    }

    /// Re-read the thread's PR state (or discover a PR opened outside Loom for its branch).
    /// Quiet when pull requests are off or when the thread has neither a PR nor a branch.
    pub(crate) fn refresh_pr(&mut self, slug: &str, tid: &str) {
        let Some(p) = self.projects.get(slug) else { return };
        if !self.eff(&p.meta).pull_requests {
            return;
        }
        let Some(t) = p.threads.get(tid) else { return };
        let now = self.now();
        let (tx, s, th, gh_bin) = (self.tx.clone(), slug.to_owned(), tid.to_owned(), self.gh_bin.clone());
        if let Some(pr) = t.pr.clone() {
            let cwd = t.cwd.clone();
            std::thread::spawn(move || {
                let result = crate::pr::status_with_bin(std::path::Path::new(&cwd), &pr.url, now, gh_bin.as_deref())
                    .map(|pr| OpenOutcome { pr, force_pushed: false, base_oid: None, resigned: None })
                    .map_err(|e| OpenErr::plain(format!("{e:#}")));
                let _ = tx.send(HubMsg::PrDone { slug: s, tid: th, opened: false, result });
            });
        } else if t.state.kind() != StateKind::Landing && !t.git.landed
            && let (Some(branch), Some(repo)) = (t.branch().map(str::to_owned), t.repo().and_then(|r| p.meta.repo(r)).map(|r| r.path.clone())) {
                std::thread::spawn(move || {
                    if let Ok(Some(pr)) = crate::pr::branch_pr(std::path::Path::new(&repo), &branch, now, gh_bin.as_deref()) {
                        let _ = tx.send(HubMsg::PrDone { slug: s, tid: th, opened: false, result: Ok(OpenOutcome { pr, force_pushed: false, base_oid: None, resigned: None }) });
                    }
                });
            }
    }

    fn apply_pr_done_meta(
        &mut self,
        slug: &str,
        tid: &str,
        opened: bool,
        pr: &mut PullRequest,
        base_oid: Option<String>,
    ) -> Option<(Option<PullRequest>, crate::pr::PrAttentionDelta)> {
        let t = self.thread_mut(slug, tid)?;
        if opened
            && pr.is_live()
            && pr.unresolved_threads == 0
            && let Some(prev) = t.pr.as_ref()
            && prev.number == pr.number
            && prev.head == pr.head
            && prev.unresolved_threads > 0
        {
            pr.unresolved_threads = prev.unresolved_threads;
        }
        let before = t.pr.replace(pr.clone());
        if let Some(prev) = before.as_ref()
            && prev.number == pr.number
            && prev.state == pr.state
            && !prev.is_live()
            && let Some(terminal) = pr.attention().terminal
        {
            t.pr_notices.record_terminal(pr.number, terminal, false);
        }
        let delta = t.pr_notices.diff_and_record(pr);
        let mut repinned = false;
        if let (Some(new_base), Workspace::Worktree { base_oid: cur, .. }) = (base_oid, &mut t.workspace)
            && cur.as_deref() != Some(new_base.as_str())
        {
            *cur = Some(new_base);
            repinned = true;
        }
        if pr.state == PrState::Merged && t.state.kind() == StateKind::Resolved {
            t.git.landed = true;
            if let ThreadState::Resolved { why, .. } = &mut t.state
                && !why.starts_with("Merged")
            {
                *why = format!("Merged PR #{} on GitHub", pr.number);
            }
        }
        if repinned
            && let Some(t_snap) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned()
        {
            let facts = self.git_facts(slug, &t_snap);
            if let Some(t) = self.thread_mut(slug, tid) {
                let keep_landed = t.git.landed;
                t.git = facts;
                if keep_landed {
                    t.git.landed = true;
                }
            }
        }
        Some((before, delta))
    }

    fn emit_pr_done_notices(&mut self, slug: &str, tid: &str, notice: PrDoneNotice<'_>) {
        let PrDoneNotice { pr, before, delta, ap_step, opened, force_pushed, title } = notice;
        let same_pr = before.is_some_and(|b| b.number == pr.number);
        let marked_ready = before.is_some_and(|b| b.state == PrState::Draft) && pr.state == PrState::Open;
        let line = if opened && same_pr && before.is_some_and(PullRequest::is_live) {
            if marked_ready {
                Some(format!("Marked pull request #{} ready for review: {}", pr.number, pr.url))
            } else if force_pushed {
                Some(format!("Pushed to pull request #{} (with lease): {}", pr.number, pr.url))
            } else {
                Some(format!("Pushed to pull request #{}: {}", pr.number, pr.url))
            }
        } else if opened {
            Some(format!("Pushed the branch and opened pull request #{}: {}", pr.number, pr.url))
        } else if let Some((terminal, _)) = delta.terminal {
            let resolved = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.state.kind() == StateKind::Resolved);
            if ap_step != super::autopilot::AutopilotPrStep::PausedTerminalReported {
                let coord_line = terminal.coordinator_line(tid, title, pr.number);
                self.push_report(slug, PendingReport { tid: tid.to_owned(), title: title.to_owned(), kind: ReportKind::Other, line: coord_line, error: String::new(), at: self.now() }, false);
            }
            match terminal {
                PrTerminalNotice::Merged if resolved => Some(format!("Pull request #{} was merged on GitHub.", pr.number)),
                PrTerminalNotice::Merged => Some(format!("Pull request #{} was merged on GitHub. Press Mark merged on Review to mark this thread merged and fast-forward your local {}.", pr.number, self.thread_base(slug, tid))),
                PrTerminalNotice::Closed => Some(format!("Pull request #{} was closed without merging.", pr.number)),
            }
        } else {
            None
        };
        if let Some(line) = line {
            self.tr_note(slug, tid, line);
        }
        if let Some(summary) = delta.attention_summary() {
            let note = format!("PR #{} needs attention: {summary}.", pr.number);
            self.tr_note(slug, tid, note.clone());
            self.emit_pr_note(slug, tid, &note);
            self.emit(super::UiEvent::Attention { slug: slug.to_owned() });
            let only_conflicts = delta.new_reasons.iter().all(|(r, _)| matches!(r, crate::pr::PrAttentionReason::Conflicts));
            let deferred_at_land = only_conflicts
                && self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.autopilot_state.stage == crate::autopilot::AutopilotStage::ReadyToSign && t.autopilot_state.base_stale);
            let suppress_coord = deferred_at_land
                || match ap_step {
                    super::autopilot::AutopilotPrStep::PausedReported => true,
                    super::autopilot::AutopilotPrStep::Rebased => only_conflicts,
                    super::autopilot::AutopilotPrStep::Other | super::autopilot::AutopilotPrStep::PausedTerminalReported => false,
                };
            if !suppress_coord {
                let who = if title.is_empty() { format!("Thread {tid}") } else { format!("Thread {tid} \"{title}\"") };
                self.push_report(slug, PendingReport { tid: tid.to_owned(), title: title.to_owned(), kind: ReportKind::Other, line: format!("{who}: PR #{} needs attention ({summary}).", pr.number), error: String::new(), at: self.now() }, false);
            }
        }
    }

    pub(crate) fn on_pr_done(&mut self, slug: &str, tid: &str, opened: bool, result: Result<OpenOutcome, OpenErr>) {
        if opened {
            let key = (slug.to_owned(), tid.to_owned());
            self.pr_in_flight.remove(&key);
            if let Some((started, trigger)) = self.pr_started_mono.remove(&key) {
                let duration_ms = self.clock.monotonic().saturating_duration_since(started).as_millis() as u64;
                let outcome = if result.is_ok() { PipelineOutcome::Resolved } else { PipelineOutcome::Churn };
                self.record_pipeline(slug, PipelineEvent::new(tid, TurnPhase::PrPush, trigger, duration_ms, outcome).with_cost(Some(0.0)));
            }
        }
        let OpenOutcome { mut pr, force_pushed, base_oid, resigned } = match result {
            Ok(outcome) => outcome,
            Err(OpenErr { message: e, resigned }) => {
                if let Some((old_head, signed_head)) = resigned {
                    self.reanchor_signed_head(slug, tid, &old_head, &signed_head);
                    self.save_thread(slug, tid);
                    self.emit_threads(slug);
                    self.load_review(slug, tid);
                }
                if opened {
                    self.toast(format!("Pull request not opened: {e}"));
                    self.emit_pr_progress(slug, tid, PrProgress::Failed(e.clone()));
                    self.tr_note(slug, tid, format!("Open PR failed: {e}"));
                    self.on_autopilot_pr_failed(slug, tid, &e);
                }
                return;
            }
        };
        let was_resigned = resigned.is_some();
        if let Some((old_head, signed_head)) = resigned {
            self.reanchor_signed_head(slug, tid, &old_head, &signed_head);
        }
        let Some((before, delta)) = self.apply_pr_done_meta(slug, tid, opened, &mut pr, base_oid) else { return };
        if opened {
            if let Some(t) = self.thread_mut(slug, tid) {
                t.autopilot_state.last_pushed_head = t.git.head.clone();
            }
            let new_pr = !before.as_ref().is_some_and(|b| b.number == pr.number && b.is_live());
            self.emit_pr_progress(slug, tid, PrProgress::Done { number: pr.number, url: pr.url.clone(), opened: new_pr });
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        self.refresh_land_queue(slug);
        if was_resigned {
            self.load_review(slug, tid);
        }
        self.link_stacked_base(slug, tid);
        self.link_dependents_on(slug, tid);
        if pr.state == PrState::Merged {
            self.settle_links(slug);
            self.settle_remote_ops_for_thread(slug, tid, &format!("Pull request #{} was merged on GitHub.", pr.number));
        } else if delta.terminal.as_ref().is_some_and(|(t, _)| *t == PrTerminalNotice::Closed) {
            self.settle_merge_pr_ops_for_thread(slug, tid, &format!("Pull request #{} was closed on GitHub.", pr.number));
        }
        let title = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| t.title.clone()).unwrap_or_default();
        let ap_step = self.on_autopilot_pr_done(slug, tid, opened, &delta);
        self.emit_pr_done_notices(slug, tid, PrDoneNotice { pr: &pr, before: before.as_ref(), delta: &delta, ap_step, opened, force_pushed, title: &title });
    }

    /// The project turned pull requests on (Settings), so Loom may ask GitHub.
    pub(crate) fn pull_requests_on(&self, slug: &str) -> bool {
        self.projects.get(slug).is_some_and(|p| self.eff(&p.meta).pull_requests)
    }

    /// The thread's PR when pull requests are on and it is still open (or a draft): Merge then
    /// goes to GitHub.
    pub(crate) fn live_pr(&self, slug: &str, t: &ThreadMeta) -> Option<PullRequest> {
        if !self.pull_requests_on(slug) {
            return None;
        }
        t.pr.clone().filter(PullRequest::is_live)
    }

    /// Merge with an open PR: `gh pr merge` off the hub thread, after the checks `merge` already
    /// made. A draft, or local commits the PR does not have, refuse it with what to do.
    pub(crate) fn merge_pr(&mut self, slug: &str, t: &ThreadMeta, repo: &str, refs: (&str, &str), pr: PullRequest, push_rebased: bool) {
        let (branch, base) = refs;
        if self.is_landing(slug, &t.id) {
            return;
        }
        if pr.state == PrState::Draft {
            self.toast(format!("Pull request #{} is still a draft. Mark it ready for review on GitHub, then merge.", pr.number));
            return;
        }
        if !push_rebased {
            match crate::pr::unpushed(std::path::Path::new(&t.cwd), branch) {
                Err(e) => return self.toast(format!("{e:#}")),
                Ok(0) => {}
                Ok(n) => {
                    let commits = if n == 1 { "1 commit".to_owned() } else { format!("{n} commits") };
                    return self.toast(format!("The branch has {commits} that pull request #{} does not have. Press Push to PR first.", pr.number));
                }
            }
        }
        let tid = t.id.clone();
        let head_oid = crate::git::resolve_head_oid(std::path::Path::new(&t.cwd)).ok();
        let poll_delays = self.mergeable_poll_delays.clone();
        self.begin_merge_flight(slug, &tid, repo);
        self.set_state(slug, &tid, &Ev::MergeStarted);
        self.emit_pr_note(slug, &tid, &format!("Merging pull request #{} on GitHub…", pr.number));
        let (tx, s, now, gh_bin) = (self.tx.clone(), slug.to_owned(), self.now(), self.gh_bin.clone());
        let (cwd, repo, branch, base) = (t.cwd.clone(), repo.to_owned(), branch.to_owned(), pr.base_ref.clone().unwrap_or_else(|| base.to_owned()));
        std::thread::spawn(move || {
            let spec = MergeSpec {
                worktree: std::path::Path::new(&cwd),
                repo: std::path::Path::new(&repo),
                branch: &branch,
                base: &base,
                url: &pr.url,
                now,
                gh_bin: gh_bin.as_deref(),
                head_oid: head_oid.as_deref(),
                pr_head: pr.head.as_deref(),
                sign_timeout: DEFAULT_SIGN_TIMEOUT,
                poll_delays: &poll_delays,
                push_rebased,
            };
            let (tx_p, s_p, tid_p) = (tx.clone(), s.clone(), tid.clone());
            let (tx_w, s_w, tid_w) = (tx.clone(), s.clone(), tid.clone());
            let result = crate::pr::merge_remote_with_progress(
                &spec,
                move |progress| {
                    let _ = tx_p.send(HubMsg::PrProgress { slug: s_p.clone(), tid: tid_p.clone(), progress });
                },
                move |number| {
                    let _ = tx_w.send(HubMsg::PrWaiting { slug: s_w.clone(), tid: tid_w.clone(), number });
                },
            );
            let _ = tx.send(HubMsg::PrMerged { slug: s, tid, result });
        });
    }

    pub(crate) fn on_pr_merged(&mut self, slug: &str, tid: &str, result: Result<RemoteMerge, MergeRemoteErr>) {
        self.end_merge_flight(slug, tid);
        let back_to_review = Ev::TurnCompleted { status: crate::report::ReportStatus::Done, question: None, has_changes: true, has_decision: false };
        self.emit_pr_progress(slug, tid, PrProgress::Idle);
        match result {
            Ok(RemoteMerge { pr, local, resigned }) => {
                if let Some((old_head, signed_head)) = resigned {
                    self.reanchor_signed_head(slug, tid, &old_head, &signed_head);
                }
                let (number, merged) = (pr.number, pr.state == PrState::Merged);
                if let Some(t) = self.thread_mut(slug, tid) {
                    t.pr = Some(pr);
                    if merged {
                        t.git.landed = true;
                        t.pr_notices.record_terminal(number, PrTerminalNotice::Merged, true);
                    }
                }
                self.save_thread(slug, tid);
                if merged {
                    let base = self.thread_base(slug, tid);
                    let line = match &local {
                        Ok(()) => format!("Merged pull request #{number} on GitHub and fast-forwarded your local {base}."),
                        Err(why) => format!("Merged pull request #{number} on GitHub. {why}"),
                    };
                    if let Err(why) = &local {
                        self.toast(format!("Merged pull request #{number}. {why}"));
                    }
                    self.tr_note(slug, tid, line);
                    self.set_state(slug, tid, &Ev::MergeDone);
                    self.settle_remote_ops_for_thread(slug, tid, &format!("Merged PR #{number} on GitHub."));
                    if let Some(t) = self.thread_mut(slug, tid) {
                        if let ThreadState::Resolved { why, .. } = &mut t.state {
                            *why = format!("Merged PR #{number} on GitHub");
                        }
                        t.git.landed = true;
                    }
                    self.save_thread(slug, tid);
                    self.on_thread_landed(slug, tid, format!("Merged PR #{number} on GitHub."));
                    self.emit_threads(slug);
                    self.emit_base_ahead(slug);
                } else {
                    self.tr_note(slug, tid, format!("GitHub took the merge of pull request #{number}, but it is not merged yet. It may wait for checks or a merge queue."));
                    self.set_state(slug, tid, &back_to_review);
                }
            }
            Err(MergeRemoteErr { message: e, resigned }) => {
                if let Some((old_head, signed_head)) = resigned {
                    self.reanchor_signed_head(slug, tid, &old_head, &signed_head);
                }
                self.toast(format!("Pull request not merged: {e}"));
                self.tr_note(slug, tid, format!("Merging the pull request failed: {e}"));
                self.set_state(slug, tid, &back_to_review);
            }
        }
        self.load_review(slug, tid);
    }

    /// Re-anchor verified safeguards from `old_head` to `signed_head` after Sign-at-Land verified
    /// an identical tree, so a post-sign merge refusal never makes verified safeguards go stale.
    pub(crate) fn reanchor_signed_head(&mut self, slug: &str, tid: &str, old_head: &str, signed_head: &str) {
        if let Some(t) = self.thread_mut(slug, tid) {
            t.git.head = Some(signed_head.to_owned());
            if t.autopilot_state.ready_head.as_deref() == Some(old_head) {
                t.autopilot_state.ready_head = Some(signed_head.to_owned());
            }
        }
        let mut items = self.checks_of(slug, tid);
        let mut changed = false;
        for c in &mut items {
            if let Some(ev) = &mut c.evidence
                && ev.head.as_deref() == Some(old_head)
            {
                ev.head = Some(signed_head.to_owned());
                changed = true;
            }
        }
        if changed && self.store.save_checks(slug, tid, &items).is_ok() {
            self.emit_checks(slug, tid);
        }
    }

    fn thread_base(&self, slug: &str, tid: &str) -> String {
        self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| t.base().map(str::to_owned)).unwrap_or_else(|| "base branch".into())
    }

    /// Merge with no cached open PR while pull requests are on, after the checks `merge` already
    /// made: off the hub thread, GitHub is asked about the branch before anything merges
    /// (`crate::pr::merge_checked`). A PR merged there is never merged again here; local merge runs
    /// only when `allow_local` is true (explicit `MergeTarget::LocalOnly`).
    pub(crate) fn check_and_merge(&mut self, slug: &str, t: &ThreadMeta, repo: &str, branch: &str, base: &str, allow_local: bool) {
        let tid = t.id.clone();
        self.begin_merge_flight(slug, &tid, repo);
        self.set_state(slug, &tid, &Ev::MergeStarted);
        let (tx, s, now, gh_bin) = (self.tx.clone(), slug.to_owned(), self.now(), self.gh_bin.clone());
        let (repo, branch, base, known) = (repo.to_owned(), branch.to_owned(), base.to_owned(), t.pr.clone());
        std::thread::spawn(move || {
            let spec = CheckSpec { repo: std::path::Path::new(&repo), branch: &branch, base: &base, known: known.as_ref(), allow_local, now, gh_bin: gh_bin.as_deref() };
            let result = crate::pr::merge_checked(&spec).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::MergeChecked { slug: s, tid, result });
        });
    }

    pub(crate) fn on_merge_checked(&mut self, slug: &str, tid: &str, result: Result<Checked, String>) {
        self.end_merge_flight(slug, tid);
        let back_to_review = Ev::TurnCompleted { status: crate::report::ReportStatus::Done, question: None, has_changes: true, has_decision: false };
        let mut refresh_ahead = false;
        let (line, toast, ev) = match result {
            Ok(Checked::Local { pr, outcome, unsigned }) => {
                if let Some(pr) = pr {
                    self.record_pr(slug, tid, pr);
                }
                return self.on_merged(slug, tid, Ok(outcome), unsigned);
            }
            Ok(Checked::NoPr(pr)) => {
                let said = if let Some(pr) = pr {
                    let n = pr.number;
                    if pr.state == PrState::Closed
                        && let Some(t) = self.thread_mut(slug, tid)
                    {
                        t.pr_notices.record_terminal(n, PrTerminalNotice::Closed, true);
                    }
                    self.record_pr(slug, tid, pr);
                    format!("Pull request #{n} is closed on GitHub, so Loom did not merge locally. Press Open PR to open a new pull request, or Merge locally to merge on this Mac.")
                } else {
                    "No open pull request was found on GitHub, so Loom did not merge locally. Press Open PR to open one, or Merge locally to merge on this Mac.".to_owned()
                };
                (said.clone(), Some(said), back_to_review)
            }
            Ok(Checked::Open(pr)) => {
                let n = pr.number;
                self.record_pr(slug, tid, pr);
                let said = format!("Pull request #{n} is open on GitHub, so Loom did not merge this branch locally. Press Merge PR #{n} to merge it there.");
                (said.clone(), Some(said), back_to_review)
            }
            Ok(Checked::Merged { pr, local }) => {
                refresh_ahead = true;
                self.complete_checked_merged(slug, tid, pr, local)
            }
            Ok(Checked::Partial(pr)) => {
                let n = pr.number;
                self.record_pr(slug, tid, pr);
                let said = format!("Pull request #{n} was merged on GitHub without some of this branch's commits, so Loom did not merge. Ask the thread to open a new pull request for them.");
                (said.clone(), Some(said), back_to_review)
            }
            Err(e) => {
                let said = format!("Merge not started: {e}");
                (said.clone(), Some(said), back_to_review)
            }
        };
        if let Some(toast) = toast {
            self.toast(toast);
        }
        self.tr_note(slug, tid, line);
        self.set_state(slug, tid, &ev);
        if refresh_ahead {
            self.emit_base_ahead(slug);
        }
        self.load_review(slug, tid);
    }

    fn complete_checked_merged(&mut self, slug: &str, tid: &str, pr: PullRequest, local: Result<(), String>) -> (String, Option<String>, Ev) {
        let n = pr.number;
        self.record_pr(slug, tid, pr);
        if let Some(t) = self.thread_mut(slug, tid) {
            t.git.landed = true;
            t.pr_notices.record_terminal(n, PrTerminalNotice::Merged, true);
        }
        self.settle_remote_ops_for_thread(slug, tid, &format!("Pull request #{n} was already merged on GitHub."));
        self.on_thread_landed(slug, tid, format!("PR #{n} confirmed merged on GitHub."));
        match local {
            Ok(()) => (format!("Pull request #{n} was already merged on GitHub. Loom made no merge commit and fast-forwarded your local {}.", self.thread_base(slug, tid)), None, Ev::MergeDone),
            Err(why) => (format!("Pull request #{n} was already merged on GitHub. Loom made no merge commit. {why}"), Some(format!("Pull request #{n} is already merged. {why}")), Ev::MergeDone),
        }
    }

    /// Keep what GitHub said about the thread's PR.
    fn record_pr(&mut self, slug: &str, tid: &str, pr: PullRequest) {
        if let Some(t) = self.thread_mut(slug, tid) {
            t.pr = Some(pr);
        }
        self.save_thread(slug, tid);
    }

    pub(crate) fn emit_pr_progress(&self, slug: &str, tid: &str, progress: PrProgress) {
        self.emit(super::UiEvent::PrProgress { slug: slug.to_owned(), tid: tid.to_owned(), progress });
    }

    pub(crate) fn emit_pr_note(&self, slug: &str, tid: &str, text: &str) {
        self.emit(super::UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: text.to_owned() });
    }

    /// Fetch `origin/<base>` off the hub thread (bounded, graceful offline fallback), then ask
    /// the thread to rebase onto `origin/<base>` (or local `<base>` when no remote ref exists).
    pub(crate) fn ask_rebase(&mut self, slug: &str, tid: &str) {
        self.ask_rebase_with_origin(slug, tid, false, RebaseNote::None);
    }

    pub(crate) fn ask_rebase_with_origin(
        &mut self,
        slug: &str,
        tid: &str,
        autopilot: bool,
        note: RebaseNote,
    ) {
        if !self.accepting(slug) {
            return;
        }
        if self.is_landing(slug, tid) {
            self.toast("This thread is being merged. Wait for the merge to finish before rebasing.");
            return;
        }
        let key = (slug.to_owned(), tid.to_owned());
        if self.rebase_fetching.contains(&key) {
            return;
        }
        let Some(p) = self.projects.get(slug) else { return };
        let Some(t) = p.threads.get(tid) else { return };
        let base = t.base().map(str::to_owned).unwrap_or_else(|| "the base branch".into());
        let repo_path = t.repo().and_then(|r| p.meta.repo(r)).map(|r| r.path.clone());
        let can_fast_path = !matches!(note, RebaseNote::RequiredAdvisor(_));
        let extra_prompt = match note {
            RebaseNote::None => None,
            RebaseNote::OptionalMinor(s) | RebaseNote::RequiredAdvisor(s) => Some(s),
        };
        // Host-side clean rebase fast-path for Auto-pilot threads when there are no bundled Advisor
        // fixes to run: if `git rebase` applies cleanly (0 conflicts), carry forward Safeguards and
        // Advisor with 0 LLM turns; only abort and wake the worker on actual textual conflict.
        let use_host_fast_path = can_fast_path && (autopilot || self.autopilot_enabled_ignoring_pause(slug, tid));
        if use_host_fast_path && t.base().is_some() && std::path::Path::new(&t.cwd).is_dir() && !t.git.dirty {
            self.start_host_rebase(slug, tid, HostRebasePurpose::AskRebase { autopilot, extra_prompt });
            return;
        }
        let Some(repo_path) = repo_path else {
            self.deliver_worker_rebase_prompt(slug, tid, WorkerRebasePrompt { base: &base, target: &base, fetch_note: None, conflicts: &[], extra_prompt });
            return;
        };
        self.rebase_fetching.insert(key);
        self.emit_pr_note(slug, tid, &format!("Fetching origin/{base}…"));
        let (tx, s, th, timeout) = (self.tx.clone(), slug.to_owned(), tid.to_owned(), self.fetch_timeout);
        std::thread::spawn(move || {
            let rp = std::path::Path::new(&repo_path);
            let fetch_note = match crate::git::fetch_base(rp, &base, timeout) {
                Ok(()) | Err(crate::git::FetchError::NoRemote | crate::git::FetchError::NoBranch) => None,
                Err(crate::git::FetchError::Failed(reason)) => Some(format!("Could not fetch origin/{base} ({reason}); rebasing against existing refs.")),
            };
            let remote_ref = format!("refs/remotes/origin/{base}");
            let target = if crate::git::resolve_oid(rp, &remote_ref).is_ok() {
                format!("origin/{base}")
            } else {
                base.clone()
            };
            let _ = tx.send(HubMsg::RebaseFetched(RebaseFetched {
                slug: s,
                tid: th,
                base,
                target,
                fetch_note,
                autopilot,
                extra_prompt,
            }));
        });
    }

    pub(crate) fn on_rebase_fetched(&mut self, req: RebaseFetched) {
        let RebaseFetched { slug, tid, base, target, fetch_note, autopilot, extra_prompt } = req;
        self.rebase_fetching.remove(&(slug.clone(), tid.clone()));
        if !self.projects.get(&slug).is_some_and(|p| p.meta.status == ProjectStatus::Active) {
            return;
        }
        // Human-wins preemption: if the user took over the thread while Auto-pilot was fetching
        // `origin/<base>`, drop the queued autonomous rebase prompt.
        if autopilot && self.projects.get(&slug).and_then(|p| p.threads.get(&tid)).is_some_and(|t| t.autopilot_state.paused_by_user) {
            self.record_pipeline(&slug, PipelineEvent::new(&tid, TurnPhase::Rebase, "autopilot", 0, PipelineOutcome::Superseded).with_cost(Some(0.0)));
            return;
        }
        if !autopilot {
            self.stage_turn_telemetry(&slug, &tid, TurnPhase::Rebase, "manual", None);
        }
        self.deliver_worker_rebase_prompt(&slug, &tid, WorkerRebasePrompt { base: &base, target: &target, fetch_note, conflicts: &[], extra_prompt });
    }

    fn deliver_worker_rebase_prompt(&mut self, slug: &str, tid: &str, p: WorkerRebasePrompt<'_>) {
        if let Some(note) = p.fetch_note {
            self.tr_note(slug, tid, note);
        }
        let fetched_prefix = if p.target.starts_with("origin/") {
            format!("Loom fetched `{}`. ", p.target)
        } else {
            String::new()
        };
        let conflict_tail = if p.conflicts.is_empty() {
            String::new()
        } else {
            format!(" Conflicting files: {}.", p.conflicts.join(", "))
        };
        let mut msg = format!(
            "Merging your branch into `{}` hit conflicts.{conflict_tail} {fetched_prefix}Rebase your branch onto `{}` (do not push), resolve only the conflicting files, leave no stale `REBASE_HEAD`, run a targeted check for touched files (avoid full-workspace rebuilds unless required), and report.",
            p.base, p.target
        );
        if let Some(extra) = p.extra_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            msg.push_str("\n\n");
            msg.push_str(extra);
        }
        self.send_to_thread(slug, tid, &msg);
    }

    /// True when an Auto-pilot thread under `RebasePolicy::AtLand` (or marked `base_stale`) should
    /// run the host-side clean rebase fast-path right before Land.
    pub(crate) fn needs_host_rebase_before_land(&self, slug: &str, t: &ThreadMeta) -> bool {
        // Set when a stacked PR moved to a new base: its commits must be replayed before a push.
        if t.autopilot_state.base_stale {
            return true;
        }
        let Some(p) = self.projects.get(slug) else { return false };
        let eff = self.eff(&p.meta);
        if !crate::autopilot::is_effective_enabled(eff.autopilot, t.autopilot) {
            return false;
        }
        if eff.autopilot_rebase_policy != crate::autopilot::RebasePolicy::AtLand && !t.autopilot_state.base_stale {
            return false;
        }
        if t.pr.as_ref().is_some_and(|pr| pr.is_live() && pr.mergeable == Some(crate::pr::Mergeable::Conflicting)) {
            return true;
        }
        let Some(base) = t.base() else { return false };
        let worktree = std::path::Path::new(&t.cwd);
        let head = t.git.head.clone().or_else(|| self.thread_head(slug, &t.id));
        head.is_some_and(|h| worktree.is_dir() && crate::git::base_moved_ahead(worktree, base, &h))
    }

    /// A stacked thread's parent landed: move its open PR to `to` on GitHub, off the hub thread.
    /// `from` guards against moving a PR that someone already pointed elsewhere.
    pub(crate) fn retarget_pr(&mut self, slug: &str, tid: &str, from: &str, to: &str) {
        if !self.pull_requests_on(slug) {
            return;
        }
        let Some(t) = self.thread_mut(slug, tid) else { return };
        let Some(pr) = t.pr.clone().filter(|pr| pr.is_live() && pr.base_ref.as_deref() == Some(from)) else { return };
        t.autopilot_state.base_stale = true;
        let cwd = t.cwd.clone();
        self.save_thread(slug, tid);
        let now = self.now();
        let (tx, s, th, to, gh_bin) = (self.tx.clone(), slug.to_owned(), tid.to_owned(), to.to_owned(), self.gh_bin.clone());
        std::thread::spawn(move || {
            let msg = match crate::pr::retarget(std::path::Path::new(&cwd), &pr.url, pr.number, &to, now, gh_bin.as_deref()) {
                Ok(pr) => HubMsg::PrDone { slug: s, tid: th, opened: false, result: Ok(OpenOutcome { pr, force_pushed: false, base_oid: None, resigned: None }) },
                Err(e) => HubMsg::PrProgress { slug: s, tid: th, progress: PrProgress::Failed(format!("Pull request #{} still targets its old base: {e:#}", pr.number)) },
            };
            let _ = tx.send(msg);
        });
    }

    /// Run `git::try_clean_rebase` off the hub thread before Land or on explicit `AskRebase`.
    pub(crate) fn start_host_rebase(&mut self, slug: &str, tid: &str, purpose: HostRebasePurpose) {
        let key = (slug.to_owned(), tid.to_owned());
        if self.rebase_fetching.contains(&key) {
            return;
        }
        let Some((cwd, base, current_base_oid)) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| {
            Some((t.cwd.clone(), t.base()?.to_owned(), t.base_oid().map(str::to_owned)))
        }) else {
            return;
        };
        self.rebase_fetching.insert(key);
        self.emit_pr_note(slug, tid, &format!("Rebasing cleanly onto origin/{base}…"));
        let (tx, s, th, timeout) = (self.tx.clone(), slug.to_owned(), tid.to_owned(), self.fetch_timeout);
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let outcome = crate::git::try_clean_rebase(std::path::Path::new(&cwd), &base, current_base_oid.as_deref(), timeout);
            let duration_ms = started.elapsed().as_millis() as u64;
            let _ = tx.send(HubMsg::HostRebaseDone(HostRebaseDone {
                slug: s,
                tid: th,
                base,
                purpose,
                duration_ms,
                outcome,
            }));
        });
    }

    pub(crate) fn on_host_rebase_done(&mut self, done: HostRebaseDone) {
        let HostRebaseDone { slug, tid, base, purpose, duration_ms, outcome } = done;
        self.rebase_fetching.remove(&(slug.clone(), tid.clone()));
        if !self.projects.get(&slug).is_some_and(|p| p.threads.contains_key(&tid)) {
            return;
        }
        let project_active = self.projects.get(&slug).is_some_and(|p| p.meta.status == ProjectStatus::Active);
        let ctx = HostRebaseCtx { slug, tid, base, purpose, duration_ms, project_active };
        match outcome {
            crate::git::HostRebaseOutcome::AlreadyUpToDate { head, base_oid, target, fetch_note } => {
                self.on_host_rebase_up_to_date(ctx, head, base_oid, target, fetch_note);
            }
            crate::git::HostRebaseOutcome::Clean { old_head, new_head, new_base_oid, target, fetch_note } => {
                self.on_host_rebase_clean(ctx, old_head, new_head, new_base_oid, target, fetch_note);
            }
            crate::git::HostRebaseOutcome::Conflict { target, conflicts, fetch_note } => {
                self.on_host_rebase_conflict(ctx, target, conflicts, fetch_note);
            }
            crate::git::HostRebaseOutcome::Failed { target, reason } => {
                self.record_pipeline(&ctx.slug, PipelineEvent::new(&ctx.tid, TurnPhase::Rebase, "host_rebase", ctx.duration_ms, PipelineOutcome::Churn).with_cost(Some(0.0)));
                let msg = format!("Host rebase onto `{target}` did not run: {reason}");
                if matches!(ctx.purpose, HostRebasePurpose::AskRebase { autopilot: true, .. }) {
                    self.autopilot_pause_for_human(&ctx.slug, &ctx.tid, msg, None);
                } else {
                    self.toast(msg.clone());
                    self.tr_note(&ctx.slug, &ctx.tid, msg);
                }
            }
        }
    }

    fn on_host_rebase_up_to_date(&mut self, ctx: HostRebaseCtx, head: String, base_oid: String, target: String, fetch_note: Option<String>) {
        let HostRebaseCtx { slug, tid, base, purpose, duration_ms, project_active } = ctx;
        if let Some(t) = self.thread_mut(&slug, &tid) {
            t.git.head = Some(head);
            t.autopilot_state.base_stale = false;
            if let Workspace::Worktree { base_oid: cur, .. } = &mut t.workspace {
                *cur = Some(base_oid.clone());
                if let Some(rk) = &mut t.resume_key {
                    rk.base_oid = Some(base_oid);
                }
            }
        }
        self.save_thread(&slug, &tid);
        self.emit_threads(&slug);
        self.record_pipeline(&slug, PipelineEvent::new(&tid, TurnPhase::Rebase, "host_rebase", duration_ms, PipelineOutcome::Skipped).with_cost(Some(0.0)));
        match purpose {
            HostRebasePurpose::Merge(target_kind) => {
                if let Some(note) = fetch_note {
                    self.tr_note(&slug, &tid, note);
                }
                self.proceed_merge(&slug, &tid, target_kind, LandRebaseState::UpToDate);
            }
            HostRebasePurpose::SignAndPushPr => {
                if let Some(note) = fetch_note {
                    self.tr_note(&slug, &tid, note);
                }
                self.proceed_sign_and_push_pr(&slug, &tid, true);
            }
            HostRebasePurpose::AskRebase { autopilot, extra_prompt } => {
                let pr_conflicting = self.projects.get(&slug).and_then(|p| p.threads.get(&tid)).is_some_and(|t| {
                    t.pr.as_ref().is_some_and(|pr| pr.is_live() && pr.mergeable == Some(crate::pr::Mergeable::Conflicting))
                        || matches!(t.state, ThreadState::WaitingOnYou(crate::model::Wait::MergeConflict { .. }))
                });
                if pr_conflicting && project_active {
                    let paused = autopilot && self.projects.get(&slug).and_then(|p| p.threads.get(&tid)).is_some_and(|t| t.autopilot_state.paused_by_user);
                    if paused {
                        self.record_pipeline(&slug, PipelineEvent::new(&tid, TurnPhase::Rebase, "autopilot", 0, PipelineOutcome::Superseded).with_cost(Some(0.0)));
                        return;
                    }
                    if !autopilot {
                        self.stage_turn_telemetry(&slug, &tid, TurnPhase::Rebase, "manual", None);
                    }
                    self.deliver_worker_rebase_prompt(&slug, &tid, WorkerRebasePrompt { base: &base, target: &target, fetch_note, conflicts: &[], extra_prompt });
                } else {
                    if let Some(note) = fetch_note {
                        self.tr_note(&slug, &tid, note);
                    }
                    self.tr_note(&slug, &tid, format!("Branch is already up to date with `{target}` (0 worker turns)."));
                    if autopilot && self.autopilot_active_for_thread(&slug, &tid) {
                        self.autopilot_evaluate(&slug, &tid, None);
                    }
                }
            }
        }
    }

    fn apply_host_rebase_git_state(&mut self, slug: &str, tid: &str, old_head: &str, new_head: &str, new_base_oid: String) -> Option<String> {
        if let Some(t) = self.thread_mut(slug, tid) {
            t.git.head = Some(new_head.to_owned());
            t.autopilot_state.base_stale = false;
            if let Workspace::Worktree { base_oid, .. } = &mut t.workspace {
                *base_oid = Some(new_base_oid.clone());
                if let Some(rk) = &mut t.resume_key {
                    rk.base_oid = Some(new_base_oid);
                }
            }
        }
        if let Some(snap) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() {
            let facts = self.git_facts(slug, &snap);
            if let Some(t) = self.thread_mut(slug, tid) {
                let keep_landed = t.git.landed;
                t.git = facts;
                t.git.head = Some(new_head.to_owned());
                if keep_landed {
                    t.git.landed = true;
                }
            }
        }
        let (_checks_carried, advisor_carried) = self.carry_forward_on_clean_rebase(slug, tid);
        let refusal = self.check_refusal(slug, tid);
        let advisor_ok = self.store.advisor(slug, tid).is_none_or(|r| r.status == crate::advisor::ReviewStatus::Done && r.head == new_head);
        if let Some(t) = self.thread_mut(slug, tid) {
            if t.autopilot_state.ready_head.as_deref() == Some(old_head) {
                t.autopilot_state.ready_head = (refusal.is_none() && (advisor_carried || advisor_ok)).then(|| new_head.to_owned());
            }
            if old_head != new_head && refusal.is_some() {
                t.autopilot_state.begin_rebase_refresh();
            }
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        refusal
    }

    fn on_host_rebase_clean(&mut self, ctx: HostRebaseCtx, old_head: String, new_head: String, new_base_oid: String, target: String, fetch_note: Option<String>) {
        let HostRebaseCtx { slug, tid, purpose, duration_ms, .. } = ctx;
        if let Some(note) = fetch_note {
            self.tr_note(&slug, &tid, note);
        }
        let refusal = self.apply_host_rebase_git_state(&slug, &tid, &old_head, &new_head, new_base_oid);
        let already_rebased = !self.rebased_threads.insert((slug.clone(), tid.clone()));
        let outcome = if already_rebased { PipelineOutcome::Superseded } else { PipelineOutcome::Resolved };
        self.record_pipeline(&slug, PipelineEvent::new(&tid, TurnPhase::Rebase, "host_rebase", duration_ms, outcome).with_cost(Some(0.0)));
        let note = format!("Host-rebased cleanly onto `{target}` in {duration_ms}ms (0 worker turns).");
        self.tr_note(&slug, &tid, note.clone());
        self.emit_pr_note(&slug, &tid, &note);

        match purpose {
            HostRebasePurpose::Merge(target_kind) => {
                if let Some(why) = refusal {
                    self.on_host_rebase_stale_gate(&slug, &tid, "land", &target, &why);
                } else {
                    self.proceed_merge(&slug, &tid, target_kind, LandRebaseState::Rebased);
                }
            }
            HostRebasePurpose::SignAndPushPr => {
                if let Some(why) = refusal {
                    self.on_host_rebase_stale_gate(&slug, &tid, "sign_and_push_pr", &target, &why);
                } else {
                    self.proceed_sign_and_push_pr(&slug, &tid, true);
                }
            }
            HostRebasePurpose::AskRebase { autopilot, .. } => {
                self.load_review(&slug, &tid);
                if autopilot && old_head != new_head {
                    if let Some(t) = self.thread_mut(&slug, &tid) {
                        t.autopilot_state.refund_rebase_dispatch();
                    }
                    self.save_thread(&slug, &tid);
                    self.emit_threads(&slug);
                }
                if autopilot && self.autopilot_active_for_thread(&slug, &tid) {
                    self.autopilot_evaluate(&slug, &tid, None);
                }
            }
        }
    }

    fn on_host_rebase_stale_gate(&mut self, slug: &str, tid: &str, trigger: &str, target: &str, why: &str) {
        self.record_pipeline(slug, PipelineEvent::new(tid, TurnPhase::Gate, trigger, 0, PipelineOutcome::Churn).with_cost(Some(0.0)));
        self.toast(format!("Rebased cleanly onto `{target}`, but safeguards must re-verify: {why}"));
        self.emit_checks(slug, tid);
        if self.autopilot_active_for_thread(slug, tid) {
            self.autopilot_evaluate(slug, tid, None);
        }
        self.load_review(slug, tid);
    }

    fn on_host_rebase_conflict(&mut self, ctx: HostRebaseCtx, target: String, conflicts: Vec<String>, fetch_note: Option<String>) {
        let HostRebaseCtx { slug, tid, base, purpose, duration_ms, project_active } = ctx;
        if let Some(t) = self.thread_mut(&slug, &tid) {
            t.autopilot_state.base_stale = false;
        }
        self.save_thread(&slug, &tid);
        self.emit_threads(&slug);
        self.record_pipeline(&slug, PipelineEvent::new(&tid, TurnPhase::Rebase, "host_rebase", duration_ms, PipelineOutcome::Churn).with_cost(Some(0.0)));

        let files = if conflicts.is_empty() { "one or more files".to_owned() } else { conflicts.join(", ") };
        if !project_active {
            let msg = format!("Host rebase onto `{target}` hit conflicts in {files} and was aborted cleanly. Resume the project to ask the thread to resolve them.");
            self.toast(msg.clone());
            self.tr_note(&slug, &tid, msg);
            return;
        }
        let from_land = matches!(purpose, HostRebasePurpose::Merge(_) | HostRebasePurpose::SignAndPushPr);
        let (autopilot_origin, extra_prompt) = match purpose {
            HostRebasePurpose::AskRebase { autopilot, extra_prompt } => (autopilot, extra_prompt),
            HostRebasePurpose::Merge(_) | HostRebasePurpose::SignAndPushPr => (self.autopilot_active_for_thread(&slug, &tid), None),
        };
        if autopilot_origin
            && self.projects.get(&slug).and_then(|p| p.threads.get(&tid)).is_some_and(|t| t.autopilot_state.paused_by_user)
        {
            self.record_pipeline(&slug, PipelineEvent::new(&tid, TurnPhase::Rebase, "autopilot", 0, PipelineOutcome::Superseded).with_cost(Some(0.0)));
            return;
        }
        if from_land && autopilot_origin {
            let head = self.projects.get(&slug).and_then(|p| p.threads.get(&tid)).and_then(|t| t.git.head.clone()).unwrap_or_default();
            let sig = crate::autopilot::conflict_signature("host_rebase", &head);
            let cap = self.eff_of(&slug).map_or(crate::autopilot::DEFAULT_MAX_LOOPS, |e| crate::autopilot::clamp_max_loops(e.autopilot_max_loops));
            if let Some(reason) = self.projects.get(&slug).and_then(|p| p.threads.get(&tid)).and_then(|t| {
                crate::autopilot::circuit_trip_reason(&t.autopilot_state, crate::autopilot::LoopBudget::Rebase, &sig, cap)
            }) {
                self.autopilot_trip_circuit(&slug, &tid, reason, sig, None);
                return;
            }
            self.record_autopilot_dispatch(&slug, &tid, crate::autopilot::AutopilotStage::Rebasing, sig);
        }
        let trigger = if autopilot_origin { "autopilot" } else { "manual" };
        self.stage_turn_telemetry(&slug, &tid, TurnPhase::Rebase, trigger, None);
        self.tr_note(&slug, &tid, format!("Host rebase onto `{target}` hit conflicts in {files} and was aborted cleanly; waking thread to resolve."));
        self.deliver_worker_rebase_prompt(&slug, &tid, WorkerRebasePrompt { base: &base, target: &target, fetch_note, conflicts: &conflicts, extra_prompt });
    }

    /// Standalone `SyncBase`: fetch `origin/<base>` and fast-forward clean local base branch(es)
    /// off the hub thread. Never forces or touches dirty/diverged checkouts.
    pub(crate) fn sync_base(&mut self, slug: &str, repo_name: Option<&str>) {
        if self.sync_base_in_flight.contains(slug) {
            return;
        }
        let Some(p) = self.projects.get(slug) else { return };
        let targets: Vec<(String, String, String)> = p
            .meta
            .repos
            .iter()
            .filter(|r| repo_name.is_none_or(|want| r.name == want))
            .map(|r| (r.name.clone(), r.path.clone(), r.base.clone()))
            .collect();
        if targets.is_empty() {
            self.toast("This project has no repository to sync.");
            return;
        }
        self.sync_base_in_flight.insert(slug.to_owned());
        let (tx, s, timeout) = (self.tx.clone(), slug.to_owned(), self.fetch_timeout);
        std::thread::spawn(move || {
            let mut results = Vec::with_capacity(targets.len());
            for (name, path, base) in targets {
                let rp = std::path::Path::new(&path);
                let resolved_base = crate::git::resolve_base_branch(rp, &base)
                    .unwrap_or_else(|| crate::git::current_branch(rp).unwrap_or_else(|_| "main".into()));
                let outcome = crate::git::sync_base(rp, &resolved_base, timeout);
                results.push((name, outcome));
            }
            let _ = tx.send(HubMsg::BaseSynced { slug: s, results });
        });
    }

    pub(crate) fn on_base_synced(&mut self, slug: &str, results: Vec<(String, crate::git::BaseSync)>) {
        self.sync_base_in_flight.remove(slug);
        let msg = if results.len() == 1 {
            results[0].1.summary()
        } else {
            results.iter().map(|(name, r)| format!("{name}: {}", r.summary())).collect::<Vec<_>>().join(" ")
        };
        if !msg.is_empty() {
            self.toast(msg);
        }
        let moved: Vec<(String, String)> = results
            .iter()
            .filter_map(|(repo, res)| match res {
                crate::git::BaseSync::FastForwarded { base, .. } => Some((repo.clone(), base.clone())),
                crate::git::BaseSync::UpToDate { .. }
                | crate::git::BaseSync::LocalAhead { .. }
                | crate::git::BaseSync::Diverged { .. }
                | crate::git::BaseSync::Blocked { .. }
                | crate::git::BaseSync::Offline { .. }
                | crate::git::BaseSync::Skipped { .. } => None,
            })
            .collect();
        self.emit(super::UiEvent::BaseSynced { slug: slug.to_owned(), results });
        self.emit_base_ahead(slug);
        for (repo, base) in moved {
            self.on_base_moved_for_siblings(slug, &repo, &base, None);
        }
    }

    /// Re-read purely local `<base>` vs `origin/<base>` commit counts for each repository in the
    /// project off the hub thread and emit `UiEvent::BaseAhead` so the UI can show (or clear) the
    /// `Push <base>` cue without blocking the hub actor loop.
    pub(crate) fn emit_base_ahead(&mut self, slug: &str) {
        let Some(p) = self.projects.get(slug) else { return };
        let entry = self.base_ahead_seq.entry(slug.to_owned()).or_insert(0);
        *entry = entry.wrapping_add(1);
        let seq = *entry;
        let targets: Vec<(String, String, String)> = p.meta.repos.iter().map(|r| (r.name.clone(), r.path.clone(), r.base.clone())).collect();
        if targets.is_empty() {
            self.emit(super::UiEvent::BaseAhead { slug: slug.to_owned(), repos: Vec::new() });
            return;
        }
        let (tx, s) = (self.tx.clone(), slug.to_owned());
        std::thread::spawn(move || {
            let mut repos = Vec::new();
            for (name, path, configured_base) in targets {
                let rp = std::path::Path::new(&path);
                let Some(base) = crate::git::resolve_base_branch(rp, &configured_base) else { continue };
                if let Some((ahead, behind)) = crate::git::base_ahead(rp, &base) {
                    let move_to_origin = (behind > 0).then(|| crate::git::check_move_base_to_origin(rp, &base));
                    repos.push(crate::git::BaseAhead { repo: name, base, ahead, behind, move_to_origin });
                }
            }
            let _ = tx.send(HubMsg::BaseAhead { slug: s, seq, repos });
        });
    }

    pub(crate) fn on_base_ahead(&self, slug: &str, seq: u64, repos: Vec<crate::git::BaseAhead>) {
        if self.base_ahead_seq.get(slug).copied() != Some(seq) {
            return;
        }
        self.emit(super::UiEvent::BaseAhead { slug: slug.to_owned(), repos });
    }

    /// Standalone `PushBase`: push local `<base>` to `origin/<base>` off the hub thread.
    /// Never force-pushes; non-fast-forward rejection surfaces cleanly with recovery guidance.
    pub(crate) fn push_base(&mut self, slug: &str, repo_name: Option<&str>) {
        if self.push_base_in_flight.contains(slug) {
            return;
        }
        let Some(p) = self.projects.get(slug) else {
            self.emit(super::UiEvent::BasePushed { slug: slug.to_owned(), results: Vec::new() });
            return;
        };
        let targets: Vec<(String, String, String)> = p
            .meta
            .repos
            .iter()
            .filter(|r| repo_name.is_none_or(|want| r.name == want))
            .map(|r| (r.name.clone(), r.path.clone(), r.base.clone()))
            .collect();
        if targets.is_empty() {
            self.toast("This project has no repository to push.");
            self.emit(super::UiEvent::BasePushed { slug: slug.to_owned(), results: Vec::new() });
            return;
        }
        self.push_base_in_flight.insert(slug.to_owned());
        let (tx, s, timeout) = (self.tx.clone(), slug.to_owned(), self.fetch_timeout);
        std::thread::spawn(move || {
            let mut results = Vec::with_capacity(targets.len());
            for (name, path, base) in targets {
                let rp = std::path::Path::new(&path);
                let outcome = match crate::git::resolve_base_branch(rp, &base) {
                    Some(resolved_base) => crate::git::push_base(rp, &resolved_base, timeout),
                    None => crate::git::PushBaseOutcome::Failed {
                        base: "base".into(),
                        reason: "Could not determine the repository's base branch.".into(),
                    },
                };
                results.push((name, outcome));
            }
            let _ = tx.send(HubMsg::BasePushed { slug: s, results });
        });
    }

    pub(crate) fn on_base_pushed(&mut self, slug: &str, results: Vec<(String, crate::git::PushBaseOutcome)>) {
        self.push_base_in_flight.remove(slug);
        let msg = if results.len() == 1 {
            results[0].1.summary()
        } else {
            results.iter().map(|(name, r)| format!("{name}: {}", r.summary())).collect::<Vec<_>>().join(" ")
        };
        if !msg.is_empty() {
            self.toast(msg);
        }
        self.emit(super::UiEvent::BasePushed { slug: slug.to_owned(), results });
        self.emit_base_ahead(slug);
    }

    /// `Move main to origin…` (D7): re-verify all four safety checks and pinned OIDs off the hub
    /// thread, save a backup ref for Undo, and move local `<base>` to `origin/<base>`.
    pub(crate) fn move_base_to_origin(&mut self, slug: &str, repo_name: &str, expected_local: &str, expected_remote: &str) {
        let Some(repo) = self.projects.get(slug).and_then(|p| p.meta.repo(repo_name)).cloned() else {
            self.toast(format!("Repository `{repo_name}` not found."));
            return;
        };
        if self.repo_merge_in_flight(&repo.path) {
            self.toast(format!("Another merge is already running in {}. Wait for it to finish before moving the base branch.", repo.name));
            return;
        }
        // Register per-repo flight marker so concurrent Merge/Land/Move/Undo wait until move finishes.
        let flight_tid = format!("__move_base__:{}", repo.name);
        self.begin_merge_flight(slug, &flight_tid, &repo.path);
        let (tx, s, rname, now) = (self.tx.clone(), slug.to_owned(), repo.name.clone(), self.now());
        let (el, er) = (expected_local.to_owned(), expected_remote.to_owned());
        std::thread::spawn(move || {
            let rp = std::path::Path::new(&repo.path);
            let outcome = match crate::git::resolve_base_branch(rp, &repo.base) {
                Some(base) => crate::git::move_base_to_origin(rp, &base, &el, &er, now),
                None => crate::git::MoveBaseOutcome::Failed {
                    base: "base".into(),
                    reason: "Could not determine the repository's base branch.".into(),
                },
            };
            let _ = tx.send(HubMsg::BaseMoved { slug: s, repo: rname, outcome });
        });
    }

    pub(crate) fn on_base_moved(&mut self, slug: &str, repo: &str, outcome: crate::git::MoveBaseOutcome) {
        let flight_tid = format!("__move_base__:{repo}");
        self.end_merge_flight(slug, &flight_tid);
        self.toast(outcome.summary());
        self.emit(super::UiEvent::BaseMoved { slug: slug.to_owned(), repo: repo.to_owned(), outcome });
        self.emit_base_ahead(slug);
    }

    /// Undo a prior `Move main to origin…` off the hub thread with a per-repo flight marker,
    /// using its saved backup ref and pinned to `expected_current`.
    pub(crate) fn restore_base_backup(&mut self, slug: &str, repo_name: &str, base: &str, backup_ref: &str, expected_current: &str) {
        let Some(repo) = self.projects.get(slug).and_then(|p| p.meta.repo(repo_name)).cloned() else {
            self.toast(format!("Repository `{repo_name}` not found."));
            return;
        };
        if self.repo_merge_in_flight(&repo.path) {
            self.toast(format!("Another merge is already running in {}. Wait for it to finish before restoring `{base}`.", repo.name));
            return;
        }
        let flight_tid = format!("__restore_base__:{}", repo.name);
        self.begin_merge_flight(slug, &flight_tid, &repo.path);
        let (tx, s, rname, base_s, bref, exp) = (self.tx.clone(), slug.to_owned(), repo.name.clone(), base.to_owned(), backup_ref.to_owned(), expected_current.to_owned());
        std::thread::spawn(move || {
            let result = crate::git::restore_base_backup(std::path::Path::new(&repo.path), &base_s, &bref, &exp)
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::BaseRestored { slug: s, repo: rname, base: base_s, result });
        });
    }

    pub(crate) fn on_base_restored(&mut self, slug: &str, repo: &str, base: &str, result: Result<(), String>) {
        let flight_tid = format!("__restore_base__:{repo}");
        self.end_merge_flight(slug, &flight_tid);
        match result {
            Ok(()) => {
                self.toast(format!("Restored local `{base}` from backup."));
                self.emit_base_ahead(slug);
            }
            Err(e) => self.toast(format!("Could not restore `{base}`: {e}")),
        }
    }

    /// Check out an existing GitHub pull request (`#123`, `123`, or URL) into a new worktree
    /// thread. Off-actor `loom-pr-checkout` validates the host/repo, fetches `+refs/pull/<N>/head`
    /// and base ref, creates the worktree, seeds builds, and runs `setup_cmd`.
    fn resolve_pr_checkout_target(&mut self, slug: &str, repo: Option<&str>, pr_ref: &str) -> Option<(crate::model::Repo, crate::pr::PrTarget)> {
        if !self.pull_requests_on(slug) {
            self.toast("Pull requests are off for this project. Turn them on in Settings.");
            return None;
        }
        let p = self.projects.get(slug)?;
        if p.meta.status != ProjectStatus::Active {
            self.accepting(slug);
            return None;
        }
        if p.meta.freeze_new_threads {
            self.toast(super::threads::RELEASE_FREEZE_TOAST);
            return None;
        }
        let repo_meta = match repo.map(str::trim).filter(|r| !r.is_empty()) {
            Some(name) => match p.meta.repo(name).cloned() {
                Some(r) => r,
                None => {
                    let known = p.meta.repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
                    self.toast(format!("Cannot check out PR: `{name}` is not one of this project's repositories ({known})."));
                    return None;
                }
            },
            None => match p.meta.repos.as_slice() {
                [only] => only.clone(),
                [] => {
                    self.toast("Cannot check out a pull request: this project has no repository.");
                    return None;
                }
                many => {
                    let known = many.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
                    self.toast(format!("Choose which repository to check out the PR into ({known})."));
                    return None;
                }
            },
        };
        let target = match crate::pr::parse_pr_ref(pr_ref) {
            Ok(t) => t,
            Err(e) => {
                self.toast(format!("{e}"));
                return None;
            }
        };
        if let Some(existing) = p.threads.values().find(|t| {
            t.state.kind() != StateKind::Resolved
                && t.repo() == Some(repo_meta.name.as_str())
                && t.pr.as_ref().is_some_and(|pr| pr.number == target.number)
        }).cloned() {
            self.toast(format!("PR #{} is already open in \"{}\".", target.number, existing.title));
            self.emit(super::UiEvent::ThreadNote { slug: slug.to_owned(), tid: existing.id.clone(), text: format!("PR #{} is already checked out in this thread.", target.number) });
            self.open_thread(slug, &existing.id);
            return None;
        }
        Some((repo_meta, target))
    }

    pub(crate) fn checkout_pr(&mut self, slug: &str, repo: Option<&str>, pr_ref: &str, prompt: Option<&str>) {
        let Some((repo_meta, target)) = self.resolve_pr_checkout_target(slug, repo, pr_ref) else { return };
        let inflight_key = (slug.to_owned(), repo_meta.name.clone(), target.number);
        if self.pr_checkouts_in_flight.contains(&inflight_key) {
            self.toast(format!("PR #{} is already being checked out.", target.number));
            return;
        }
        let day = self.now().div_euclid(86_400);
        let Some(p) = self.projects.get_mut(slug) else { return };
        if p.meta.fuse_day != day {
            p.meta.fuse_day = day;
            p.meta.fuse_count = 0;
        }
        if p.meta.fuse_count >= super::DAILY_THREAD_FUSE {
            self.toast(format!("Cannot check out PR: this project already started {} threads today.", super::DAILY_THREAD_FUSE));
            return;
        }
        p.meta.fuse_count += 1;
        let tid = format!("t-{:04}", p.meta.next_thread);
        p.meta.next_thread += 1;
        let worktree_root = self.store.project_worktree_root(&self.cfg, &p.meta);
        let mut env = crate::model::merged_env(&self.cfg.env, &p.meta.env);
        env.push(("LOOM_PROJECT".to_owned(), slug.to_owned()));
        env.push(("LOOM_THREAD_ID".to_owned(), tid.clone()));
        let seeds = self.cfg.reuse_builds.then(|| worktree_root.clone());
        self.save_project(slug);
        self.pr_checkouts_in_flight.insert(inflight_key);

        let (tx, slug_o, tid_o, repo_name) = (self.tx.clone(), slug.to_owned(), tid, repo_meta.name);
        let repo_path = std::path::PathBuf::from(&repo_meta.path);
        let (setup_cmd, gh_bin, fetch_timeout, pr_number) = (repo_meta.setup_cmd, self.gh_bin.clone(), self.fetch_timeout, target.number);
        let prompt_clean = prompt.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        self.toast(format!("Checking out PR #{pr_number}…"));
        let (tx_err, slug_err, repo_err, tid_err) = (tx.clone(), slug_o.clone(), repo_name.clone(), tid_o.clone());
        if let Err(e) = std::thread::Builder::new().name(format!("loom-pr-checkout-{pr_number}")).spawn(move || {
            let res = (|| -> anyhow::Result<Box<PrCheckoutWorkerResult>> {
                let spec = crate::pr::PrCheckoutSpec { slug: &slug_o, tid: &tid_o, repo_name: &repo_name, repo_path: &repo_path, worktree_root: &worktree_root, target: &target, gh_bin: gh_bin.as_deref(), fetch_timeout, seeds: seeds.as_deref(), env: &env };
                let outcome = crate::pr::checkout_pr_worktree(&spec)?;
                let git_identity = super::threads::run_setup_cmd(&repo_path, &outcome.worktree_path, &setup_cmd, &env, None)?;
                Ok(Box::new(PrCheckoutWorkerResult { outcome, git_identity }))
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::PrCheckedOut { slug: slug_o, repo_name, tid: tid_o, pr_number, prompt: prompt_clean, result: res });
        }) {
            let _ = tx_err.send(HubMsg::PrCheckedOut { slug: slug_err, repo_name: repo_err, tid: tid_err, pr_number, prompt: None, result: Err(format!("Failed to spawn PR checkout thread: {e}")) });
        }
    }

    fn build_checked_out_meta(
        &self,
        slug: &str,
        repo_name: &str,
        tid: &str,
        outcome: &crate::pr::PrCheckoutOutcome,
        has_prompt: bool,
        now: i64,
    ) -> Option<(ThreadMeta, String)> {
        let p = self.projects.get(slug)?;
        let defaults = self.cfg.project_defaults();
        let threads_choice = p.meta.effective(&defaults).threads;
        let provider_id = crate::model::valid_provider(&threads_choice.provider);
        let probe = self.probes.iter().find(|pr| pr.provider == provider_id);
        let (model, effort) = super::threads::resolve_thread_model_effort(probe, None, None, &threads_choice.model, &threads_choice.effort);
        let snap = &outcome.snapshot;
        let pr = PullRequest::from_snapshot(snap, now);
        let raw_title = snap.title.trim();
        let title = if raw_title.is_empty() { format!("PR #{}", snap.number) } else { crate::model::clip(raw_title, 80) };
        let base_branch = if snap.base_ref.trim().is_empty() {
            p.meta.repo(repo_name).map(|r| r.base.clone()).unwrap_or_else(|| "main".into())
        } else {
            snap.base_ref.trim().to_owned()
        };
        let state = if has_prompt {
            ThreadState::Queued { why: "Waiting for a free worker slot".into() }
        } else if pr.is_live() {
            ThreadState::ReadyForReview { why: String::new() }
        } else {
            ThreadState::Idle { why: String::new() }
        };
        let meta = ThreadMeta {
            provider: provider_id.clone(),
            native_session_id: uuid::Uuid::new_v4().to_string(),
            model: model.clone(),
            effort: effort.clone(),
            routed_by: crate::model::RoutedBy::Default,
            initial_route: Some(crate::model::InitialRoute { provider: provider_id, model, effort, routed_by: crate::model::RoutedBy::Default }),
            workspace: Workspace::Worktree { repo: repo_name.to_owned(), branch: outcome.branch.clone(), base: base_branch, base_oid: outcome.base_oid.clone() },
            cwd: outcome.worktree_path.to_string_lossy().into_owned(),
            prepared: true,
            pending_prompt: has_prompt,
            pr: Some(pr),
            state,
            ..ThreadMeta::new(tid.to_owned(), title.clone(), crate::model::ThreadOrigin::PullRequest, now)
        };
        Some((meta, title))
    }

    pub(crate) fn on_pr_checked_out(
        &mut self,
        slug: &str,
        repo_name: &str,
        tid: &str,
        pr_number: u64,
        prompt: Option<String>,
        result: Result<PrCheckoutWorkerResult, String>,
    ) {
        self.pr_checkouts_in_flight.remove(&(slug.to_owned(), repo_name.to_owned(), pr_number));
        let PrCheckoutWorkerResult { outcome, git_identity } = match result {
            Ok(r) => r,
            Err(e) => {
                self.toast(format!("Could not check out PR #{pr_number}: {e}"));
                return;
            }
        };
        if let Some((key, id)) = git_identity {
            self.git_identity_cache.insert(key, id);
        }
        let now = self.now();
        let Some(p) = self.projects.get(slug) else { return };
        if let Some(existing) = p.threads.values().find(|t| {
            t.state.kind() != StateKind::Resolved && t.repo() == Some(repo_name) && t.pr.as_ref().is_some_and(|pr| pr.number == outcome.snapshot.number)
        }).cloned() {
            self.toast(format!("PR #{} is already open in \"{}\".", outcome.snapshot.number, existing.title));
            self.open_thread(slug, &existing.id);
            return;
        }
        let Some((meta, title)) = self.build_checked_out_meta(slug, repo_name, tid, &outcome, prompt.is_some(), now) else { return };
        let dir = self.store.thread_dir(slug, tid);
        let _ = self.store.fs().create_dir_all(&dir.join("reports"));
        if let Some(ref text) = prompt {
            let _ = self.store.write_atomic(&dir.join("prompt.md"), text.as_bytes());
        }
        if let Some(p) = self.projects.get_mut(slug) {
            p.threads.insert(tid.to_owned(), meta);
        }
        self.ensure_port_slot(slug, tid);
        if let Some(t_snap) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() {
            let facts = self.git_facts(slug, &t_snap);
            if let Some(t) = self.thread_mut(slug, tid) {
                t.git = facts;
                if t.git.head.is_none() {
                    t.git.head = Some(outcome.head_oid);
                }
            }
        }
        self.link_stacked_base(slug, tid);
        self.save_thread(slug, tid);
        self.link_dependents_on(slug, tid);
        self.checkpoint(slug, tid, crate::checkpoint::CheckpointKind::Start, "Start of the thread");
        let snap = &outcome.snapshot;
        self.tr_note(slug, tid, format!("Checked out PR #{} ({} → {}): {}", snap.number, snap.head_ref, snap.base_ref, snap.url));
        if let Some(line) = outcome.seed.sentence_with(|id| self.projects.get(slug).and_then(|p| p.threads.get(id)).map(|t| t.title.clone())) {
            self.tr_note(slug, tid, line);
        }
        self.toast(format!("Checked out PR #{} into \"{}\"", snap.number, title));
        if let Some(text) = prompt {
            self.conv_push(slug, crate::model::ConvBody::ThreadCard { text: title, thread: tid.to_owned(), asked: text.clone() });
            let n = self.tr_user(slug, tid, &text, crate::model::Delivery::Pending);
            if let Some(rt) = self.rt(slug, tid) {
                rt.outbox.push_back((n, text));
            }
            self.set_state(slug, tid, &Ev::Enqueued);
            self.start_queued();
        } else {
            self.emit_threads(slug);
        }
    }
}

/// Off-actor PR checkout result returned via [`HubMsg::PrCheckedOut`].
pub(crate) struct PrCheckoutWorkerResult {
    pub outcome: crate::pr::PrCheckoutOutcome,
    pub git_identity: Option<(super::GitIdentityKey, crate::git::GitIdentity)>,
}

/// The PR description: the thread's last report, its safeguards (with state and evidence at
/// `head`), and where it came from.
pub(crate) fn pr_body(report: &str, checks: &[crate::checks::Check], head: Option<&str>) -> String {
    let mut parts = Vec::new();
    let report = report.trim();
    if !report.is_empty() {
        parts.push(report.to_owned());
    }
    if let Some(sec) = crate::checks::pr_section(checks, head) {
        parts.push(sec);
    }
    if parts.is_empty() {
        "Opened from Loom.".to_owned()
    } else {
        format!("{}\n\n---\nOpened from Loom.", parts.join("\n\n"))
    }
}

pub(crate) enum RebaseNote {
    None,
    OptionalMinor(String),
    RequiredAdvisor(String),
}

struct PrDoneNotice<'a> {
    pr: &'a PullRequest,
    before: Option<&'a PullRequest>,
    delta: &'a crate::pr::PrAttentionDelta,
    ap_step: super::autopilot::AutopilotPrStep,
    opened: bool,
    force_pushed: bool,
    title: &'a str,
}
