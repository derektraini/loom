//! Gated Coordinator remote writes (`push`, `merge_pr`, `land`, `sync_base`) and in-place Land
//! preview lifecycle in the Hub.
//!
//! Nothing remote ever executes from a Coordinator action: `propose_remote` only computes a pinned
//! preview and persists a [`RemoteOpRecord`] in `remote_ops.json` (plus a confirmation card in the
//! Coordinator conversation). Execution happens exclusively inside [`Hub::respond_remote`] after
//! explicit user approval, re-verifying every pinned OID and enforcing hard Safeguards gating with
//! zero bypass.

use super::{Hub, HubMsg};
use crate::coordinator::prompt::Event;
use crate::model::{ConvBody, ProjectStatus, StateKind};
use crate::pr::{DEFAULT_SIGN_TIMEOUT, MergeSpec, PrProgress, PrState};
use crate::remote::{
    BranchPreviewSpec, DEFAULT_REMOTE_TIMEOUT, PushRelation, RemoteOpKind, RemoteOpRecord,
    RemoteOpStatus,
};
use crate::thread_fsm::Ev;

impl Hub {
    /// Emit the project's persisted `remote_ops.json` list to the UI (`UiEvent::RemoteOps`).
    pub(crate) fn emit_remote_ops(&self, slug: &str) {
        let ops = self.store.remote_ops(slug);
        self.emit(super::UiEvent::RemoteOps { slug: slug.to_owned(), ops });
    }

    /// Invalidate any `Open` remote ops for `tid` when the thread lands, resolves, or its PR merges
    /// through another path so stale Land/Merge cards never stay approvable or hold the sidebar amber.
    pub(crate) fn settle_remote_ops_for_thread(&mut self, slug: &str, tid: &str, reason: &str) {
        let mut ops = self.store.remote_ops(slug);
        let mut changed = false;
        let pr_merged = reason.contains("Merged PR #") || reason.contains("merged on GitHub");
        for op in &mut ops {
            if op.status == RemoteOpStatus::Open && op.thread.as_deref() == Some(tid) {
                op.status = RemoteOpStatus::Stale;
                op.result = Some(reason.to_owned());
                if pr_merged && let Some(pr) = &mut op.pr { pr.state = PrState::Merged; }
                changed = true;
            }
        }
        if changed {
            let _ = self.store.save_remote_ops(slug, &ops);
            self.emit(super::UiEvent::RemoteOps { slug: slug.to_owned(), ops });
        }
    }

    /// Invalidate only `Open` `MergePr` remote ops for `tid` when a PR is closed without
    /// merging, leaving post-close `Push` / `Land` proposals intact.
    pub(crate) fn settle_merge_pr_ops_for_thread(&mut self, slug: &str, tid: &str, reason: &str) {
        let mut ops = self.store.remote_ops(slug);
        let mut changed = false;
        for op in &mut ops {
            if op.status == RemoteOpStatus::Open
                && op.op == RemoteOpKind::MergePr
                && op.thread.as_deref() == Some(tid)
            {
                op.status = RemoteOpStatus::Stale;
                op.result = Some(reason.to_owned());
                changed = true;
            }
        }
        if changed {
            let _ = self.store.save_remote_ops(slug, &ops);
            self.emit(super::UiEvent::RemoteOps { slug: slug.to_owned(), ops });
        }
    }

    /// On project open/recovery, mark any `Running` remote ops as `Uncertain` (t-0047 invariant 7).
    pub(crate) fn recover_remote_ops(&mut self, slug: &str) {
        let mut ops = self.store.remote_ops(slug);
        let mut changed = false;
        for op in &mut ops {
            if op.status == RemoteOpStatus::Running {
                op.status = RemoteOpStatus::Uncertain;
                op.result = Some("Loom restarted while this remote operation was running. Refresh to see the current state.".into());
                changed = true;
            }
        }
        if changed {
            let _ = self.store.save_remote_ops(slug, &ops);
        }
    }

    /// Coordinator `propose_remote` action: validate inputs and spawn an off-thread read-only
    /// preview that posts a gated confirmation card. Never executes a remote write directly.
    pub(crate) fn propose_remote(
        &mut self,
        slug: &str,
        op_str: &str,
        thread: Option<&str>,
        repo: Option<&str>,
        reason: Option<&str>,
    ) -> String {
        if !self.pull_requests_on(slug) {
            let note = "Pull requests are off for this project; turn them on in Project Settings › Workflow.".to_owned();
            self.conv_push(slug, ConvBody::System { text: note.clone(), interrupted: None, memory_diff: None });
            return note;
        }
        let Some(op) = RemoteOpKind::parse(op_str) else {
            return format!("unknown remote op `{op_str}`");
        };
        if op == RemoteOpKind::SyncBase {
            return self.start_sync_base_preview(slug, repo, reason, true);
        }
        let Some(tid_raw) = thread.filter(|s| !s.trim().is_empty()) else {
            return format!("`propose_remote` ({op_str}) requires a thread id");
        };
        let Some(tid) = self.projects.get(slug).and_then(|p| {
            if p.threads.contains_key(tid_raw) {
                Some(tid_raw.to_owned())
            } else {
                p.threads.values().find(|t| t.title == tid_raw).map(|t| t.id.clone())
            }
        }) else {
            return format!("thread `{tid_raw}` not found");
        };
        self.start_branch_remote_preview(slug, &tid, op, reason, PreviewSource::Coordinator)
    }

    /// UI `Command::PreviewLand`: open or refresh the in-place Land preview for a Ready to land
    /// thread without posting a duplicate card in the Coordinator conversation.
    pub(crate) fn preview_land(&mut self, slug: &str, tid: &str) {
        if !self.pull_requests_on(slug) {
            self.toast("Pull requests are off for this project. Enable Pull requests in Settings to preview Land.");
            return;
        }
        let _ = self.start_branch_remote_preview(slug, tid, RemoteOpKind::Land, None, PreviewSource::InPlace);
    }

    fn start_sync_base_preview(
        &mut self,
        slug: &str,
        repo_name: Option<&str>,
        reason: Option<&str>,
        suggested: bool,
    ) -> String {
        let Some(p) = self.projects.get(slug) else {
            return "project not found".into();
        };
        let repo = match repo_name {
            Some(name) => p.meta.find_repo(name).cloned(),
            None if p.meta.repos.len() == 1 => p.meta.repos.first().cloned(),
            None => None,
        };
        let Some(repo) = repo else {
            return "specify `repo` for `sync_base` in a multi-repository project".into();
        };
        let Some(base) = crate::git::resolve_base_branch(std::path::Path::new(&repo.path), &repo.base) else {
            return format!("could not resolve base branch for `{}`", repo.name);
        };
        let id = self.next_remote_op_id(slug);
        let now = self.now();
        let timeout = self.fetch_timeout;
        let (tx, s, r_reason) = (self.tx.clone(), slug.to_owned(), reason.map(str::to_owned));
        std::thread::spawn(move || {
            let result = crate::remote::preview_sync_base(&crate::remote::SyncPreviewSpec {
                id,
                repo_name: repo.name,
                repo_path: std::path::Path::new(&repo.path),
                base: &base,
                reason: r_reason,
                suggested,
                now,
                timeout,
            })
            .map(Box::new)
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::RemotePreview { slug: s, result, post_card: true });
        });
        "sync_base preview started".into()
    }

    fn start_branch_remote_preview(
        &mut self,
        slug: &str,
        tid: &str,
        op: RemoteOpKind,
        reason: Option<&str>,
        source: PreviewSource,
    ) -> String {
        let suggested = source == PreviewSource::Coordinator;
        let post_card = source == PreviewSource::Coordinator;
        let Some(p) = self.projects.get(slug) else {
            return "project not found".into();
        };
        let Some(t) = p.threads.get(tid).cloned() else {
            return format!("thread `{tid}` not found");
        };
        if p.live.get(tid).is_some_and(|l| l.in_turn) {
            return format!("thread `{tid}` is still working");
        }
        let Some(repo) = t.repo().and_then(|r| p.meta.repo(r)).cloned() else {
            return format!("thread `{tid}` has no repository");
        };
        let (Some(branch), Some(base)) = (t.branch().map(str::to_owned), t.base().map(str::to_owned)) else {
            return format!("thread `{tid}` has no branch");
        };
        let sign_and_ready = op == RemoteOpKind::Push
            && self.eff(&p.meta).pr_landing_mode == crate::model::PrLandingMode::SignAndPushPr;
        let checks = self.store.checks_for_gate(slug, tid);
        let head = if checks.is_empty() { None } else { self.sync_thread_head(slug, tid) };
        let unsettled_safeguards: Vec<String> = crate::checks::unsettled(&checks, head.as_deref())
            .into_iter()
            .map(|c| c.text.clone())
            .collect();
        let id = self.next_remote_op_id(slug);
        let now = self.now();
        let timeout = self.fetch_timeout;
        let (tx, s, gh_bin) = (self.tx.clone(), slug.to_owned(), self.gh_bin.clone());
        let r_reason = reason.map(str::to_owned);
        let known_pr = t.pr.clone();
        std::thread::spawn(move || {
            let result = crate::remote::preview_branch_op(&BranchPreviewSpec {
                id,
                op,
                repo_name: repo.name,
                repo_path: std::path::Path::new(&repo.path),
                worktree: std::path::Path::new(&t.cwd),
                thread_id: t.id,
                thread_title: t.title,
                branch: &branch,
                base: &base,
                reason: r_reason,
                suggested,
                sign_and_ready,
                unsettled_safeguards,
                known_pr,
                gh_bin: gh_bin.as_deref(),
                now,
                timeout,
            })
            .map(Box::new)
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::RemotePreview { slug: s, result, post_card });
        });
        format!("{} preview started for {tid}", op.as_str())
    }

    fn next_remote_op_id(&mut self, slug: &str) -> String {
        self.remote_op_seq = self.remote_op_seq.wrapping_add(1);
        let base = self.store.remote_ops(slug).len();
        format!("rop-{:04}-{}-{}", base + 1, self.now(), self.remote_op_seq)
    }

    pub(crate) fn on_remote_preview(
        &mut self,
        slug: &str,
        result: Result<RemoteOpRecord, String>,
        post_card: bool,
    ) {
        let rec = match result {
            Ok(r) => r,
            Err(e) => {
                self.toast(format!("Could not prepare remote preview: {e}"));
                if post_card {
                    self.conv_push(slug, ConvBody::System { text: format!("Remote preview failed: {e}"), interrupted: None, memory_diff: None });
                }
                return;
            }
        };
        let mut ops = self.store.remote_ops(slug);
        // Replace any prior Open record for the same (op, thread, repo).
        for existing in &mut ops {
            if existing.status == RemoteOpStatus::Open
                && existing.op == rec.op
                && existing.thread == rec.thread
                && existing.repo == rec.repo
            {
                existing.status = RemoteOpStatus::Replaced;
            }
        }
        let op_id = rec.id.clone();
        let fallback_text = format!(
            "{} · {}",
            rec.op.as_str(),
            rec.thread_title.as_deref().unwrap_or(&rec.repo)
        );
        ops.push(rec);
        let _ = self.store.save_remote_ops(slug, &ops);
        self.emit(super::UiEvent::RemoteOps { slug: slug.to_owned(), ops });
        if post_card {
            self.conv_push(slug, ConvBody::RemoteOp { op_id, text: fallback_text });
        }
    }

    /// Single gated entry point for approving or dismissing a [`RemoteOpRecord`].
    /// Enforces master switch (`pull_requests`), hard Safeguards gating (zero bypass), Draft PR
    /// refusal, land-order holds, single-flight per repo, and exact OID pin re-verification.
    fn validate_remote_thread_gates(&mut self, slug: &str, rec: &RemoteOpRecord, repo_meta: &crate::model::Repo) -> bool {
        let Some(tid) = rec.thread.as_deref() else { return false };
        self.flush_checkpoints_for(slug, tid);
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else {
            self.toast("This thread no longer exists.");
            return false;
        };
        if t.state.kind() == StateKind::Resolved || t.git.landed {
            self.settle_remote_ops_for_thread(slug, tid, "This thread has already landed.");
            self.toast("This thread has already landed.");
            return false;
        }
        if self.is_landing(slug, tid) {
            self.toast("This thread is already merging. Wait for it to finish.");
            return false;
        }
        if self.pr_in_flight.contains(&(slug.to_owned(), tid.to_owned())) {
            self.toast("A pull request operation is already running for this thread. Wait for it to finish.");
            return false;
        }
        let busy = t.state.kind() == StateKind::Working
            || self.prep_inflight.contains(&(slug.to_owned(), tid.to_owned()))
            || self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.holds_slot());
        if busy {
            self.toast("The thread is still working. Stop it or wait before running a remote operation.");
            return false;
        }
        let has_outbox = self.projects.get(slug).and_then(|p| p.rt.get(tid)).is_some_and(|rt| !rt.outbox.is_empty());
        if t.state.kind() == StateKind::Queued || has_outbox {
            self.toast("This thread has a pending message waiting to run. Wait for it to finish first.");
            return false;
        }
        if self.git_facts(slug, &t).dirty {
            self.toast("The thread has uncommitted changes; ask it to commit first.");
            return false;
        }
        let needs_safeguards = (rec.op == RemoteOpKind::Push && rec.sign_and_ready)
            || matches!(rec.op, RemoteOpKind::MergePr | RemoteOpKind::Land);
        if needs_safeguards
            && let Some(refusal) = self.check_refusal(slug, tid)
        {
            self.toast(refusal);
            self.emit_checks(slug, tid);
            return false;
        }
        if matches!(rec.op, RemoteOpKind::MergePr | RemoteOpKind::Land) {
            if let Some(refusal) = self.link_refusal(slug, &t) {
                self.toast(refusal);
                return false;
            }
            if rec.pr.as_ref().is_some_and(|p| p.state == PrState::Draft) {
                self.toast("This pull request is still a draft. Mark it ready for review first.");
                return false;
            }
            if self.repo_merge_in_flight(&repo_meta.path) {
                self.toast(format!("Another merge is already running in {}.", repo_meta.name));
                return false;
            }
        }
        true
    }

    fn begin_remote_op_flight(&mut self, slug: &str, rec: &RemoteOpRecord, repo_meta: &crate::model::Repo) {
        if matches!(rec.op, RemoteOpKind::MergePr | RemoteOpKind::Land)
            && let Some(ref tid) = rec.thread
        {
            self.begin_merge_flight(slug, tid, &repo_meta.path);
            self.set_state(slug, tid, &Ev::MergeStarted);
            self.emit_pr_progress(slug, tid, PrProgress::Merging);
        } else if rec.op == RemoteOpKind::Push
            && let Some(ref tid) = rec.thread
        {
            self.pr_in_flight.insert((slug.to_owned(), tid.clone()));
            if rec.sign_and_ready {
                self.emit_pr_progress(slug, tid, PrProgress::Pushing);
            }
        } else if rec.op == RemoteOpKind::SyncBase {
            self.begin_merge_flight(slug, &format!("__sync_base__:{}", repo_meta.name), &repo_meta.path);
        }
    }

    fn spawn_remote_op_worker(&self, slug: &str, rec: RemoteOpRecord, repo_path: String) {
        let thread_snap = rec.thread.as_deref().and_then(|tid| self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned());
        let worktree_path = thread_snap.as_ref().map(|t| t.cwd.clone()).unwrap_or_else(|| repo_path.clone());
        let pr_title = thread_snap.as_ref().map(|t| t.title.clone()).or_else(|| rec.thread_title.clone()).unwrap_or_default();
        let pr_body_text = if rec.op == RemoteOpKind::Push && rec.sign_and_ready
            && let (Some(tid), Some(t)) = (rec.thread.as_deref(), thread_snap.as_ref())
        {
            super::pr::pr_body(&t.last_report, &self.checks_of(slug, tid), rec.head.as_deref())
        } else {
            String::new()
        };
        let current_base_oid = thread_snap.as_ref().and_then(|t| t.base_oid().map(str::to_owned));
        let (tx, s, op_id_owned, gh_bin, now, poll_delays) = (self.tx.clone(), slug.to_owned(), rec.id.clone(), self.gh_bin.clone(), self.now(), self.mergeable_poll_delays.clone());
        std::thread::spawn(move || {
            let outcome = run_remote_op_worker(&rec, &WorkerCtx {
                repo_path: std::path::Path::new(&repo_path),
                worktree_path: std::path::Path::new(&worktree_path),
                gh_bin: gh_bin.as_deref(),
                now,
                poll_delays: &poll_delays,
                tx: &tx,
                slug: &s,
                pr_title: &pr_title,
                pr_body: &pr_body_text,
                current_base_oid: current_base_oid.as_deref(),
            });
            let _ = tx.send(HubMsg::RemoteDone { slug: s, op_id: op_id_owned, outcome });
        });
    }

    pub(crate) fn respond_remote(&mut self, slug: &str, op_id: &str, approve: bool) {
        let mut ops = self.store.remote_ops(slug);
        let Some(idx) = ops.iter().position(|o| o.id == op_id) else { return };
        if ops[idx].status != RemoteOpStatus::Open {
            return;
        }
        if !approve {
            ops[idx].status = RemoteOpStatus::Dismissed;
            ops[idx].result = Some("Dismissed by user.".into());
            let _ = self.store.save_remote_ops(slug, &ops);
            self.emit(super::UiEvent::RemoteOps { slug: slug.to_owned(), ops });
            return;
        }
        if !self.pull_requests_on(slug) {
            self.toast("Pull requests are off for this project; enable Pull requests in Settings.");
            return;
        }
        let rec = ops[idx].clone();
        if let Some(blocker) = rec.blocker {
            self.toast(blocker);
            return;
        }
        let flight_key = (slug.to_owned(), rec.repo.clone());
        if self.remote_in_flight.contains(&flight_key) {
            self.toast(format!("Another remote operation is already running in {}.", rec.repo));
            return;
        }
        let Some(repo_meta) = self.projects.get(slug).and_then(|p| p.meta.repo(&rec.repo)).cloned() else {
            self.toast(format!("Repository `{}` no longer exists.", rec.repo));
            return;
        };
        if rec.op == RemoteOpKind::SyncBase && self.repo_merge_in_flight(&repo_meta.path) {
            self.toast(format!("Another merge or base operation is already running in {}.", repo_meta.name));
            return;
        }
        if matches!(rec.op, RemoteOpKind::Push | RemoteOpKind::MergePr | RemoteOpKind::Land)
            && !self.validate_remote_thread_gates(slug, &rec, &repo_meta)
        {
            return;
        }
        ops[idx].status = RemoteOpStatus::Running;
        let _ = self.store.save_remote_ops(slug, &ops);
        self.emit(super::UiEvent::RemoteOps { slug: slug.to_owned(), ops });
        self.remote_in_flight.insert(flight_key);
        self.begin_remote_op_flight(slug, &rec, &repo_meta);
        self.spawn_remote_op_worker(slug, rec, repo_meta.path);
    }

    fn apply_remote_ok_pr(
        &mut self,
        slug: &str,
        tid: &str,
        op_kind: RemoteOpKind,
        message: &str,
        merged_pr: Option<Box<crate::pr::PullRequest>>,
        opened_pr: Option<Box<crate::pr::PullRequest>>,
    ) {
        let back_to_review = Ev::TurnCompleted { status: crate::report::ReportStatus::Done, question: None, has_changes: true, has_decision: false };
        self.tr_note(slug, tid, message.to_owned());
        if let Some(pr) = merged_pr {
            let pr = *pr;
            let (pr_num, is_merged) = (pr.number, pr.state == PrState::Merged);
            if let Some(t) = self.thread_mut(slug, tid) {
                t.pr = Some(pr);
                if is_merged {
                    t.git.landed = true;
                    t.pr_notices.record_terminal(pr_num, crate::pr::PrTerminalNotice::Merged, true);
                }
            }
            self.save_thread(slug, tid);
            if is_merged {
                self.set_state(slug, tid, &Ev::MergeDone);
                if let Some(t) = self.thread_mut(slug, tid) {
                    if let crate::model::ThreadState::Resolved { why, .. } = &mut t.state {
                        *why = format!("Merged PR #{pr_num} on GitHub");
                    }
                    t.git.landed = true;
                }
                self.save_thread(slug, tid);
                self.settle_remote_ops_for_thread(slug, tid, &format!("Merged PR #{pr_num} on GitHub."));
                self.emit_threads(slug);
            } else {
                self.toast(message.to_owned());
                self.set_state(slug, tid, &back_to_review);
            }
            self.load_review(slug, tid);
        } else if let Some(pr) = opened_pr {
            let pr = *pr;
            let (num, url) = (pr.number, pr.url.clone());
            if let Some(t) = self.thread_mut(slug, tid) {
                t.pr = Some(pr);
                t.autopilot_state.last_pushed_head = t.git.head.clone();
            }
            self.save_thread(slug, tid);
            self.emit_threads(slug);
            self.emit_pr_progress(slug, tid, PrProgress::Done { number: num, url, opened: true });
            self.load_review(slug, tid);
        } else if op_kind == RemoteOpKind::Push {
            self.refresh_pr(slug, tid);
        }
    }

    fn end_remote_op_flight(&mut self, slug: &str, repo: &str, op_kind: RemoteOpKind, tid_opt: Option<&str>, sign_and_ready: bool) {
        self.remote_in_flight.remove(&(slug.to_owned(), repo.to_owned()));
        if matches!(op_kind, RemoteOpKind::MergePr | RemoteOpKind::Land)
            && let Some(tid) = tid_opt
        {
            self.end_merge_flight(slug, tid);
            self.emit_pr_progress(slug, tid, PrProgress::Idle);
        } else if op_kind == RemoteOpKind::Push
            && let Some(tid) = tid_opt
        {
            self.pr_in_flight.remove(&(slug.to_owned(), tid.to_owned()));
            if sign_and_ready {
                self.emit_pr_progress(slug, tid, PrProgress::Idle);
            }
        } else if op_kind == RemoteOpKind::SyncBase {
            self.end_merge_flight(slug, &format!("__sync_base__:{repo}"));
        }
    }

    fn finish_remote_op(
        &self,
        slug: &str,
        mut ops: Vec<RemoteOpRecord>,
        op_id: &str,
        status: RemoteOpStatus,
        result: String,
    ) {
        if let Some(op) = ops.iter_mut().find(|o| o.id == op_id) {
            op.status = status;
            op.result = Some(result);
        }
        let _ = self.store.save_remote_ops(slug, &ops);
        self.emit(super::UiEvent::RemoteOps { slug: slug.to_owned(), ops });
    }

    pub(crate) fn on_remote_done(&mut self, slug: &str, op_id: &str, outcome: RemoteExecOutcome) {
        let mut ops = self.store.remote_ops(slug);
        let Some(idx) = ops.iter().position(|o| o.id == op_id) else { return };
        let (repo, op_kind, tid_opt, sign_and_ready) = (ops[idx].repo.clone(), ops[idx].op, ops[idx].thread.clone(), ops[idx].sign_and_ready);
        self.end_remote_op_flight(slug, &repo, op_kind, tid_opt.as_deref(), sign_and_ready);

        let active = self.projects.get(slug).is_some_and(|p| p.meta.status == ProjectStatus::Active);
        let back_to_review = Ev::TurnCompleted { status: crate::report::ReportStatus::Done, question: None, has_changes: true, has_decision: false };
        match outcome {
            RemoteExecOutcome::Ok { message, merged_pr, opened_pr, resigned } => {
                if let (Some(tid), Some((old_head, signed_head))) = (tid_opt.as_deref(), resigned.as_ref()) {
                    self.reanchor_signed_head(slug, tid, old_head, signed_head);
                }
                let pr_not_merged = merged_pr.as_ref().is_some_and(|p| p.state != PrState::Merged);
                if let Some(tid) = &tid_opt {
                    self.apply_remote_ok_pr(slug, tid, op_kind, &message, merged_pr, opened_pr);
                    ops = self.store.remote_ops(slug);
                }
                let status = if pr_not_merged { RemoteOpStatus::Failed } else { RemoteOpStatus::Done };
                self.finish_remote_op(slug, ops, op_id, status, message.clone());
                self.emit_base_ahead(slug);
                if active && !pr_not_merged {
                    match op_kind {
                        RemoteOpKind::Push => self.enqueue(slug, Event::RemoteOpDone { op: op_kind.as_str().to_owned(), thread: tid_opt, detail: message }, None, 0, 0),
                        RemoteOpKind::SyncBase => {
                            if let Some(p) = self.projects.get_mut(slug) { crate::checkin::push_quiet_note(&mut p.checkin.quiet, format!("__sync_base_{repo}__"), format!("Remote sync_base ({repo}): {message}")); }
                            self.save_checkin(slug);
                        }
                        RemoteOpKind::Land | RemoteOpKind::MergePr => {}
                    }
                }
            }
            RemoteExecOutcome::Stale(reason) => {
                self.finish_remote_op(slug, ops, op_id, RemoteOpStatus::Stale, reason.clone());
                self.toast(reason);
                if matches!(op_kind, RemoteOpKind::MergePr | RemoteOpKind::Land)
                    && let Some(tid) = &tid_opt
                {
                    self.set_state(slug, tid, &back_to_review);
                }
            }
            RemoteExecOutcome::Failed { reason, resigned } => {
                if let (Some(tid), Some((old_head, signed_head))) = (tid_opt.as_deref(), resigned.as_ref()) {
                    self.reanchor_signed_head(slug, tid, old_head, signed_head);
                }
                self.finish_remote_op(slug, ops, op_id, RemoteOpStatus::Failed, reason.clone());
                self.toast(reason.clone());
                if let Some(tid) = &tid_opt {
                    self.tr_note(slug, tid, format!("{} failed: {reason}", op_kind.as_str()));
                    if matches!(op_kind, RemoteOpKind::MergePr | RemoteOpKind::Land) {
                        self.set_state(slug, tid, &back_to_review);
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreviewSource {
    Coordinator,
    InPlace,
}

struct WorkerCtx<'a> {
    repo_path: &'a std::path::Path,
    worktree_path: &'a std::path::Path,
    gh_bin: Option<&'a std::path::Path>,
    now: i64,
    poll_delays: &'a [std::time::Duration],
    tx: &'a std::sync::mpsc::Sender<HubMsg>,
    slug: &'a str,
    pr_title: &'a str,
    pr_body: &'a str,
    current_base_oid: Option<&'a str>,
}

/// Result of off-thread execution of an approved [`RemoteOpRecord`].
#[derive(Debug)]
pub enum RemoteExecOutcome {
    Ok {
        message: String,
        merged_pr: Option<Box<crate::pr::PullRequest>>,
        opened_pr: Option<Box<crate::pr::PullRequest>>,
        resigned: Option<(String, String)>,
    },
    Stale(String),
    Failed { reason: String, resigned: Option<(String, String)> },
}

fn run_remote_sign_and_push(rec: &RemoteOpRecord, ctx: &WorkerCtx<'_>) -> RemoteExecOutcome {
    let Some(branch) = rec.branch.as_deref() else {
        return RemoteExecOutcome::Failed { reason: "Missing branch name.".into(), resigned: None };
    };
    let tid = rec.thread.clone().unwrap_or_default();
    let spec = crate::pr::SignPushSpec {
        worktree: ctx.worktree_path,
        branch,
        base: &rec.base,
        title: ctx.pr_title,
        body: ctx.pr_body,
        now: ctx.now,
        gh_bin: ctx.gh_bin,
        expected_head: rec.head.as_deref(),
        expected_remote_oid: rec.pr.as_ref().and_then(|p| p.head_oid.as_deref()),
        current_base_oid: ctx.current_base_oid,
        sign_timeout: DEFAULT_SIGN_TIMEOUT,
    };
    let s = ctx.slug.to_owned();
    let tx = ctx.tx;
    match crate::pr::sign_and_push_pr(&spec, |progress| {
        let _ = tx.send(HubMsg::PrProgress { slug: s.clone(), tid: tid.clone(), progress });
    }) {
        Ok(out) => RemoteExecOutcome::Ok {
            message: format!("Signed & pushed PR #{} (ready for review): {}", out.pr.number, out.pr.url),
            merged_pr: None,
            opened_pr: Some(Box::new(out.pr)),
            resigned: out.resigned,
        },
        Err(e) => RemoteExecOutcome::Failed { reason: e.message, resigned: e.resigned },
    }
}

fn run_remote_merge_or_land(rec: &RemoteOpRecord, ctx: &WorkerCtx<'_>) -> RemoteExecOutcome {
    let Some(pr_preview) = rec.pr.as_ref().filter(|p| p.state == PrState::Open) else {
        return RemoteExecOutcome::Failed { reason: "No open pull request to merge.".into(), resigned: None };
    };
    if rec.op == RemoteOpKind::Land
        && rec.relation != Some(PushRelation::UpToDate)
        && let Err(e) = crate::remote::execute_push(rec, ctx.worktree_path, DEFAULT_REMOTE_TIMEOUT)
    {
        return RemoteExecOutcome::Failed { reason: format!("{e:#}"), resigned: None };
    }
    let Some(branch) = rec.branch.as_deref() else {
        return RemoteExecOutcome::Failed { reason: "Missing branch name.".into(), resigned: None };
    };
    let tid = rec.thread.clone().unwrap_or_default();
    let spec = MergeSpec {
        worktree: ctx.worktree_path,
        repo: ctx.repo_path,
        branch,
        base: &rec.base,
        url: &pr_preview.url,
        now: ctx.now,
        gh_bin: ctx.gh_bin,
        head_oid: rec.head.as_deref(),
        pr_head: pr_preview.head_oid.as_deref(),
        sign_timeout: DEFAULT_SIGN_TIMEOUT,
        poll_delays: ctx.poll_delays,
        push_rebased: false,
    };
    let s = ctx.slug.to_owned();
    let tx = ctx.tx;
    let res = crate::pr::merge_remote_with_progress(
        &spec,
        |progress| {
            let _ = tx.send(HubMsg::PrProgress { slug: s.clone(), tid: tid.clone(), progress });
        },
        |number| {
            let _ = tx.send(HubMsg::PrWaiting { slug: s.clone(), tid: tid.clone(), number });
        },
    );
    match res {
        Ok(rm) => {
            let msg = if rm.pr.state == PrState::Merged {
                format_merged_pr_status(rm.pr.number, &rec.base, &rm.local)
            } else {
                format!("Pull request #{} was not merged yet (still {}).", rm.pr.number, rm.pr.label())
            };
            RemoteExecOutcome::Ok { message: msg, merged_pr: Some(Box::new(rm.pr)), opened_pr: None, resigned: rm.resigned }
        }
        Err(e) => RemoteExecOutcome::Failed { reason: e.message, resigned: e.resigned },
    }
}

fn run_remote_op_worker(rec: &RemoteOpRecord, ctx: &WorkerCtx<'_>) -> RemoteExecOutcome {
    let target_dir = if rec.op == RemoteOpKind::SyncBase { ctx.repo_path } else { ctx.worktree_path };
    if let Err(e) = crate::remote::verify_pins(rec, target_dir) {
        return RemoteExecOutcome::Stale(format!("{e:#}"));
    }
    match rec.op {
        RemoteOpKind::Push if rec.sign_and_ready => run_remote_sign_and_push(rec, ctx),
        RemoteOpKind::Push => match crate::remote::execute_push(rec, ctx.worktree_path, DEFAULT_REMOTE_TIMEOUT) {
            Ok(msg) => RemoteExecOutcome::Ok { message: msg, merged_pr: None, opened_pr: None, resigned: None },
            Err(e) => RemoteExecOutcome::Failed { reason: format!("{e:#}"), resigned: None },
        },
        RemoteOpKind::SyncBase => match crate::remote::execute_sync_base(rec, ctx.repo_path, DEFAULT_REMOTE_TIMEOUT) {
            Ok(msg) => RemoteExecOutcome::Ok { message: msg, merged_pr: None, opened_pr: None, resigned: None },
            Err(e) => RemoteExecOutcome::Failed { reason: format!("{e:#}"), resigned: None },
        },
        RemoteOpKind::MergePr | RemoteOpKind::Land => run_remote_merge_or_land(rec, ctx),
    }
}

fn format_merged_pr_status(number: u64, base: &str, local: &std::result::Result<(), String>) -> String {
    let base_note = match local {
        Ok(()) => format!("; local {base} updated."),
        Err(why) => {
            let why = why.trim_end();
            let end = if why.ends_with(['.', '!', '?']) { "" } else { "." };
            format!("; local {base} not updated: {why}{end}")
        }
    };
    format!("Merged PR #{number}{base_note}")
}

#[cfg(test)]
mod tests {
    use super::format_merged_pr_status;

    #[test]
    fn merged_pr_status_avoids_double_period_when_reason_ends_with_period() {
        assert_eq!(format_merged_pr_status(428, "main", &Ok(())), "Merged PR #428; local main updated.");
        assert_eq!(
            format_merged_pr_status(428, "main", &Err("The repository has uncommitted changes. Loom did not update your local main.".into())),
            "Merged PR #428; local main not updated: The repository has uncommitted changes. Loom did not update your local main."
        );
        assert_eq!(
            format_merged_pr_status(428, "main", &Err("git fetch origin main failed: timed out".into())),
            "Merged PR #428; local main not updated: git fetch origin main failed: timed out."
        );
    }
}
