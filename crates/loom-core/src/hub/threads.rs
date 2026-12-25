//! Worker threads: creation, worktrees, sessions, delivery, the event stream and the report loop.

use super::*;
use crate::report::{self, ReportStatus};
use crate::scope::ScopeReach;
use crate::thread_fsm::{self, Ev};
use loom_engine::{Effort, EndReason, Sent, SessionSpec, SessionStart};

/// How many thread-to-thread hops a chain of messages may take before the user or the
/// coordinator speaks: A→B→A→B… stops at this depth.
pub(crate) const MAX_PEER_HOPS: u8 = 6;

/// Toast shown when the user tries to start a thread or suggestion while Release freeze is enabled.
pub(crate) const RELEASE_FREEZE_TOAST: &str = "New threads are paused for release freeze. Turn off Release freeze in Project Settings to start work.";

impl Hub {
    /// May this thread take a worker slot now? The project's cap under the app-wide hard ceiling
    /// ([`may_start`]). A thread that waits on an answer already holds its slot, so it is not
    /// counted against itself.
    pub(crate) fn has_slot_for(&self, slug: &str, tid: &str) -> bool {
        let cap = self.eff_of(slug).map(|e| e.parallel_cap()).unwrap_or(1);
        let total: usize = self.projects.iter().map(|(s, p)| slots_taken(p, (s == slug).then_some(tid))).sum();
        let in_project = self.projects.get(slug).map(|p| slots_taken(p, Some(tid))).unwrap_or(0);
        may_start(total, in_project, cap)
    }
    /// Does this thread keep a worker slot while it waits for the user to answer its question?
    pub(crate) fn awaits_answer(&self, slug: &str, tid: &str) -> bool {
        self.projects.get(slug).is_some_and(|p| holds_answer_slot(p, tid))
    }

    pub(crate) fn save_thread(&self, slug: &str, tid: &str) {
        if let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid))
            && let Err(e) = self.store.save_thread(slug, t) {
                self.toast(format!("Could not save thread \"{}\": {e}", t.title));
            }
    }

    pub(crate) fn thread_mut(&mut self, slug: &str, tid: &str) -> Option<&mut ThreadMeta> {
        self.projects.get_mut(slug)?.threads.get_mut(tid)
    }

    /// Step the FSM, persist, and tell the UI.
    pub(crate) fn set_state(&mut self, slug: &str, tid: &str, ev: &Ev) {
        let now = self.now();
        let held = self.awaits_answer(slug, tid);
        let Some(t) = self.thread_mut(slug, tid) else { return };
        let before = t.state.kind();
        let state = thread_fsm::step(&t.state, ev, now);
        let kind = state.kind();
        // A failure that Loom retries by itself is not news yet.
        let auto_retry = state.retry().is_some();
        if matches!(ev, Ev::TurnInterrupted | Ev::Lost(_)) {
            t.coord_pending = false;
            t.user_driven = false;
        }
        t.state = state;
        // Merged here or seen merged: say so now, before the next git read, so the links that
        // wait on it clear as landed and not as closed without landing.
        if matches!(ev, Ev::MergeDone | Ev::Landed) {
            t.git.landed = true;
        }
        t.updated = now;
        let (title, reason, is_scheduled) = (t.title.clone(), t.reason().into_owned(), t.is_scheduled());
        let park = t.state.park().cloned();
        // A question for the user keeps the worker slot; any other state gives it up.
        let asked = kind == StateKind::WaitingOnYou && (held || matches!(ev, Ev::TurnCompleted { status: ReportStatus::NeedsInput, .. }));
        if asked {
            if let Some(rt) = self.rt(slug, tid) {
                rt.awaiting_answer = true;
            }
        } else if let Some(rt) = self.projects.get_mut(slug).and_then(|p| p.rt.get_mut(tid)) {
            rt.awaiting_answer = false;
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        if kind == StateKind::Failed || before == StateKind::Failed {
            self.recompute_diagnostics(slug);
        }
        if matches!(ev, Ev::TurnCompleted { .. } | Ev::MergeDone | Ev::Landed | Ev::Resolve(_)) {
            self.refresh_land_queue(slug);
        }
        let changed = kind != before;
        // A thread that landed (or closed) clears the links that waited on it.
        if matches!(ev, Ev::MergeDone | Ev::Landed) {
            self.record_idea_landed(slug, tid);
        }
        if changed && kind == StateKind::Resolved {
            self.settle_links(slug);
            self.on_thread_closed_for_routing(slug);
        }
        if changed && is_scheduled && matches!(kind, StateKind::Resolved | StateKind::Stopped) && !self.is_sleep_paused(slug, tid) {
            self.clear_schedule_active_tid(slug, tid);
        } else if changed && is_scheduled && kind == StateKind::Failed && !auto_retry {
            self.on_scheduled_turn_settled(slug, tid, super::schedule::ScheduledTurnEnd::Failed { error: reason.clone() });
        }
        // Leaving the question (stopped, resolved, idled by the coordinator) frees the slot for
        // queued work. A thread that resumes holds the slot through its live turn instead.
        if held && !self.awaits_answer(slug, tid) && !self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.holds_slot()) {
            self.start_queued();
        }
        if changed {
            self.emit_state_transition_alerts(slug, kind, title, reason, park, auto_retry, is_scheduled, now);
        }
    }

    #[expect(clippy::too_many_arguments, reason = "state transition alert facts extracted from set_state")]
    #[expect(clippy::fn_params_excessive_bools, reason = "distinct orthogonal flags from set_state")]
    fn emit_state_transition_alerts(&self, slug: &str, kind: StateKind, title: String, reason: String, park: Option<LimitPark>, auto_retry: bool, is_scheduled: bool, now: i64) {
        if kind == StateKind::WaitingOnYou {
            let (nk, body) = match park {
                Some(park) => (NotifyKind::Parked, park_notice(&park)),
                None => (NotifyKind::NeedsInput, reason),
            };
            if !(is_scheduled && self.in_schedule_quiet_hours(slug, now)) {
                self.emit(UiEvent::Notify { slug: slug.to_owned(), kind: nk, title, body });
            }
            self.emit(UiEvent::Attention { slug: slug.to_owned() });
        } else if kind == StateKind::Failed && !auto_retry {
            if !(is_scheduled && self.in_schedule_quiet_hours(slug, now)) {
                self.emit(UiEvent::Notify { slug: slug.to_owned(), kind: NotifyKind::ThreadError, title, body: reason });
            }
            self.emit(UiEvent::Attention { slug: slug.to_owned() });
        } else if kind == StateKind::ReadyForReview {
            self.emit(UiEvent::Attention { slug: slug.to_owned() });
        }
    }

    // ---- transcript -------------------------------------------------------------------------

    pub(crate) fn rt(&mut self, slug: &str, tid: &str) -> Option<&mut ThreadRt> {
        let rt = self.projects.get_mut(slug)?.rt.entry(tid.to_owned()).or_default();
        if !rt.is_loaded() {
            let folded;
            (rt.items, folded) = self.store.transcript_folded(slug, tid);
            rt.load_state = TranscriptLoad::Loaded;
            if folded {
                // A crash mid-turn left replaced rows: leave the file as every Loom reads it.
                rt.file.superseding = u64::from(self.store.write_rows(&self.store.transcript_path(slug, tid), &rt.items).is_err());
            }
        }
        Some(rt)
    }

    /// Append a transcript item: disk first, then the UI.
    pub(crate) fn tr_push(&mut self, slug: &str, tid: &str, body: Item) -> u64 {
        let now = self.now();
        let path = self.store.transcript_path(slug, tid);
        let Some(rt) = self.rt(slug, tid) else { return 0 };
        let n = rt.items.iter().map(|i| i.n).max().map_or(1, |n| n + 1);
        let item = TranscriptItem { n, ts: now, body };
        rt.items.push(item.clone());
        let mut saved = self.store.append_jsonl(&path, &item);
        if saved.is_ok() && matches!(item.body, Item::User { .. }) {
            // The user's own words outlive a power loss.
            saved = self.store.sync_appended(&path);
        }
        if saved.is_err() && let Some(rt) = self.rt(slug, tid) {
            rt.file.unsaved = true;
        }
        self.emit(UiEvent::TranscriptItem { slug: slug.to_owned(), tid: tid.to_owned(), item });
        n
    }

    /// Append a note from Loom to a thread's transcript.
    pub(crate) fn tr_note(&mut self, slug: &str, tid: &str, text: impl Into<String>) -> u64 {
        self.tr_push(slug, tid, Item::System { text: text.into(), mark: None })
    }

    /// Append a user message with its delivery.
    pub(crate) fn tr_user(&mut self, slug: &str, tid: &str, text: impl Into<String>, status: Delivery) -> u64 {
        self.tr_push(slug, tid, Item::User { text: text.into(), status, steer: None })
    }

    /// Update the newest item matching `pick` and rewrite the transcript atomically.
    pub(crate) fn tr_update(&mut self, slug: &str, tid: &str, pick: impl Fn(&TranscriptItem) -> bool, f: impl FnOnce(&mut Item)) {
        self.tr_edit(slug, tid, Persist::Whole, |items| newest(items, pick, f));
    }

    /// Write the whole transcript as it is in memory, one row a line. Returns whether it did.
    pub(crate) fn save_transcript(&mut self, slug: &str, tid: &str) -> bool {
        let store = self.store.clone();
        let Some(rt) = self.rt(slug, tid) else { return false };
        let saved = store.write_rows_sized(&store.transcript_path(slug, tid), &rt.items);
        rt.file.unsaved = saved.is_err();
        if let Ok(len) = saved {
            (rt.file.whole_len, rt.file.superseding) = (len, 0);
        }
        !rt.file.unsaved
    }

    /// A turn is over: write the transcript whole if replaced rows (or a failed write) are left in
    /// the file. Outside a turn the file always holds each row once, as every Loom reads it.
    pub(crate) fn settle_transcript(&mut self, slug: &str, tid: &str) {
        let Some(unsaved) = self.projects.get(slug).and_then(|p| p.rt.get(tid)).filter(|rt| rt.is_loaded() && (rt.file.unsaved || rt.file.superseding > 0)).map(|rt| rt.file.unsaved) else { return };
        if !self.save_transcript(slug, tid)
            && let Some(rt) = self.rt(slug, tid)
        {
            // The replaced rows still read right; only a failed append is missing from the file.
            rt.file.unsaved = unsaved;
        }
    }

    /// Append the rows `changed` in the running turn as replacements instead of writing the whole
    /// file. The sync covers every row appended before them too, as a whole write would. False when
    /// the file has to be written whole.
    fn append_changed(&mut self, slug: &str, tid: &str, changed: &[TranscriptItem]) -> bool {
        if !self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.in_turn) {
            return false;
        }
        let store = self.store.clone();
        let path = store.transcript_path(slug, tid);
        let Some(rt) = self.rt(slug, tid) else { return false };
        if rt.file.unsaved || rt.file.superseding > rt.file.whole_len.max(MAX_SUPERSEDING) {
            return false;
        }
        for item in changed {
            // A replacement names its row by `n`, so that must name one row only.
            if rt.items.iter().filter(|i| i.n == item.n).count() != 1 {
                return false;
            }
            let Ok(len) = store.append_superseding(&path, item) else { return false };
            rt.file.superseding += len;
        }
        store.sync_appended(&path).is_ok()
    }

    /// Edit the transcript with `edit`, which returns the items it changed: save them as `persist`
    /// says, and show each one.
    fn tr_edit(&mut self, slug: &str, tid: &str, persist: Persist, edit: impl FnOnce(&mut [TranscriptItem]) -> Vec<TranscriptItem>) {
        let Some(rt) = self.rt(slug, tid) else { return };
        let changed = edit(&mut rt.items);
        if changed.is_empty() {
            return;
        }
        let saved = match persist {
            Persist::No => true,
            Persist::Whole => false,
            Persist::Append => self.append_changed(slug, tid, &changed),
        };
        if !saved {
            self.save_transcript(slug, tid);
        }
        for item in changed {
            self.emit(UiEvent::TranscriptItem { slug: slug.to_owned(), tid: tid.to_owned(), item });
        }
    }

    /// Set the delivery of user message `n`.
    pub(crate) fn set_delivery(&mut self, slug: &str, tid: &str, n: u64, to: Delivery) {
        self.tr_update(slug, tid, |i| i.n == n, |b| {
            if let Item::User { status, .. } = b {
                *status = to;
            }
        });
    }

    /// Update the newest item matching `pick` in memory and notify the UI without rewriting
    /// `transcript.jsonl` (used for live streaming command output; `ToolFinished` persists it).
    pub(crate) fn tr_update_live(&mut self, slug: &str, tid: &str, pick: impl Fn(&TranscriptItem) -> bool, f: impl FnOnce(&mut Item)) {
        self.tr_edit(slug, tid, Persist::No, |items| newest(items, pick, f));
    }

    pub(crate) fn open_thread(&mut self, slug: &str, tid: &str) {
        self.sync_thread_head(slug, tid);
        let Some(rt) = self.rt(slug, tid) else { return };
        let items = rt.items.clone();
        self.emit(UiEvent::Transcript { slug: slug.to_owned(), tid: tid.to_owned(), items });
        let text = self.projects.get(slug).and_then(|p| p.live.get(tid)).map(|l| l.stream.text.clone()).unwrap_or_default();
        self.emit(UiEvent::ThreadStream { slug: slug.to_owned(), tid: tid.to_owned(), text });
        self.emit_checkpoints(slug, tid);
        self.emit_comments(slug, tid);
        if self.projects.get(slug).is_some_and(|p| crate::coordinator::prompt::prompt_snapshots_enabled(&p.meta)) {
            let path = self.store.thread_dir(slug, tid).join("snapshots/latest.json");
            let snapshot = self.store.read_json::<crate::coordinator::prompt::PromptSnapshot>(&path).ok();
            self.emit(UiEvent::PromptSnapshot { slug: slug.to_owned(), tid: tid.to_owned(), snapshot });
        }
    }

    // ---- creation ---------------------------------------------------------------------------

    /// Non-blocking preflight readiness check matching `loomctl doctor` using cached `self.probes`
    /// (never spawns subprocesses on the Hub actor loop). Checks CLI availability and usability in
    /// `create_thread` (before allocating a thread or burning daily fuse) and again in
    /// `ensure_session` alongside `provider_for`.
    pub(crate) fn preflight_thread_start(&self, _slug: &str, provider_id: &str) -> Result<(), String> {
        if !self.probe_state.ready {
            return Ok(());
        }
        if !self.providers.contains_key(provider_id) {
            return Err(format!("Setup incomplete; nothing has run yet: the `{provider_id}` CLI is not available."));
        }
        if let Some(probe) = self.probes.iter().find(|p| p.provider == provider_id)
            && !probe.usable()
        {
            let problems = if probe.problems.is_empty() {
                format!("the `{provider_id}` CLI is not ready")
            } else {
                probe.problems.join("; ")
            };
            return Err(format!("Setup incomplete; nothing has run yet: {problems}"));
        }
        Ok(())
    }

    /// Create a thread (validated), persist it, show its card, and queue its first prompt.
    pub(crate) fn start_thread(&mut self, slug: &str, new: NewThread) -> Option<String> {
        let tid = self.create_thread(slug, new)?;
        self.start_queued();
        Some(tid)
    }

    /// [`Hub::start_thread`] without giving out worker slots: the caller finishes setting the
    /// thread up and then calls `start_queued`.
    fn resolve_create_thread_repo(
        &mut self,
        slug: &str,
        repo: Option<&str>,
        base: Option<&str>,
        kind: Option<ThreadKind>,
    ) -> Result<Option<Repo>, ()> {
        let p = self.projects.get(slug).ok_or(())?;
        let repo_meta = match repo.map(str::trim).filter(|r| !r.is_empty()) {
            Some(name) => match p.meta.repo(name).cloned() {
                Some(r) => Some(r),
                None => {
                    let known = p.meta.repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
                    self.note(slug, format!("A thread was not started: `{name}` is not one of this project's repositories ({known})."));
                    return Err(());
                }
            },
            None if kind == Some(ThreadKind::Code) => match p.meta.repos.as_slice() {
                [only] => Some(only.clone()),
                [] => None,
                many => {
                    let known = many.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
                    self.note(slug, format!("A code thread was not started: name which repository to use ({known})."));
                    return Err(());
                }
            },
            None => None,
        };
        if let (Some(r), Some(b)) = (&repo_meta, base.map(str::trim).filter(|b| !b.is_empty()))
            && !crate::git::is_local_branch(std::path::Path::new(&r.path), b)
        {
            self.note(slug, format!("A thread was not started: `{}` is not a local branch of `{}`.", clip(b, 60), r.name));
            return Err(());
        }
        Ok(repo_meta)
    }

    fn alloc_thread_id_with_fuse(&mut self, slug: &str, now: i64, verb: &str) -> Option<String> {
        let p = self.projects.get_mut(slug)?;
        let day = now.div_euclid(86_400);
        if p.meta.fuse_day != day {
            p.meta.fuse_day = day;
            p.meta.fuse_count = 0;
        }
        if p.meta.fuse_count >= DAILY_THREAD_FUSE {
            let msg = format!("A thread was not {verb}: this project already started {DAILY_THREAD_FUSE} threads today.");
            if verb == "forked" {
                self.toast(msg);
            } else {
                self.note(slug, msg);
            }
            return None;
        }
        p.meta.fuse_count += 1;
        let tid = format!("t-{:04}", p.meta.next_thread);
        p.meta.next_thread += 1;
        Some(tid)
    }

    fn enqueue_initial_prompt(&mut self, slug: &str, tid: &str, title: String, prompt: &str) {
        self.conv_push(slug, ConvBody::ThreadCard { text: title, thread: tid.to_owned(), asked: prompt.to_owned() });
        let n = self.tr_user(slug, tid, prompt, Delivery::Pending);
        if let Some(rt) = self.rt(slug, tid) {
            rt.outbox.push_back((n, prompt.to_owned()));
        }
        self.set_state(slug, tid, &Ev::Enqueued);
    }

    pub(crate) fn create_thread(&mut self, slug: &str, new: NewThread) -> Option<String> {
        let NewThread { title, prompt, origin, repo, base, kind, provider, model, effort, seed, routed_by } = new;
        let now = self.now();
        if self.projects.get(slug)?.meta.freeze_new_threads {
            self.toast(RELEASE_FREEZE_TOAST);
            return None;
        }
        if prompt.trim().is_empty() {
            self.note(slug, "A thread was not started: it had no prompt.");
            return None;
        }
        let repo_meta = self.resolve_create_thread_repo(slug, repo, base, kind).ok()?;
        let defaults = self.cfg.project_defaults();
        let threads_choice = self.projects.get(slug)?.meta.effective(&defaults).threads;
        let provider_id = match provider.map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) if self.providers.contains_key(p) => p.to_owned(),
            _ => crate::model::valid_provider(&threads_choice.provider),
        };
        if let Err(why) = self.preflight_thread_start(slug, &provider_id) {
            self.note(slug, why.clone());
            self.toast(why);
            return None;
        }
        let worktree_root = self.store.project_worktree_root(&self.cfg, &self.projects.get(slug)?.meta);
        let tid = self.alloc_thread_id_with_fuse(slug, now, "started")?;
        let title = clip(title.trim().lines().next().unwrap_or("Untitled"), 80);
        let name = format!("{tid}-{}", crate::model::slugify_words(&title, 28));
        let dir = self.store.thread_dir(slug, &tid);
        let (workspace, cwd) = match &repo_meta {
            Some(r) if r.use_worktree => (
                Workspace::Worktree { repo: r.name.clone(), branch: format!("loom/{slug}/{name}"), base: base.map(str::to_owned).filter(|b| !b.is_empty()).unwrap_or_else(|| r.base.clone()), base_oid: None },
                worktree_root.join(slug).join(&r.name).join(&name),
            ),
            Some(r) => (Workspace::InRepo { repo: r.name.clone(), base: r.base.clone() }, PathBuf::from(&r.path)),
            None => (Workspace::Research, dir.join("work")),
        };
        let (default_model, default_effort) = if provider_id == threads_choice.provider { (threads_choice.model, threads_choice.effort) } else { (String::new(), String::new()) };
        let (resolved_model, resolved_effort) = resolve_thread_model_effort(self.probes.iter().find(|pr| pr.provider == provider_id), model, effort, &default_model, &default_effort);
        let routed_by = routed_by.unwrap_or_else(|| default_routed_by(origin.clone(), model.is_some() || effort.is_some()));
        let initial_route = Some(InitialRoute { provider: provider_id.clone(), model: resolved_model.clone(), effort: resolved_effort.clone(), routed_by });
        let idea_lineage = (origin == ThreadOrigin::User).then(|| self.take_shown_idea_lineage(slug, &title)).flatten();
        let meta = ThreadMeta {
            provider: provider_id, native_session_id: uuid::Uuid::new_v4().to_string(), model: resolved_model, effort: resolved_effort,
            routed_by, initial_route, idea_lineage: idea_lineage.clone(), workspace, cwd: cwd.to_string_lossy().into_owned(),
            prepared: repo_meta.as_ref().is_some_and(|r| !r.use_worktree), ..ThreadMeta::new(tid.clone(), title.clone(), origin, now)
        };
        let _ = self.store.fs().create_dir_all(&dir.join("reports"));
        let _ = self.store.write_atomic(&dir.join("prompt.md"), prompt.as_bytes());
        self.projects.get_mut(slug)?.threads.insert(tid.clone(), meta);
        self.save_project(slug);
        if repo_meta.is_some() { self.ensure_port_slot(slug, &tid); }
        self.save_thread(slug, &tid);
        if let Some(lineage) = &idea_lineage {
            self.record_idea_launched(slug, &tid, &title, lineage);
        }
        self.link_stacked_base(slug, &tid);
        if let Some(packet) = seed { self.write_seed(slug, &tid, packet); }
        self.enqueue_initial_prompt(slug, &tid, title.clone(), prompt.trim());
        self.prune_loose_threads_for_thread(slug, &tid, &title);
        Some(tid)
    }

    fn validate_fork_source(&mut self, slug: &str, tid: &str) -> Option<ForkSource> {
        let p = self.projects.get(slug)?;
        if p.meta.status != ProjectStatus::Active {
            self.accepting(slug);
            return None;
        }
        if p.meta.freeze_new_threads {
            self.toast(RELEASE_FREEZE_TOAST);
            return None;
        }
        let Some(src) = p.threads.get(tid).cloned() else {
            self.toast(format!("Thread {tid} not found."));
            return None;
        };
        if self.is_landing(slug, tid) {
            self.toast("Cannot fork while this thread is being merged.");
            return None;
        }
        if src.read_only() {
            self.toast("Cannot fork a read-only thread. Use Continue as new thread.");
            return None;
        }
        let Workspace::Worktree { repo, branch: src_branch, base: src_base, base_oid: src_base_oid } = &src.workspace else {
            self.toast("Only worktree threads can be forked into a new worktree.");
            return None;
        };
        let Some(repo_meta) = p.meta.repo(repo).cloned() else {
            self.toast(format!("Repository `{repo}` is no longer configured in this project."));
            return None;
        };
        let worktree_root = self.store.project_worktree_root(&self.cfg, &p.meta);
        let (src_cwd, repo_path) = (PathBuf::from(&src.cwd), PathBuf::from(&repo_meta.path));
        let head_oid = if src_cwd.exists() {
            crate::git::resolve_head_oid(&src_cwd)
        } else {
            crate::git::resolve_oid(&repo_path, &format!("refs/heads/{src_branch}"))
        };
        let Ok(head_oid) = head_oid else {
            self.toast("Could not fork: committed HEAD could not be resolved for this thread.");
            return None;
        };
        let src_working = src.state.kind() == StateKind::Working || p.live.get(tid).is_some_and(|l| l.in_turn);
        let src_dirty = src.git.dirty || (src_cwd.exists() && crate::git::git_ok(&src_cwd, &["status", "--porcelain"]).is_ok_and(|s| !s.trim().is_empty()));
        let base_oid = src_base_oid
            .clone()
            .or_else(|| crate::git::merge_base(&repo_path, &head_oid, src_base))
            .or_else(|| crate::git::resolve_oid(&repo_path, &format!("refs/heads/{src_base}")).ok());
        let src_base = src_base.clone();
        Some(ForkSource { src, src_base, repo_meta, worktree_root, head_oid, base_oid, src_working_or_dirty: src_working || src_dirty })
    }

    fn seed_forked_thread(&mut self, slug: &str, src_tid: &str, new_tid: &str, src: &ThreadMeta, provider_id: &str) {
        let src_items: Vec<TranscriptItem> = self
            .projects
            .get(slug)
            .and_then(|p| p.rt.get(src_tid))
            .filter(|rt| rt.is_loaded())
            .map(|rt| rt.items.clone())
            .unwrap_or_else(|| self.store.transcript(slug, src_tid));
        let summary = crate::handoff::mechanical_summary(&src_items, &src.last_report);
        let instructions = self.store.instructions(slug);
        let packet = crate::handoff::packet(&crate::handoff::PacketParts {
            from: &src.provider,
            to: provider_id,
            title: &src.title,
            instructions: &instructions,
            summary: &summary,
            generated: false,
            items: &src_items,
        });
        self.write_seed(slug, new_tid, &packet);
        for c in self.checks_of(slug, src_tid) {
            self.add_check(slug, new_tid, &c.text);
        }
    }

    pub(crate) fn fork_thread(&mut self, slug: &str, tid: &str, prompt: Option<&str>) -> Option<String> {
        let now = self.now();
        let fs = self.validate_fork_source(slug, tid)?;
        let new_tid = self.alloc_thread_id_with_fuse(slug, now, "forked")?;
        let base_title = fs.src.title.trim_end_matches(" (fork)").trim();
        let title = clip(&format!("{base_title} (fork)"), 80);
        let name = format!("{new_tid}-{}", crate::model::slugify_words(&title, 28));
        let branch = format!("loom/{slug}/{name}");
        let cwd = fs.worktree_root.join(slug).join(&fs.repo_meta.name).join(&name);
        let dir = self.store.thread_dir(slug, &new_tid);
        let provider_id = if self.providers.contains_key(&fs.src.provider) { fs.src.provider.clone() } else { "pi".to_owned() };
        let prompt_clean = prompt.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let mut meta = ThreadMeta {
            provider: provider_id.clone(),
            native_session_id: uuid::Uuid::new_v4().to_string(),
            model: fs.src.model.clone(),
            effort: fs.src.effort.clone(),
            routed_by: fs.src.routed_by,
            initial_route: fs.src.initial_route.clone(),
            workspace: Workspace::Worktree { repo: fs.repo_meta.name.clone(), branch, base: fs.src_base, base_oid: fs.base_oid },
            cwd: cwd.to_string_lossy().into_owned(),
            prepared: false,
            start_oid: Some(fs.head_oid.clone()),
            forked_from: Some(fs.src.id.clone()),
            ..ThreadMeta::new(new_tid.clone(), title.clone(), ThreadOrigin::Fork, now)
        };
        if prompt_clean.is_none() {
            meta.state = ThreadState::Idle { why: String::new() };
            meta.pending_prompt = false;
        }
        let _ = self.store.fs().create_dir_all(&dir.join("reports"));
        if let Some(ref text) = prompt_clean {
            let _ = self.store.write_atomic(&dir.join("prompt.md"), text.as_bytes());
        }
        self.projects.get_mut(slug)?.threads.insert(new_tid.clone(), meta);
        self.save_project(slug);
        self.ensure_port_slot(slug, &new_tid);
        self.save_thread(slug, &new_tid);
        self.link_stacked_base(slug, &new_tid);
        self.seed_forked_thread(slug, tid, &new_tid, &fs.src, &provider_id);

        let short_sha = &fs.head_oid[..fs.head_oid.len().min(7)];
        let note = if fs.src_working_or_dirty {
            format!("Forked from committed HEAD {short_sha}; uncommitted edits stayed in {}.", fs.src.title)
        } else {
            format!("Forked from {} at committed HEAD {short_sha}.", fs.src.title)
        };
        self.tr_note(slug, &new_tid, note);
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("forked into {title}") });
        self.toast(format!("Forked {} into {title}", fs.src.title));
        if let Some(text) = prompt_clean {
            self.enqueue_initial_prompt(slug, &new_tid, title, &text);
            self.start_queued();
        } else {
            self.spawn_idle_prepare(slug, &new_tid);
            self.emit_threads(slug);
        }
        Some(new_tid)
    }

    /// Spawn worktree preparation for an idle thread without occupying a worker `Live` slot.
    /// Registered in `prep_inflight` so a subsequent `begin()` re-adopts it (`NoConcurrentPrep`).
    fn spawn_idle_prepare(&mut self, slug: &str, tid: &str) {
        let key = (slug.to_owned(), tid.to_owned());
        if self.prep_inflight.contains(&key) {
            return;
        }
        let Some(p) = self.projects.get(slug) else { return };
        let Some(t) = p.threads.get(tid).cloned() else { return };
        if t.prepared {
            return;
        }
        self.prep_inflight.insert(key);
        let repo = t.repo().and_then(|r| p.meta.repo(r)).cloned();
        let mut env = crate::model::merged_env(&self.cfg.env, &p.meta.env);
        env.push(("LOOM_PROJECT".to_owned(), slug.to_owned()));
        env.push(("LOOM_THREAD_ID".to_owned(), tid.to_owned()));
        if let Some(offset) = t.port_offset() {
            env.push(("LOOM_PORT_OFFSET".to_owned(), offset.to_string()));
        }
        let seeds = self.cfg.reuse_builds.then(|| self.store.project_worktree_root(&self.cfg, &p.meta));
        let tx = self.tx.clone();
        let (slug_o, tid_o) = (slug.to_owned(), tid.to_owned());
        let fetch_timeout = self.fetch_timeout;
        let setup_log = self.store.setup_log(slug, tid);
        let (tx_err, slug_err, tid_err) = (tx.clone(), slug_o.clone(), tid_o.clone());
        if let Err(e) = std::thread::Builder::new().name(format!("loom-prep-{tid}")).spawn(move || {
            let result = prepare(&t, &slug_o, repo.as_ref(), &env, seeds.as_deref(), fetch_timeout, &setup_log).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::Prepared { slug: slug_o, tid: tid_o, result });
        }) {
            let _ = tx_err.send(HubMsg::Prepared { slug: slug_err, tid: tid_err, result: Err(format!("Failed to spawn prepare thread: {e}")) });
        }
    }

    fn sync_model_pause_reasons(&mut self) {
        let now = self.now();
        let mut updates: Vec<(String, String, String)> = Vec::new();
        for (slug, p) in &self.projects {
            if p.meta.status != ProjectStatus::Active {
                continue;
            }
            for t in p.threads.values().filter(|t| t.state.kind() == StateKind::Queued) {
                if let Some(pause) = self.model_backoff.active_pause(&t.model, now) {
                    let want = crate::transient::model_paused_reason(pause.paused_until);
                    if t.reason() != want {
                        updates.push((slug.clone(), t.id.clone(), want));
                    }
                } else if t.reason().starts_with(crate::transient::MODEL_PAUSED_PREFIX) {
                    updates.push((slug.clone(), t.id.clone(), "Waiting for a free worker slot".to_owned()));
                }
            }
        }
        let mut touched: Vec<String> = Vec::new();
        for (slug, tid, why) in updates {
            if let Some(t) = self.thread_mut(&slug, &tid) {
                t.state = ThreadState::Queued { why };
            }
            self.save_thread(&slug, &tid);
            if !touched.contains(&slug) {
                touched.push(slug);
            }
        }
        for slug in touched {
            self.emit_threads(&slug);
        }
    }

    /// Give free worker slots to queued threads, oldest first.
    pub(crate) fn start_queued(&mut self) {
        if !self.probe_state.ready {
            return;
        }
        self.sync_model_pause_reasons();
        loop {
            let now = self.now();
            // Tuple key: (is_scheduled, updated, slug, tid) — interactive threads ALWAYS preempt queued schedules.
            let mut next: Option<(bool, i64, String, String)> = None;
            for (slug, p) in &self.projects {
                if p.meta.status != ProjectStatus::Active {
                    continue;
                }
                let sched_busy = self.scheduled_slot_busy(slug);
                let interactive_queued = self.has_queued_interactive(slug);
                // Per thread: a thread waiting on an answer is not counted against itself.
                for t in p.threads.values().filter(|t| t.state.kind() == StateKind::Queued && self.has_slot_for(slug, &t.id)) {
                    if self.model_backoff.active_pause(&t.model, now).is_some() {
                        continue;
                    }
                    if t.is_scheduled() && (sched_busy || interactive_queued) {
                        continue;
                    }
                    // A thread whose handoff, turn-end checkpoint, or merge is still finishing
                    // waits: handoff must start on its new provider, and a new turn must not edit
                    // the worktree while a file snapshot or merge is still running.
                    let waiting = p.rt.get(&t.id).is_some_and(|rt| !rt.outbox.is_empty())
                        && !p.handoffs.contains_key(&t.id)
                        && !self.checkpoint_pending(slug, &t.id)
                        && !self.merge_in_flight(slug, &t.id);
                    let busy = p.live.get(&t.id).is_some_and(|l| l.holds_slot());
                    let sched = t.is_scheduled();
                    if waiting && !busy && next.as_ref().is_none_or(|n| (sched, t.updated, slug.as_str(), t.id.as_str()) < (n.0, n.1, n.2.as_str(), n.3.as_str())) {
                        next = Some((sched, t.updated, slug.clone(), t.id.clone()));
                    }
                }
            }
            let Some((_, _, slug, tid)) = next else { break };
            self.begin(&slug, &tid);
        }
        self.update_keep_awake();
    }

    /// Ensure an active code thread has a unique host-wide `port_slot` (>= 1) across all loaded
    /// projects. Reallocates when `port_slot` is `None` (legacy/new thread) or collides with
    /// another active thread (for example after reopening a previously resolved thread).
    pub(crate) fn ensure_port_slot(&mut self, slug: &str, tid: &str) {
        let Some((is_code, is_resolved, current_slot)) = self
            .projects
            .get(slug)
            .and_then(|p| p.threads.get(tid))
            .map(|t| (t.repo().is_some(), t.state.kind() == StateKind::Resolved, t.port_slot))
        else {
            return;
        };
        if !is_code || is_resolved {
            return;
        }
        let collides = current_slot.is_some_and(|slot| {
            self.projects.iter().any(|(s, p)| {
                p.threads.values().any(|other| {
                    !(s == slug && other.id == tid)
                        && other.state.kind() != StateKind::Resolved
                        && other.port_slot == Some(slot)
                })
            })
        });
        if current_slot.is_some() && !collides {
            return;
        }
        let next = crate::model::allocate_port_slot(self.projects.iter().flat_map(|(s, p)| {
            p.threads.values().filter(move |other| !(s == slug && other.id == tid))
        }));
        if let Some(tm) = self.projects.get_mut(slug).and_then(|p| p.threads.get_mut(tid)) {
            tm.port_slot = Some(next);
        }
        self.save_thread(slug, tid);
    }

    /// Take a slot for the thread: create its worktree if needed (off the hub thread), then deliver.
    fn begin(&mut self, slug: &str, tid: &str) {
        if self.is_landing(slug, tid) {
            return;
        }
        self.ensure_port_slot(slug, tid);
        let Some(p) = self.projects.get_mut(slug) else { return };
        let Some(t) = p.threads.get(tid).cloned() else { return };
        // Already creating its worktree: the messages wait in the outbox and are flushed when
        // preparation finishes. A second preparation would collide with the first.
        if p.live.get(tid).is_some_and(|l| l.preparing) {
            return;
        }
        if t.prepared {
            self.flush_outbox(slug, tid);
            return;
        }
        let key = (slug.to_owned(), tid.to_owned());
        let adopt = self.prep_inflight.contains(&key);
        let mono_now = self.mono_now();
        let Some(p) = self.projects.get_mut(slug) else { return };
        let live = p.live.entry(tid.to_owned()).or_insert_with(|| new_live(0, mono_now));
        live.preparing = true;
        // Keep disk state `Queued` while preparing (e.g. retrying after an earlier failed prep),
        // so a crash mid-prep resumes cleanly instead of stranding a pending message on `Failed`.
        if t.state.kind() != StateKind::Queued {
            self.set_state(slug, tid, &Ev::Enqueued);
        }
        // A preparation from before a pause is still running: wait for it (it holds the slot
        // from here and delivers when it finishes) rather than run the setup a second time.
        if adopt {
            return;
        }
        self.prep_inflight.insert(key);
        let Some(p) = self.projects.get_mut(slug) else { return };
        let repo = t.repo().and_then(|r| p.meta.repo(r)).cloned();
        let mut env = crate::model::merged_env(&self.cfg.env, &p.meta.env);
        env.push(("LOOM_PROJECT".to_owned(), slug.to_owned()));
        env.push(("LOOM_THREAD_ID".to_owned(), tid.to_owned()));
        if let Some(offset) = t.port_offset() {
            env.push(("LOOM_PORT_OFFSET".to_owned(), offset.to_string()));
        }
        // Reuse recent builds: the project's worktree folder, which holds the seeds of its repositories.
        let seeds = self.cfg.reuse_builds.then(|| self.store.project_worktree_root(&self.cfg, &p.meta));
        let tx = self.tx.clone();
        let (slug_o, tid_o) = (slug.to_owned(), tid.to_owned());
        let setup_log = self.store.setup_log(slug, tid);
        let fetch_timeout = self.fetch_timeout;
        let (tx_err, slug_err, tid_err) = (tx.clone(), slug_o.clone(), tid_o.clone());
        if let Err(e) = std::thread::Builder::new().name(format!("loom-prep-{tid}")).spawn(move || {
            let result = prepare(&t, &slug_o, repo.as_ref(), &env, seeds.as_deref(), fetch_timeout, &setup_log).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::Prepared { slug: slug_o, tid: tid_o, result });
        }) {
            let _ = tx_err.send(HubMsg::Prepared { slug: slug_err, tid: tid_err, result: Err(format!("Failed to spawn prepare thread: {e}")) });
        }
    }

    fn finish_prepared_ok(&mut self, slug: &str, tid: &str, still_wanted: bool, prep: Prepared) {
        let Prepared { pinned, seed, fetch_note, git_identity } = prep;
        if let Some((key, id)) = git_identity {
            self.git_identity_cache.insert(key, id);
        }
        let Some(p) = self.projects.get_mut(slug) else { return };
        if let Some(t) = p.threads.get_mut(tid) {
            t.prepared = true;
            t.start_oid = None;
            if let (Some((oid, pinned_base)), Workspace::Worktree { base, base_oid, .. }) = (pinned, &mut t.workspace) {
                *base_oid = Some(oid);
                *base = pinned_base;
            }
        }
        let active = p.meta.status == ProjectStatus::Active;
        let has_outbox = p.rt.get(tid).is_some_and(|rt| !rt.outbox.is_empty());
        if let Some(t_snap) = p.threads.get(tid).cloned() {
            let facts = self.git_facts(slug, &t_snap);
            if let Some(t) = self.thread_mut(slug, tid) {
                let keep_landed = t.git.landed;
                t.git = facts;
                if keep_landed {
                    t.git.landed = true;
                }
            }
        }
        self.save_thread(slug, tid);
        if let Some(note) = fetch_note {
            self.tr_note(slug, tid, note);
        }
        if let Some(line) = seed.sentence_with(|id| self.projects.get(slug).and_then(|p| p.threads.get(id)).map(|t| t.title.clone())) {
            self.tr_note(slug, tid, line);
        }
        if self.checkpoints(slug, tid).is_empty() {
            self.checkpoint(slug, tid, CheckpointKind::Start, "Start of the thread");
        }
        if still_wanted && active {
            self.flush_outbox(slug, tid);
        } else {
            if let Some(p) = self.projects.get_mut(slug)
                && p.live.get(tid).is_some_and(|l| l.session.is_none())
            {
                p.live.remove(tid);
            }
            if has_outbox {
                self.set_state(slug, tid, &Ev::Enqueued);
            } else {
                self.emit_threads(slug);
            }
        }
    }

    pub(crate) fn on_prepared(&mut self, slug: &str, tid: &str, result: Result<Prepared, String>) {
        self.prep_inflight.remove(&(slug.to_owned(), tid.to_owned()));
        let Some(p) = self.projects.get_mut(slug) else { return };
        let still_wanted = p.live.get(tid).is_some_and(|l| l.preparing);
        if let Some(l) = p.live.get_mut(tid) {
            l.preparing = false;
        }
        match result {
            Ok(prep) => self.finish_prepared_ok(slug, tid, still_wanted, prep),
            Err(e) => {
                let has_outbox = p.rt.get(tid).is_some_and(|rt| !rt.outbox.is_empty());
                if p.live.get(tid).is_some_and(|l| l.session.is_none()) {
                    p.live.remove(tid);
                }
                if still_wanted || !has_outbox {
                    self.fail_outbox(slug, tid);
                    if let Some(t) = self.thread_mut(slug, tid) {
                        t.pending_prompt = false;
                    }
                    self.tr_note(slug, tid, format!("Could not prepare the workspace: {e}"));
                    self.set_state(slug, tid, &Ev::TurnError(format!("workspace could not be created: {}", clip(&e, 200))));
                }
                self.start_queued();
            }
        }
    }

    /// Drain every unsent message in `tid`'s outbox and mark it failed on disk and in the UI, so
    /// a thread moving to `Failed` never strands pending messages in `rt.outbox`.
    fn fail_outbox(&mut self, slug: &str, tid: &str) {
        let unsent: Vec<u64> = self.rt(slug, tid).map(|rt| rt.outbox.drain(..).map(|(n, _)| n).collect()).unwrap_or_default();
        if unsent.is_empty() {
            return;
        }
        self.tr_edit(slug, tid, Persist::Whole, |items| {
            items
                .iter_mut()
                .filter_map(|i| {
                    if unsent.contains(&i.n)
                        && let Item::User { status, .. } = &mut i.body
                    {
                        *status = Delivery::Failed;
                        return Some(i.clone());
                    }
                    None
                })
                .collect()
        });
    }

    // ---- sessions and delivery --------------------------------------------------------------

    /// Accept a message for a thread: persist it as pending, then deliver when a slot allows.
    /// The thread composer comes straight here; it never goes through the coordinator.
    pub(crate) fn send_to_thread(&mut self, slug: &str, tid: &str, text: &str) {
        let text = text.trim();
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)) else {
            self.toast(THREAD_GONE);
            return;
        };
        if text.is_empty() {
            return;
        }
        if let Some(why) = self.import_refusal(slug, tid) {
            return self.toast(format!("Not sent. {why}"));
        }
        if self.is_landing(slug, tid) {
            self.toast("This thread is being merged. Wait for the merge to finish before sending a message.");
            return;
        }
        if t.state.kind() == StateKind::Resolved {
            self.set_state(slug, tid, &Ev::Woken);
        }
        // Any message sent to the thread cancels a pending automatic retry (never fight a human).
        self.clear_transient_retry(slug, tid, false);
        let n = self.tr_user(slug, tid, text, Delivery::Pending);
        if let Some(rt) = self.rt(slug, tid) {
            rt.outbox.push_back((n, text.to_owned()));
            // A thread message sets this again right after; any other sender starts a new chain.
            rt.peer_hops = 0;
        }
        self.dispatch_outbox(slug, tid);
    }

    /// Find the thread a report's message is for: its id, or a title that matches exactly one
    /// thread (ignoring case). Refuses the sender itself and read-only imports.
    pub(crate) fn resolve_peer(&self, slug: &str, from: &str, to: &str) -> Result<String, String> {
        let p = self.projects.get(slug).ok_or_else(|| "the project is gone".to_owned())?;
        let key = to.trim();
        let t = p.threads.get(key).or_else(|| {
            let m: Vec<&ThreadMeta> = p.threads.values().filter(|t| t.title.trim().eq_ignore_ascii_case(key)).collect();
            (m.len() == 1).then(|| m[0])
        });
        let Some(t) = t else { return Err("no thread in this project has that id or title".into()) };
        if t.id == from {
            return Err("a thread cannot message itself".into());
        }
        if let Some(why) = self.import_refusal(slug, &t.id) {
            return Err(why);
        }
        if self.is_landing(slug, &t.id) {
            return Err("that thread is being merged".into());
        }
        Ok(t.id.clone())
    }

    /// Deliver a finished turn's thread messages. Each becomes a normal message to the target
    /// (it steers, starts or queues a turn there, and wakes a resolved thread). Every outcome is
    /// written in the sender's transcript; the returned lines go to the coordinator.
    /// Also returns the messages delivered, each with its target's id, for the outcome line.
    /// The sender's waits become those of its delivered `"wait": true` messages (none when it
    /// sent none: waits are per turn); a delivered message answers the receiver's waits on the
    /// sender.
    pub(crate) fn deliver_thread_messages(&mut self, slug: &str, from: &str, from_title: &str, msgs: &[report::ThreadMessage]) -> (Vec<String>, Vec<report::ThreadMessage>) {
        let mut sent = Vec::new();
        let mut told = Vec::new();
        let mut waits: Vec<crate::model::PeerWait> = Vec::new();
        for m in msgs {
            let to = match self.resolve_peer(slug, from, &m.to) {
                Ok(to) => to,
                Err(why) => {
                    self.tr_note(slug, from, format!("Message to {} not delivered: {why}.", m.to));
                    continue;
                }
            };
            // The depth of the chain this message continues: one more than the message that
            // started the sender's turn (zero when the user or the coordinator started it).
            let hops = self.rt(slug, from).map_or(0, |r| r.peer_hops).saturating_add(1);
            let (to_title, to_turns) = self.projects.get(slug).and_then(|p| p.threads.get(&to)).map(|t| (t.title.clone(), t.turns)).unwrap_or_default();
            if hops > MAX_PEER_HOPS {
                self.tr_note(slug, from, format!("Message to \"{to_title}\" not delivered: threads have passed {MAX_PEER_HOPS} messages in a row with no word from you or the coordinator. The coordinator has the message in this turn's report."));
                sent.push(format!("{to} (not delivered, too many thread messages in a row): {}", clip(&m.text, 300)));
                continue;
            }
            let text = format!("Message from thread {from} \"{from_title}\":\n\n{}\n\n(To answer, add {{\"to\":\"{from}\",\"text\":\"...\"}} to \"messages\" in your report.)", m.text);
            self.send_to_thread(slug, &to, &text);
            if let Some(r) = self.rt(slug, &to) {
                r.peer_hops = hops;
            }
            self.answer_waits(slug, &to, from);
            if m.wait && !waits.iter().any(|w| w.on == to) {
                waits.push(crate::model::PeerWait { on: to.clone(), title: to_title.clone(), since: self.now(), on_turns: to_turns });
            }
            self.tr_note(slug, from, format!("Sent to \"{to_title}\": {}", clip(&m.text, 300)));
            sent.push(format!("{to} \"{to_title}\": {}", clip(&m.text, 300)));
            told.push(report::ThreadMessage { to, text: clip(&m.text, 300), wait: m.wait });
        }
        self.set_waits(slug, from, waits);
        (sent, told)
    }

    /// Append the outcome line for a turn that just ended (append only: the board above the
    /// composer is derived and never written). A turn that carries straight on (an automatic
    /// retry) has no outcome yet. A turn that adds nothing to the thread's last line (the same
    /// status, and no commits, files, uncommitted changes, skipped tests or thread messages)
    /// writes no line: its board row leaves after `OUTCOME_WAIT`.
    fn push_outcome(&mut self, slug: &str, tid: &str, facts: TurnFacts) {
        let Some(p) = self.projects.get(slug) else { return };
        let Some(t) = p.threads.get(tid) else { return };
        let Some((status, text)) = outcome_words(t, &facts) else { return };
        let last = p.conv.iter().rev().find_map(|e| {
            if let ConvBody::Outcome(Outcome { thread, status, text, .. }) = &e.body && thread == tid {
                Some((*status, text.as_str()))
            } else {
                None
            }
        });
        if last.is_some_and(|last| repeats(last, status, &text, &facts)) {
            return;
        }
        let title = t.title.clone();
        self.conv_push(slug, ConvBody::Outcome(Outcome { text, thread: tid.to_owned(), title, status, told: facts.told }));
    }

    /// Show a finished report's suggested threads as a suggestions card, after the same checks
    /// as the coordinator's `suggest_threads`. Nothing starts: the user presses Start. Returns the
    /// titles shown, for the coordinator's report line.
    pub(crate) fn offer_report_suggestions(&mut self, slug: &str, tid: &str, title: &str, items: &[crate::model::Suggestion]) -> Vec<String> {
        let items = self.valid_suggestions(slug, items, true);
        if items.is_empty() {
            return Vec::new();
        }
        let titles: Vec<String> = items.iter().map(|i| clip(i.title.trim(), 80)).collect();
        let n = items.len();
        self.push_suggestions(slug, &format!("Suggested by {}", clip(title.trim(), 80)), Some(tid), items);
        self.tr_note(slug, tid, format!("Suggested {n} thread{} to the user: {}. The Start card is in the Coordinator.", if n == 1 { "" } else { "s" }, titles.join("; ")));
        titles
    }

    /// Resume a failed, stopped, or model-paused queued thread: clears any active model backoff
    /// pause and continues the same session (for failed/stopped) or dispatches the queued prompt.
    pub(crate) fn resume_thread(&mut self, slug: &str, tid: &str) {
        let Some((state, model, setup_failed)) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| (t.state.clone(), t.model.clone(), t.setup_failed())) else { return };
        let now = self.now();
        let was_paused = self.model_backoff.active_pause(&model, now).is_some();
        if matches!(state, ThreadState::Queued { .. }) {
            if !was_paused {
                return;
            }
            self.clear_model_backoff(&model);
            self.tr_note(slug, tid, "Model pause overridden by you.");
            self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: "Model pause overridden by you".into() });
            self.dispatch_outbox(slug, tid);
            self.start_queued();
            return;
        }
        // A workspace whose setup failed never ran the agent: Resume sends the first request
        // again (it went undelivered), and preparing the workspace runs setup again.
        let msg = match state {
            ThreadState::Failed { .. } if setup_failed => self.undelivered_first_prompt(slug, tid).unwrap_or_else(|| "Your workspace was not ready when you were first started: its setup failed, and Loom has run it again. Start on your task.".to_owned()),
            ThreadState::Failed { .. } => "Your last turn failed or your process died before it finished. Check the state of your work (files, branch) and continue where you left off.".to_owned(),
            ThreadState::Stopped { .. } => "Your last turn was stopped before it finished. Check the state of your work and continue where you left off.".to_owned(),
            ThreadState::Queued { .. }
            | ThreadState::ReadyForReview { .. }
            | ThreadState::Idle { .. }
            | ThreadState::Working
            | ThreadState::Landing
            | ThreadState::WaitingOnYou(_)
            | ThreadState::Resolved { .. } => return,
        };
        if was_paused {
            self.clear_model_backoff(&model);
            self.tr_note(slug, tid, "Model pause overridden by you.");
        } else {
            let _ = self.clear_model_backoff(&model);
        }
        let said = if setup_failed { "Setup run again by you." } else { "Resumed by you." };
        self.tr_note(slug, tid, said);
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: said.trim_end_matches('.').into() });
        self.send_to_thread(slug, tid, &msg);
        self.start_queued();
    }

    /// The text of the first message a thread's failed workspace preparation left undelivered.
    fn undelivered_first_prompt(&mut self, slug: &str, tid: &str) -> Option<String> {
        self.rt(slug, tid)?.items.iter().find_map(|i| {
            if let Item::User { text, status: Delivery::Failed, .. } = &i.body {
                Some(text.clone())
            } else {
                None
            }
        })
    }

    /// Deliver what is in a thread's outbox: steer a running turn, start one if a slot is free,
    /// or wait for a slot (or active per-model provider-error backoff).
    pub(crate) fn dispatch_outbox(&mut self, slug: &str, tid: &str) {
        // While a handoff is being prepared, messages wait (persisted as pending) and go to the
        // new provider after the switch.
        if self.handoff_preparing(slug, tid) || self.is_landing(slug, tid) {
            return;
        }
        let in_turn = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.in_turn);
        let paused_why = (!in_turn)
            .then(|| {
                let now = self.now();
                self.projects
                    .get(slug)
                    .and_then(|p| p.threads.get(tid))
                    .and_then(|t| self.model_backoff.active_pause(&t.model, now))
                    .map(|pause| crate::transient::model_paused_reason(pause.paused_until))
            })
            .flatten();
        if in_turn {
            // Mid-turn messages steer the running process; they take no extra slot.
            self.flush_outbox(slug, tid);
        } else if let Some(why) = paused_why {
            if let Some(t) = self.thread_mut(slug, tid) {
                t.state = ThreadState::Queued { why };
            }
            self.save_thread(slug, tid);
            self.emit_threads(slug);
        } else if self.probe_state.ready && !self.checkpoint_pending(slug, tid) && self.has_slot_for(slug, tid) {
            self.begin(slug, tid);
        } else {
            self.set_state(slug, tid, &Ev::Enqueued);
        }
        self.update_keep_awake();
    }

    /// Mark a thread's next turn as user-driven when the user types a fresh prompt directly in the
    /// thread pane (never for an answer to an open question/decision card, and never while
    /// Coordinator work is still unfinished).
    pub(crate) fn mark_user_driven(&mut self, slug: &str, tid: &str) {
        if self.awaits_answer(slug, tid) {
            return;
        }
        let has_decision = self.rt(slug, tid).is_some_and(|rt| crate::model::open_decision(&rt.items).is_some());
        if has_decision {
            return;
        }
        let changed = match self.thread_mut(slug, tid) {
            Some(t) if !t.coord_pending && !t.last_report.is_empty() && !matches!(t.state.kind(), StateKind::WaitingOnYou | StateKind::Landing) => {
                t.user_driven = true;
                true
            }
            _ => false,
        };
        if changed {
            self.save_thread(slug, tid);
        }
    }

    /// A thread-composer message with a send mode (Enter / Cmd+Enter / Option+Enter).
    pub(crate) fn send_thread_with(&mut self, slug: &str, tid: &str, text: &str, mode: SendMode) {
        let text = text.trim();
        // An open question card takes the message as its answer (Cmd+Enter still interrupts).
        if mode != SendMode::Interrupt && self.answer_question_with_text(slug, tid, text) {
            return;
        }
        if self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_none() {
            self.toast(THREAD_GONE);
            return;
        }
        if text.is_empty() {
            return;
        }
        if self.is_landing(slug, tid) {
            self.toast("This thread is being merged. Wait for the merge to finish before sending a message.");
            return;
        }
        let now = self.now();
        if let Some(model) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| t.model.clone())
            && self.model_backoff.active_pause(&model, now).is_some()
        {
            self.clear_model_backoff(&model);
            self.tr_note(slug, tid, "Model pause overridden by you.");
        }
        let in_turn = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.in_turn);
        if let Some(rt) = self.rt(slug, tid) {
            rt.peer_hops = 0;
        }
        match mode {
            SendMode::Queue if in_turn => {
                // Held by Loom, not written to the worker: it can still be removed.
                let n = self.tr_user(slug, tid, text, Delivery::Queued);
                if let Some(rt) = self.rt(slug, tid) {
                    rt.held.push_back((n, text.to_owned()));
                }
                self.emit_activity(slug);
            }
            SendMode::Interrupt if in_turn => {
                // Persist first; it is delivered when the interrupted turn has ended.
                let n = self.tr_user(slug, tid, text, Delivery::Pending);
                if let Some(rt) = self.rt(slug, tid) {
                    rt.outbox.push_back((n, text.to_owned()));
                    rt.after_interrupt = true;
                }
                let interrupted = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)).and_then(|l| l.session.as_mut()).map(|s| s.interrupt().is_ok()).unwrap_or(false);
                if !interrupted {
                    // No protocol interrupt: close the process; the next spawn resumes the session.
                    self.close_session(slug, tid);
                    self.set_state(slug, tid, &Ev::TurnInterrupted);
                    if let Some(rt) = self.rt(slug, tid) {
                        rt.after_interrupt = false;
                    }
                    self.dispatch_outbox(slug, tid);
                }
            }
            SendMode::Steer | SendMode::Interrupt | SendMode::Queue | SendMode::Now => self.send_to_thread(slug, tid, text),
        }
    }

    /// After a turn ended: send what an interrupt was for, or the next queued message.
    fn after_turn(&mut self, slug: &str, tid: &str, completed: bool) {
        if self.projects.get(slug).is_none_or(|p| p.meta.status != ProjectStatus::Active) {
            return;
        }
        let idle = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_none_or(|l| !l.in_turn && l.pending_turns == 0);
        let Some(rt) = self.rt(slug, tid) else { return };
        let after_interrupt = std::mem::take(&mut rt.after_interrupt);
        if (after_interrupt || idle) && !rt.outbox.is_empty() {
            self.dispatch_outbox(slug, tid);
            return;
        }
        // Queued messages go one at a time, after a turn that finished normally. After a stop,
        // an error or a limit they stay queued (listed, removable, sendable by hand).
        if completed && idle {
            let Some((n, text)) = rt.held.pop_front() else { return };
            rt.outbox.push_back((n, text));
            self.set_delivery(slug, tid, n, Delivery::Pending);
            self.dispatch_outbox(slug, tid);
        }
    }

    pub(crate) fn remove_queued(&mut self, slug: &str, tid: &str, n: u64) {
        let Some(rt) = self.rt(slug, tid) else { return };
        let before = rt.held.len();
        rt.held.retain(|(x, _)| *x != n);
        if rt.held.len() == before {
            self.toast("That message was already sent.");
            return;
        }
        self.set_delivery(slug, tid, n, Delivery::Removed);
        self.emit_activity(slug);
    }

    pub(crate) fn send_queued_now(&mut self, slug: &str, tid: &str, n: u64) {
        if self.is_landing(slug, tid) {
            self.toast("This thread is being merged. Wait for the merge to finish before sending a message.");
            return;
        }
        let Some(rt) = self.rt(slug, tid) else { return };
        let Some(at) = rt.held.iter().position(|(x, _)| *x == n) else { return };
        let Some(item) = rt.held.remove(at) else { return };
        rt.outbox.push_back(item);
        self.set_delivery(slug, tid, n, Delivery::Pending);
        if self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.state.kind() == StateKind::Resolved) {
            self.set_state(slug, tid, &Ev::Woken);
        }
        self.dispatch_outbox(slug, tid);
        self.emit_activity(slug);
    }

    /// The `<loom_status/>` line for a message to this thread: only facts Loom knows right now.
    fn loom_status(&self, slug: &str, tid: &str, now: i64) -> String {
        let p = self.projects.get(slug);
        let t = p.and_then(|p| p.threads.get(tid));
        // pi (`LOOM_MAX_BUDGET_USD`) counts this process's spend.
        let live = p.and_then(|p| p.live.get(tid));
        let budget = self.cfg.max_budget_usd.and_then(|limit| (t?.provider == "pi").then(|| (live.map_or(0.0, |l| l.session_cost_usd), limit)));
        let resets = t.and_then(|t| t.state.park()?.resets_at).filter(|r| *r > now);
        status_line(now, self.cfg.stall_after_secs.max(60), budget, resets)
    }

    /// Deliver every pending message for a thread, spawning (or resuming) its process if needed.
    fn compose_outbox_message(&mut self, slug: &str, tid: &str, text: &str, now: i64) -> OutboxPrepared {
        let mut body = text.to_owned();
        if self.eff_of(slug).is_some_and(|e| e.memory_enabled) {
            let mem = self.memory(slug);
            let dir = self.store.thread_dir(slug, tid);
            let title = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| t.title.clone()).unwrap_or_default();
            let target_paths = accumulate_thread_target_paths(&self.store, &title, &dir, text, &[]);
            let seen_path = dir.join("memory_index.md");
            let seen = std::fs::read_to_string(&seen_path).unwrap_or_default();
            let current = mem.brief_index(&target_paths, crate::memory::INDEX_MAX_CHARS);
            let (block, next_seen) = mem.update_block_scoped(&seen, &current);
            if let Some(block) = block {
                body = format!("{block}{body}");
            }
            let _ = self.store.write_atomic(&seen_path, next_seen.as_bytes());
            let rev = crate::memory::hash(&next_seen);
            if let Some(t) = self.thread_mut(slug, tid) {
                t.memory_rev = rev;
            }
        }
        let current_checks = self.checks_of(slug, tid);
        let checks_head = if current_checks.is_empty() { None } else { self.sync_thread_head(slug, tid) };
        let checks_seen_path = self.store.thread_dir(slug, tid).join("checks_seen.md");
        let seen_checks = std::fs::read_to_string(&checks_seen_path).unwrap_or_default();
        if let Some(block) = crate::checks::update_block(&seen_checks, &current_checks, checks_head.as_deref()) {
            body = format!("{block}{body}");
        }
        let formatted_checks = crate::checks::format_list(&current_checks, checks_head.as_deref());
        let checks_write = (seen_checks != formatted_checks).then_some((checks_seen_path, formatted_checks));
        if self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.reseed) {
            let so_far = self.conversation_so_far(slug, tid);
            body = format!("<conversation_so_far>\n{so_far}</conversation_so_far>\nThis thread was reverted to the point above and you are starting a fresh session: you remember nothing after it. Carry on from there.\n\n{body}");
            if let Some(t) = self.thread_mut(slug, tid) {
                t.reseed = false;
            }
            self.save_thread(slug, tid);
        }
        let seed = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| t.seed_packet.clone());
        if let Some(file) = &seed {
            match std::fs::read_to_string(self.store.thread_dir(slug, tid).join("handoffs").join(file)) {
                Ok(packet) => body = format!("<handoff_packet>\n{}\n</handoff_packet>\nYou are taking this thread over from another agent. The packet above is what you know of it. Carry on from there.\n\n{body}", packet.trim()),
                Err(e) => { self.tr_note(slug, tid, format!("The handoff packet could not be read ({e}); this message was sent without it.")); }
            }
        }
        let pr_notice = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| t.pr_notices.pending_worker_notice.clone());
        if let Some(notice) = &pr_notice {
            body = format!("<pr_notice>\n{notice}\n</pr_notice>\n\n{body}");
        }
        body = format!("{}\n{body}", self.loom_status(slug, tid, now));
        self.maybe_write_worker_snapshot(slug, tid, &body, now);
        OutboxPrepared { body, checks_write, had_seed: seed.is_some(), had_pr_notice: pr_notice.is_some() }
    }

    fn maybe_write_worker_snapshot(&self, slug: &str, tid: &str, body: &str, now: i64) {
        if !self.projects.get(slug).is_some_and(|p| crate::coordinator::prompt::prompt_snapshots_enabled(&p.meta)) {
            return;
        }
        let thread_dir = self.store.thread_dir(slug, tid);
        let brief_file = thread_dir.join("brief.md");
        let brief_text = std::fs::read_to_string(&brief_file).unwrap_or_default();
        let mut breakdown = crate::coordinator::prompt::worker_brief_breakdown(&brief_text);
        breakdown.push(crate::coordinator::prompt::PromptBucket::from_text("message_body", body, false));
        let snap_dir = thread_dir.join("snapshots");
        let snap_turn = crate::coordinator::prompt::next_snapshot_turn(&snap_dir);
        let (model, effort) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| (t.model.clone(), t.effort.clone())).unwrap_or_default();
        let snap = crate::coordinator::prompt::PromptSnapshot {
            ts: now,
            role: "worker".into(),
            turn: Some(snap_turn),
            model,
            effort,
            system_prompt: None,
            prompt: None,
            brief_path: Some(brief_file.display().to_string()),
            brief_hash: Some(crate::memory::hash(&brief_text)),
            message_body: Some(body.to_owned()),
            breakdown,
        };
        if crate::coordinator::prompt::write_prompt_snapshot(&self.store, &snap_dir, snap_turn, &snap).is_ok() {
            self.emit(UiEvent::PromptSnapshot { slug: slug.to_owned(), tid: tid.to_owned(), snapshot: Some(snap) });
        }
    }

    fn flush_outbox(&mut self, slug: &str, tid: &str) {
        let now = self.now();
        let idle_or_cold = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_none_or(|l| !l.in_turn && !l.preparing);
        if idle_or_cold
            && self.rt(slug, tid).is_some_and(|rt| !rt.outbox.is_empty())
            && let Some(pm) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| t.pending_model.clone())
        {
            self.set_thread_model(slug, tid, pm.model, pm.effort);
        }
        while let Some((n, text)) = self.rt(slug, tid).and_then(|rt| rt.outbox.pop_front()) {
            if let Err(e) = self.ensure_session(slug, tid) {
                self.set_delivery(slug, tid, n, Delivery::Failed);
                self.fail_outbox(slug, tid);
                if let Some(t) = self.thread_mut(slug, tid) {
                    t.pending_prompt = false;
                }
                self.tr_note(slug, tid, format!("Could not start the worker: {e:#}"));
                self.set_state(slug, tid, &Ev::TurnError(clip(&format!("{e:#}"), 400)));
                if let Some(p) = self.projects.get_mut(slug) {
                    p.live.remove(tid);
                }
                break;
            }
            let prep = self.compose_outbox_message(slug, tid, &text, now);
            self.set_delivery(slug, tid, n, Delivery::Sending);
            let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { break };
            let mode = if live.in_turn { loom_engine::Delivery::Steer } else { loom_engine::Delivery::Now };
            let sent = live.session.as_mut().map(|s| s.send(&prep.body, mode)).unwrap_or_else(|| Err(anyhow::anyhow!("no session")));
            match sent {
                Ok(how) => self.record_outbox_sent(slug, tid, n, how, &prep, now),
                Err(e) => {
                    self.set_delivery(slug, tid, n, Delivery::Uncertain);
                    self.fail_outbox(slug, tid);
                    if let Some(t) = self.thread_mut(slug, tid) {
                        t.pending_prompt = false;
                    }
                    self.tr_note(slug, tid, format!("Delivery of your last message is uncertain ({e}). It was not re-sent; send it again if needed."));
                    self.set_state(slug, tid, &Ev::TurnError("message delivery uncertain".into()));
                    break;
                }
            }
        }
    }

    fn record_outbox_sent(&mut self, slug: &str, tid: &str, n: u64, how: Sent, prep: &OutboxPrepared, now: i64) {
        let mid_turn = how == Sent::Joined;
        if let Some((path, formatted)) = &prep.checks_write {
            let _ = self.store.write_atomic(path, formatted.as_bytes());
        }
        let mono_now = self.clock.monotonic();
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { return };
        if mid_turn {
            live.steering.push_back(n);
            live.planned_wait = None;
        } else {
            live.pending_turns += 1;
            live.turn_started = now;
            live.turn_started_mono = Some(mono_now);
            live.progress_at = now;
            live.api_retry = None;
            live.planned_wait = None;
            live.set_action(crate::activity::STARTING, now);
        }
        live.gap_since = None;
        live.last_event = now;
        live.in_turn = true;
        live.idle_since = None;
        let waiting_on_prompt = !live.rules.is_empty();
        // `Sending` was written whole before the send, so even a Loom that cannot read a
        // replacement never sees this message as unsent.
        self.tr_edit(slug, tid, Persist::Append, |items| newest(items, |i| i.n == n, |b| {
            if let Item::User { status, steer, .. } = b {
                *status = Delivery::Sent;
                if mid_turn {
                    *steer = Some(Steer::Steering);
                }
            }
        }));
        if let Some(t) = self.thread_mut(slug, tid) {
            t.pending_prompt = false;
            if prep.had_seed {
                t.seed_packet = None;
            }
            if prep.had_pr_notice {
                t.pr_notices.pending_worker_notice = None;
            }
        }
        if prep.had_seed || prep.had_pr_notice {
            self.save_thread(slug, tid);
        }
        if !waiting_on_prompt {
            self.set_state(slug, tid, &Ev::TurnStarted);
        }
    }

    /// Make sure the thread has a live process: reuse it, or spawn with `--resume` after the first run.
    fn sync_session_resume_key(&mut self, slug: &str, tid: &str, t: &mut ThreadMeta, advisor_review: crate::model::AdvisorReview, now: i64) -> bool {
        let current_key = ResumeKey::for_thread(t, advisor_review);
        if t.resume_key.is_none() || (!t.started && t.resume_key.as_ref() != Some(&current_key)) {
            t.resume_key = Some(current_key.clone());
            if let Some(tm) = self.thread_mut(slug, tid) {
                tm.resume_key = Some(current_key);
            }
            return false;
        }
        if !(t.started && !t.read_only() && t.imported.is_none() && t.resume_key.as_ref() != Some(&current_key)) {
            return false;
        }
        let drifted = t.resume_key.as_ref().map(|prev| prev.drifted_fields(&current_key)).unwrap_or_default();
        let reason_list = if drifted.is_empty() { "config".to_owned() } else { drifted.join(", ") };
        let note_n = self.tr_note(slug, tid, format!("Started a fresh session because {reason_list} changed since the last run."));
        let old_sid = t.native_session_id.clone();
        let new_sid = uuid::Uuid::new_v4().to_string();
        if t.segments.is_empty() {
            t.segments.push(Segment { provider: t.provider.clone(), native_session_id: old_sid, since: t.created, since_turn: 0, since_n: 0 });
        }
        t.segments.push(Segment { provider: t.provider.clone(), native_session_id: new_sid.clone(), since: now, since_turn: t.turns, since_n: note_n });
        t.native_session_id = new_sid;
        t.started = false;
        t.cost_checkpoint_usd = 0.0;
        t.reseed = true;
        t.resume_key = Some(current_key.clone());
        if let Some(tm) = self.thread_mut(slug, tid) {
            tm.segments = t.segments.clone();
            tm.native_session_id = t.native_session_id.clone();
            tm.started = false;
            tm.cost_checkpoint_usd = 0.0;
            tm.reseed = true;
            tm.resume_key = Some(current_key);
        }
        true
    }

    fn build_session_env_and_roots(
        &mut self,
        slug: &str,
        tid: &str,
        t: &ThreadMeta,
        set: &Settings,
        outbox: &std::path::Path,
    ) -> anyhow::Result<SessionEnvAndRoots> {
        let p = self.projects.get(slug).ok_or_else(|| anyhow::anyhow!("no project"))?;
        let mut env = crate::model::merged_env(&self.cfg.env, &p.meta.env);
        env.extend([
            ("LOOM_ROLE".to_owned(), "thread".to_owned()),
            ("LOOM_PROJECT".to_owned(), slug.to_owned()),
            ("LOOM_THREAD_ID".to_owned(), tid.to_owned()),
            ("LOOM_OUTBOX".to_owned(), outbox.to_string_lossy().into_owned()),
        ]);
        if let Some(offset) = t.port_offset() {
            env.push(("LOOM_PORT_OFFSET".to_owned(), offset.to_string()));
        }
        if let Some(script) = &p.meta.pre_tool {
            env.push((crate::model::PRE_TOOL_ENV.to_owned(), script.clone()));
        }
        let repo_path = t.repo().map(|rn| p.meta.repo(rn).map(|r| PathBuf::from(&r.path)).unwrap_or_else(|| PathBuf::from(&t.cwd)));
        let other_repos: Vec<PathBuf> = p.meta.repos.iter().filter(|r| Some(r.name.as_str()) != t.repo()).map(|r| PathBuf::from(&r.path)).collect();
        if let Some(repo_path) = repo_path {
            let cache_key = (repo_path.clone(), git_identity_env_key(&env));
            let identity = self.git_identity_cache.entry(cache_key).or_insert_with(|| {
                let cwd = std::path::Path::new(&t.cwd);
                crate::git::configured_identity_with_env(if cwd.is_dir() { cwd } else { &repo_path }, &env)
            }).clone();
            let inherited = std::env::var("GIT_CONFIG_COUNT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            inject_worker_git_config_with(&mut env, inherited, &identity);
        }
        let mut read_roots = vec![self.store.library_dir(slug)];
        let attachments = self.store.project_dir(slug).join(crate::attach::DIR);
        if std::fs::create_dir_all(&attachments).is_ok() {
            read_roots.push(attachments);
        }
        if set.memory_enabled {
            read_roots.push(self.store.memory_dir(slug));
        }
        read_roots.extend(other_repos);
        Ok(SessionEnvAndRoots { env, read_roots })
    }

    fn ensure_session(&mut self, slug: &str, tid: &str) -> anyhow::Result<()> {
        self.ensure_port_slot(slug, tid);
        let now = self.now();
        let p = self.projects.get_mut(slug).ok_or_else(|| anyhow::anyhow!("no project"))?;
        if let Some(l) = p.live.get_mut(tid)
            && l.session.as_mut().is_some_and(|s| s.is_alive())
        {
            return Ok(());
        }
        let mut t = p.threads.get(tid).cloned().ok_or_else(|| anyhow::anyhow!("no thread"))?;
        if let Some(pm) = t.pending_model.take() {
            apply_pending_model_to(&mut t, &pm);
            if let Some(tm) = p.threads.get_mut(tid) {
                apply_pending_model_to(tm, &pm);
                tm.pending_model = None;
            }
        }
        self.preflight_thread_start(slug, &t.provider).map_err(|e| anyhow::anyhow!(e))?;
        let provider = self.provider_for(&t.provider).map_err(|e| anyhow::anyhow!(e))?;
        let checks = self.checks_of(slug, tid);
        let checks_head = if checks.is_empty() { None } else { self.thread_head(slug, tid) };
        let set = self.projects.get(slug).ok_or_else(|| anyhow::anyhow!("no project"))?.meta.effective(&self.cfg.project_defaults());
        let rotated = self.sync_session_resume_key(slug, tid, &mut t, set.advisor_review, now);
        let outbox = self.store.ensure_outbox(slug, tid);
        let brief = self.store.thread_dir(slug, tid).join("brief.md");
        // A brief from an older Loom lacks the rules this one adds, so write it again.
        let current = std::fs::read_to_string(&brief).is_ok_and(|b| b.contains(crate::steps::PI_BRIEF));
        if !current || rotated {
            self.write_thread_brief(slug, tid, &t, &set, &checks, checks_head.as_deref())?;
        }
        let SessionEnvAndRoots { env, read_roots } = self.build_session_env_and_roots(slug, tid, &t, &set, &outbox)?;
        let effective_budget = self.effective_scheduled_budget_usd(slug, tid).or(self.cfg.max_budget_usd);
        let p = self.projects.get_mut(slug).ok_or_else(|| anyhow::anyhow!("no project"))?;
        let Some(tm) = p.threads.get_mut(tid) else { anyhow::bail!("thread {tid} not found") };
        tm.run_seq += 1;
        tm.updated = now;
        let run = tm.run_seq;
        let spec = super::handoff::adjust_spec(&t, SessionSpec {
            start: if t.started { SessionStart::Resume(t.native_session_id.clone()) } else { SessionStart::New(t.native_session_id.clone()) },
            cwd: PathBuf::from(&t.cwd), model: t.model.clone(), effort: Effort::parse(&t.effort), brief_file: Some(brief),
            env, name: format!("{}/{} {}", p.meta.name, tid, t.title), max_budget_usd: effective_budget,
            raw_log: Some(self.store.raw_log_path(slug, tid)),
        });
        let (tx, s, th) = (self.tx.clone(), slug.to_owned(), tid.to_owned());
        let session = provider.open(&spec, Box::new(move |ev| drop(tx.send(HubMsg::Agent { slug: s.clone(), tid: th.clone(), run, ev }))))?;
        let pgid = session.pgid();
        let live = p.live.entry(tid.to_owned()).or_insert_with(|| new_live(run, self.clock.monotonic()));
        live.session = Some(session);
        live.run = run;
        live.pgid = pgid;
        live.in_turn = false;
        live.preparing = false;
        live.stream.text.clear();
        live.read_roots = read_roots;
        live.write_roots = vec![outbox];
        live.requested_effort = (!t.effort.is_empty()).then(|| t.effort.clone());
        live.session_cost_usd = 0.0;
        self.save_thread(slug, tid);
        self.register_child(pgid, slug, tid);
        Ok(())
    }

    fn write_thread_brief(
        &mut self,
        slug: &str,
        tid: &str,
        t: &ThreadMeta,
        set: &Settings,
        checks: &[crate::checks::Check],
        checks_head: Option<&str>,
    ) -> anyhow::Result<()> {
        let dir = self.store.thread_dir(slug, tid);
        let outbox = self.store.ensure_outbox(slug, tid);
        let principles_digest = self.principles_brief_section(slug);
        let p = self.projects.get_mut(slug).ok_or_else(|| anyhow::anyhow!("no project"))?;
        let mem = Memory::new(self.store.memory_dir(slug));
        let others: Vec<(String, String)> = p.threads.values().filter(|o| o.id != t.id && o.state.kind() != StateKind::Resolved).map(|o| (o.id.clone(), o.title.clone())).collect();
        let mut text = compose_brief(&p.meta, set, t, &others, &self.cfg.instructions, &self.store.instructions(slug), &principles_digest, &mem, checks, checks_head, &dir, &outbox, self.cfg.stall_after_secs.max(60));
        if t.is_scheduled() {
            text.push_str(crate::report::SCHEDULED_CONTRACT);
        }
        self.store.write_atomic(&dir.join("brief.md"), text.as_bytes())?;
        let target_paths = accumulate_thread_target_paths(&self.store, &t.title, &dir, "", &[]);
        let scoped_index = mem.brief_index(&target_paths, crate::memory::INDEX_MAX_CHARS);
        let _ = self.store.write_atomic(&dir.join("memory_index.md"), scoped_index.as_bytes());
        let _ = self.store.write_atomic(&dir.join("checks_seen.md"), crate::checks::format_list(checks, checks_head).as_bytes());
        let (hash, rev) = (crate::memory::hash(&text), crate::memory::hash(&scoped_index));
        if let Some(tm) = p.threads.get_mut(tid) {
            tm.context_hash = hash;
            tm.memory_rev = rev;
        }
        Ok(())
    }

    pub(crate) fn stop_thread(&mut self, slug: &str, tid: &str) -> Result<(), String> {
        // Stopping a thread waiting on a scheduled transient retry cancels it cleanly.
        if self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.state.retry().is_some()) {
            self.clear_transient_retry(slug, tid, true);
            self.tr_note(slug, tid, "Stopped.");
            self.set_state(slug, tid, &Ev::TurnInterrupted);
            return Ok(());
        }
        // Stopping a thread that waits on an answer gives its worker slot back.
        if self.awaits_answer(slug, tid) {
            self.tr_note(slug, tid, "Stopped.");
            self.set_state(slug, tid, &Ev::TurnInterrupted);
            return Ok(());
        }
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else {
            return Err("Nothing is running in this thread, so there is nothing to stop.".into());
        };
        if live.in_turn {
            live.cancel_perm_reviews();
            // A second Stop while the first is unanswered does not wait out the grace.
            if live.stop_deadline.is_some() {
                self.force_stop(slug, tid);
                return Ok(());
            }
            if let Some(s) = live.session.as_mut() {
                // Protocol interrupt first; the FSM moves on the provider's `Interrupted` end.
                // `tick` kills the process if that end does not come within `STOP_GRACE`.
                if s.interrupt().is_err() {
                    self.force_stop(slug, tid);
                } else {
                    live.stop_deadline = Some(self.clock.monotonic() + super::STOP_GRACE);
                }
            }
        }
        Ok(())
    }

    /// End a turn whose worker did not answer Stop (or cannot take the interrupt): SIGTERM its
    /// process group, close the session off the hub thread (which escalates to SIGKILL), and
    /// mark the thread stopped.
    pub(crate) fn force_stop(&mut self, slug: &str, tid: &str) {
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { return };
        let pgid = live.pgid;
        if live.session.as_mut().is_some_and(|s| s.is_alive()) {
            loom_engine::proc::signal_group(pgid, libc::SIGTERM);
        }
        let sleep_paused = self.is_sleep_paused(slug, tid);
        let budget_parked = self.projects.get_mut(slug).and_then(|p| p.rt.get_mut(tid)).and_then(|rt| rt.telemetry.budget_parked.take());
        self.close_session(slug, tid);
        if sleep_paused {
            self.tr_note(slug, tid, "Paused for macOS sleep.");
            self.set_state(slug, tid, &Ev::Halted(crate::schedule::SLEEP_HALT_REASON.into()));
            return;
        }
        if let Some((spent_usd, cap_usd)) = budget_parked {
            self.on_scheduled_turn_settled(slug, tid, super::schedule::ScheduledTurnEnd::BudgetParked { spent_usd, cap_usd });
            self.start_queued();
            return;
        }
        self.tr_note(slug, tid, "Stopped. The worker did not answer the stop request, so Loom ended its process.");
        self.set_state(slug, tid, &Ev::TurnInterrupted);
        if self.projects.get(slug).is_some_and(|p| p.meta.status == ProjectStatus::Active && p.rt.get(tid).is_some_and(|rt| !rt.outbox.is_empty())) {
            self.dispatch_outbox(slug, tid);
        }
        self.start_queued();
    }

    /// "Mark done": the thread is resolved, and saved as resolved.
    pub(crate) fn resolve_thread(&mut self, slug: &str, tid: &str) -> Result<(), String> {
        let Some(existing) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else {
            return Err("This thread is not available.".into());
        };
        if self.is_landing(slug, tid) {
            return Err("This thread is being merged. Wait for the merge to finish.".into());
        }
        // Check whether this branch has already landed locally (or via a merged PR) before labelling
        // it "Marked done", so landed work is recorded truthfully.
        let (mut facts, _) = self.refresh_git_facts(slug, tid, &existing);
        if facts.head.is_none() && existing.branch().is_some() {
            facts.head = self.thread_head(slug, tid);
        }
        let pr_merged = existing.pr.as_ref().is_some_and(|pr| pr.state == crate::pr::PrState::Merged);
        if facts.landed || pr_merged {
            if let Some(tm) = self.thread_mut(slug, tid) {
                tm.git = facts;
                tm.git.landed = true;
            }
            self.set_state(slug, tid, &Ev::Landed);
            if let Some(pr) = existing.pr.as_ref().filter(|pr| pr.state == crate::pr::PrState::Merged)
                && let Some(ThreadState::Resolved { why, .. }) = self.thread_mut(slug, tid).map(|tm| &mut tm.state)
            {
                *why = format!("Merged PR #{} on GitHub", pr.number);
            }
        } else {
            if let Some(tm) = self.thread_mut(slug, tid) {
                tm.git = facts;
            }
            self.set_state(slug, tid, &Ev::Resolve("Marked done".into()));
        }
        let t = self.projects.get(slug).and_then(|p| p.threads.get(tid)).ok_or_else(|| "This thread is not available.".to_owned())?;
        self.store.save_thread(slug, t).map_err(|e| format!("Could not save thread {tid}: {e}"))
    }

    /// Close a thread's process off the hub thread (close can take seconds).
    pub(crate) fn close_session(&mut self, slug: &str, tid: &str) {
        let Some(mut live) = self.projects.get_mut(slug).and_then(|p| p.live.remove(tid)) else { return };
        let pgid = live.pgid;
        let tx = self.tx.clone();
        if let Some(mut s) = live.session.take() {
            std::thread::spawn(move || {
                s.close();
                let _ = tx.send(HubMsg::SessionClosed { pgid });
            });
        }
        self.expire_permissions(slug, tid);
        self.emit(UiEvent::ThreadStream { slug: slug.to_owned(), tid: tid.to_owned(), text: String::new() });
    }

    /// A permission prompt dies with its turn or its process: mark any still shown as open so the
    /// card stops offering buttons and a later launch does not mistake it for a live request.
    pub(crate) fn expire_permissions(&mut self, slug: &str, tid: &str) {
        self.tr_edit(slug, tid, Persist::Whole, |items| items.iter_mut().filter_map(|i| expire_permission(&mut i.body).then(|| i.clone())).collect());
        self.settle_transcript(slug, tid);
    }

    /// Handle a structured in-thread decision card action: resolve single/multi picks (with
    /// auto-start or inline staging), close without follow-up ("None · Mark done"), or launch /
    /// dismiss staged follow-up options later.
    pub(crate) fn handle_decision(&mut self, slug: &str, tid: &str, n: u64, op: DecisionOp) {
        match op {
            DecisionOp::Resolve { picks, launch } => self.resolve_decision(slug, tid, n, picks, launch),
            DecisionOp::CloseNone => self.close_decision_none(slug, tid, n),
            DecisionOp::StartStaged { option } => self.start_staged_decision(slug, tid, n, option),
            DecisionOp::DismissStaged { option } => self.dismiss_staged_decision(slug, tid, n, option),
        }
    }

    fn resolve_decision(&mut self, slug: &str, tid: &str, n: u64, mut picks: Vec<usize>, launch: DecisionLaunchMode) {
        if self.is_landing(slug, tid) {
            self.toast("This thread is being merged. Wait for the merge to finish.");
            return;
        }
        let meta = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| (t.state.kind(), t.kind()));
        let card = self.rt(slug, tid).and_then(|rt| {
            let open = crate::model::open_decision(&rt.items)?;
            (open.n == n).then(|| (open.status, open.question.to_owned(), open.options.to_vec(), open.multi_select, open.has_follow_ups))
        });
        let Some(((StateKind::WaitingOnYou, thread_kind), (report_status, question, options, multi_select, has_follow_ups))) = meta.zip(card) else {
            self.toast("That decision is no longer open.");
            return;
        };
        picks.retain(|&i| i < options.len());
        picks.sort_unstable();
        picks.dedup();
        if !multi_select && picks.len() > 1 { picks.truncate(1); }
        if picks.is_empty() { return; }
        let labels: Vec<&str> = picks.iter().filter_map(|&i| options.get(i).map(|o| o.label.as_str())).collect();
        let summary = labels.join(" + ");
        let resolves = has_follow_ups || (thread_kind == ThreadKind::Research && report_status == ReportStatus::Done);
        if !resolves {
            self.steer_decision(slug, tid, n, &question, &options, &picks, &summary);
            return;
        }
        let effective_launch = self.effective_decision_launch(slug, launch, &picks, &options);
        let spawned = if effective_launch == DecisionLaunchMode::AutoStart {
            self.spawn_decision_follow_ups(slug, tid, &picks, &options)
        } else {
            Vec::new()
        };
        let spawned_ids: Vec<String> = spawned.iter().map(|s| s.thread.clone()).collect();
        let pivot_to = (effective_launch == DecisionLaunchMode::AutoStart && spawned_ids.len() == 1).then(|| spawned_ids[0].clone());
        self.tr_update(slug, tid, |i| i.n == n, |b| {
            if let Item::Report(r) = b {
                r.decision = Some(DecisionResolution::Chosen { picks: picks.clone(), launch: effective_launch, spawned: spawned.clone(), dismissed: Vec::new() });
            }
        });
        self.settle_decision_state(slug, tid, format!("Decided · {}", clip(&summary, 80)));
        self.receipt(slug, tid, &question, &summary);
        self.emit(UiEvent::DecisionResolved { slug: slug.to_owned(), from_tid: tid.to_owned(), pivot_to, spawned: spawned_ids });
    }

    #[expect(clippy::too_many_arguments, reason = "helper extracts the worker-steer branch to stay within 60-line limit")]
    fn steer_decision(&mut self, slug: &str, tid: &str, n: u64, question: &str, options: &[crate::report::Choice], picks: &[usize], summary: &str) {
        let mut text = format!("Picked options: {summary}");
        if picks.len() == 1 && let Some(c) = options.get(picks[0]) {
            text = format!("Picked option {}: {}", picks[0] + 1, c.label);
            if !c.description.is_empty() { text.push_str(&format!(" ({})", c.description)); }
        }
        let single = (picks.len() == 1).then(|| picks[0]);
        self.tr_update(slug, tid, |i| i.n == n, |b| {
            if let Item::Report(r) = b {
                r.picked = single;
                r.decision = Some(DecisionResolution::Chosen { picks: picks.to_vec(), launch: DecisionLaunchMode::StageInline, spawned: Vec::new(), dismissed: Vec::new() });
            }
        });
        self.receipt(slug, tid, question, summary);
        self.send_thread_with(slug, tid, &text, SendMode::Steer);
    }

    /// Settle a thread's state after resolving or closing its decision card: research threads (and
    /// clean code threads with no unlanded changes) resolve straight to Done; code threads with
    /// unlanded changes return to `ReadyForReview`, and already-landed code threads record `Merged`
    /// just like `resolve_thread`.
    fn settle_decision_state(&mut self, slug: &str, tid: &str, reason: String) {
        let Some(existing) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        if existing.kind() == ThreadKind::Research {
            self.set_state(slug, tid, &Ev::Resolve(reason));
            return;
        }
        let (mut facts, _) = self.refresh_git_facts(slug, tid, &existing);
        if facts.head.is_none() && existing.branch().is_some() {
            facts.head = self.thread_head(slug, tid);
        }
        let pr_merged = existing.pr.as_ref().is_some_and(|pr| pr.state == crate::pr::PrState::Merged);
        if facts.landed || pr_merged {
            if let Some(tm) = self.thread_mut(slug, tid) {
                tm.git = facts;
                tm.git.landed = true;
            }
            self.set_state(slug, tid, &Ev::Landed);
            if let Some(pr) = existing.pr.as_ref().filter(|pr| pr.state == crate::pr::PrState::Merged)
                && let Some(ThreadState::Resolved { why, .. }) = self.thread_mut(slug, tid).map(|tm| &mut tm.state)
            {
                *why = format!("Merged PR #{} on GitHub", pr.number);
                self.save_thread(slug, tid);
                self.emit_threads(slug);
            }
        } else if facts.ahead > 0 || facts.dirty {
            if let Some(tm) = self.thread_mut(slug, tid) {
                tm.git = facts;
            }
            self.set_state(slug, tid, &Ev::TurnCompleted { status: ReportStatus::Done, question: None, has_changes: true, has_decision: false });
        } else {
            if let Some(tm) = self.thread_mut(slug, tid) {
                tm.git = facts;
            }
            self.set_state(slug, tid, &Ev::Resolve(reason));
        }
    }

    fn effective_decision_launch(&self, slug: &str, launch: DecisionLaunchMode, picks: &[usize], options: &[crate::report::Choice]) -> DecisionLaunchMode {
        if launch != DecisionLaunchMode::AutoStart {
            return DecisionLaunchMode::StageInline;
        }
        let wants_spawn = picks.iter().any(|&i| options.get(i).and_then(|o| o.follow_up.as_ref()).is_some());
        if !wants_spawn {
            return DecisionLaunchMode::AutoStart;
        }
        if self.projects.get(slug).is_some_and(|p| p.meta.freeze_new_threads) {
            self.toast(RELEASE_FREEZE_TOAST);
            return DecisionLaunchMode::StageInline;
        }
        if !self.accepting(slug) {
            return DecisionLaunchMode::StageInline;
        }
        DecisionLaunchMode::AutoStart
    }

    fn spawn_decision_follow_ups(&mut self, slug: &str, parent_tid: &str, indices: &[usize], options: &[crate::report::Choice]) -> Vec<DecisionSpawn> {
        let mut spawned = Vec::new();
        let Some(proj_meta) = self.projects.get(slug).map(|p| p.meta.clone()) else { return spawned };
        for &idx in indices {
            let Some(raw) = options.get(idx).and_then(|o| o.follow_up.as_ref()) else { continue };
            let item = proj_meta.place_suggestion(raw, true);
            if let Some(new_tid) = self.create_thread(slug, NewThread {
                repo: item.repo.as_deref(),
                base: item.base.as_deref(),
                kind: item.kind.as_deref().and_then(ThreadKind::parse),
                effort: item.effort.as_deref(),
                ..NewThread::new(&item.title, &item.prompt, ThreadOrigin::Suggestion)
            }) {
                if let Some(tm) = self.thread_mut(slug, &new_tid) {
                    tm.spawned_from = Some(parent_tid.to_owned());
                }
                self.save_thread(slug, &new_tid);
                self.add_done_when(slug, &new_tid, &item.done_when);
                self.add_links(slug, &new_tid, &item.after, crate::model::LinkSource::Coordinator);
                spawned.push(DecisionSpawn { option: idx, thread: new_tid });
            }
        }
        if !spawned.is_empty() {
            self.emit_threads(slug);
            self.start_queued();
        }
        spawned
    }

    fn close_decision_none(&mut self, slug: &str, tid: &str, n: u64) {
        if self.is_landing(slug, tid) {
            self.toast("This thread is being merged. Wait for the merge to finish.");
            return;
        }
        let waiting = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.state.kind() == StateKind::WaitingOnYou);
        let question = self.rt(slug, tid).and_then(|rt| {
            let open = crate::model::open_decision(&rt.items)?;
            (open.n == n).then(|| open.question.to_owned())
        });
        let Some(question) = question.filter(|_| waiting) else {
            self.toast("That decision is no longer open.");
            return;
        };
        self.tr_update(slug, tid, |i| i.n == n, |b| {
            if let Item::Report(r) = b {
                r.decision = Some(DecisionResolution::ClosedNone);
            }
        });
        self.settle_decision_state(slug, tid, "Closed without follow-up".into());
        self.receipt(slug, tid, &question, "None · Closed without follow-up");
        self.emit(UiEvent::DecisionResolved { slug: slug.to_owned(), from_tid: tid.to_owned(), pivot_to: None, spawned: Vec::new() });
    }

    fn start_staged_decision(&mut self, slug: &str, tid: &str, n: u64, option: Option<usize>) {
        if !self.accepting(slug) {
            return;
        }
        if self.projects.get(slug).is_some_and(|p| p.meta.freeze_new_threads) {
            self.toast(RELEASE_FREEZE_TOAST);
            return;
        }
        let found = self.rt(slug, tid).and_then(|rt| {
            let Item::Report(r) = &rt.items.iter().find(|i| i.n == n)?.body else { return None };
            let Some(DecisionResolution::Chosen { picks, spawned, dismissed, .. }) = &r.decision else { return None };
            let has_spawn = |idx: usize| spawned.iter().any(|s| s.option == idx);
            let targets: Vec<usize> = match option {
                Some(idx) => picks.iter().copied().filter(|&i| i == idx && !has_spawn(i) && !dismissed.contains(&i)).collect(),
                None => picks.iter().copied().filter(|&i| !has_spawn(i) && !dismissed.contains(&i)).collect(),
            };
            Some((targets, r.options.clone()))
        });
        let Some((targets, options)) = found.filter(|(t, _)| !t.is_empty()) else {
            self.toast("That staged follow-up is no longer pending.");
            return;
        };
        let created = self.spawn_decision_follow_ups(slug, tid, &targets, &options);
        if created.is_empty() {
            self.toast("Could not start the staged follow-up thread.");
            return;
        }
        let spawned_ids: Vec<String> = created.iter().map(|s| s.thread.clone()).collect();
        self.tr_update(slug, tid, |i| i.n == n, |b| {
            if let Item::Report(TurnReport { decision: Some(DecisionResolution::Chosen { spawned, .. }), .. }) = b {
                for item in &created {
                    if !spawned.iter().any(|s| s.option == item.option) {
                        spawned.push(item.clone());
                    }
                }
            }
        });
        self.emit(UiEvent::DecisionResolved { slug: slug.to_owned(), from_tid: tid.to_owned(), pivot_to: None, spawned: spawned_ids });
    }

    fn dismiss_staged_decision(&mut self, slug: &str, tid: &str, n: u64, option: usize) {
        let mut changed = false;
        self.tr_update(slug, tid, |i| i.n == n, |b| {
            if let Item::Report(TurnReport { decision: Some(DecisionResolution::Chosen { picks, spawned, dismissed, .. }), .. }) = b
                && picks.contains(&option)
                && !spawned.iter().any(|s| s.option == option)
                && !dismissed.contains(&option)
            {
                dismissed.push(option);
                changed = true;
            }
        });
        if !changed {
            self.toast("That staged follow-up is no longer pending.");
        }
    }

    /// Answer a thread's decision card with one of its options. The pick goes to the thread as the
    /// user's own message (so it reads the same in the transcript as a typed answer) and the card
    /// records it. A card that is no longer open is refused, never answered twice.
    pub(crate) fn answer_decision(&mut self, slug: &str, tid: &str, n: u64, pick: usize) {
        let waiting = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.state.kind() == StateKind::WaitingOnYou);
        let card = self.rt(slug, tid).and_then(|rt| {
            let open = crate::model::open_decision(&rt.items)?;
            (open.n == n).then(|| (open.question.to_owned(), open.options.to_vec()))
        });
        let Some(card) = card.filter(|_| waiting) else {
            self.toast("That question is no longer open.");
            return;
        };
        let (question, options) = card;
        let Some(choice) = options.get(pick) else { return };
        let mut text = format!("Picked option {}: {}", pick + 1, choice.label);
        if !choice.description.is_empty() {
            text.push_str(&format!(" ({})", choice.description));
        }
        self.tr_update(slug, tid, |i| i.n == n, |b| {
            if let Item::Report(TurnReport { picked, .. }) = b {
                *picked = Some(pick);
            }
        });
        self.receipt(slug, tid, &question, &choice.label);
        self.send_thread_with(slug, tid, &text, SendMode::Steer);
    }

    /// Keep an answered question in the conversation as a one-line receipt: the card itself
    /// leaves the queue, and the coordinator's "pick an option" line would otherwise point at
    /// nothing.
    fn receipt(&mut self, slug: &str, tid: &str, question: &str, answer: &str) {
        self.conv_push(slug, ConvBody::DecisionReceipt { text: answer.trim().to_owned(), thread: tid.to_owned(), asked: question.trim().to_owned() });
    }

    pub(crate) fn answer_permission(&mut self, slug: &str, tid: &str, req: &str, choice: PermChoice) -> Result<(), String> {
        let cwd = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| t.cwd.clone()).unwrap_or_default();
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { return Err("That request is no longer open.".into()) };
        if !live.rules.contains_key(req) {
            return Err("That request was already answered.".into());
        }
        let reach = live.scopes.get(req).cloned().unwrap_or(ScopeReach::Inside);
        // A grant is only ever as wide as the guard says: refuse it and keep the card open.
        if choice == PermChoice::AllowOutside && reach.grant().is_none() {
            return Err((if reach.is_always_ask() { "Loom always asks for this request. Allow it once or deny it." } else { "This request stays inside the worktree. Use Always allow in this project." }).into());
        }
        if choice == PermChoice::AllowInProject && !reach.is_inside() {
            return Err("This request reaches outside the worktree, so it cannot be allowed for the whole project.".into());
        }
        if choice == PermChoice::AllowSession && !reach.is_inside() {
            return Err("This request reaches outside the worktree, so it cannot be allowed for the whole thread.".into());
        }
        let Some(tool) = live.rules.remove(req) else { return Err("That request was already answered.".into()) };
        live.scopes.remove(req);
        let (decision, status, deny_note) = match choice {
            PermChoice::AllowOnce => (Decision::Allow, ReqStatus::Allowed, None),
            // "Allow for this thread" allows the whole tool: `allowed_tools` persists it in Loom, and
            // pi routes every call through Loom's gate.
            PermChoice::AllowSession => (Decision::Allow, ReqStatus::AllowedSession, None),
            // Project rules answer each call once, so the next call is classified again.
            PermChoice::AllowInProject => (Decision::Allow, ReqStatus::AllowedProject, None),
            PermChoice::AllowOutside => (Decision::Allow, ReqStatus::AllowedOutside, None),
            PermChoice::Deny(note) => {
                let note = note.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
                let message = match (&note, reach.is_inside()) {
                    (None, true) => "The user denied this request.".into(),
                    (Some(n), true) => format!("The user denied this request: {n}"),
                    // Say why, so the worker changes course instead of retrying the same call.
                    (None, false) => format!("The user denied this request. {} Keep your work inside your worktree at {cwd} and do not retry this call; if you cannot finish without it, say so in your report.", reach.reason()),
                    (Some(n), false) => format!("The user denied this request: {n} {} Keep your work inside your worktree at {cwd} and do not retry this call; if you cannot finish without it, say so in your report.", reach.reason()),
                };
                (Decision::Deny { message: Some(message) }, ReqStatus::Denied, note)
            }
        };
        let denied = status == ReqStatus::Denied;
        let answered = self.answer_request(slug, tid, req, (decision, status, deny_note), |hub| {
            if status == ReqStatus::AllowedSession {
                if let Some(t) = hub.thread_mut(slug, tid).filter(|t| !t.allowed_tools.iter().any(|x| x.eq_ignore_ascii_case(&tool))) {
                    t.allowed_tools.push(tool);
                }
                hub.save_thread(slug, tid);
            } else if matches!(status, ReqStatus::AllowedProject | ReqStatus::AllowedOutside) {
                hub.keep_grant(slug, &tool, reach.grant().filter(|_| status == ReqStatus::AllowedOutside));
            }
        })
        .map_err(|e| format!("Could not answer the request: {e}"));
        if denied && answered.is_ok() {
            self.note_denial(slug, tid);
        }
        answered
    }

    /// The tail both answer paths share: hand the decision to the session, mark the card
    /// with the status (and replace its text when one is given), run `then`, and step the thread
    /// when that was its last open request.
    fn answer_request(&mut self, slug: &str, tid: &str, req: &str, (decision, status, text): (Decision, ReqStatus, Option<String>), then: impl FnOnce(&mut Self)) -> Result<(), String> {
        let live = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)).ok_or("no session")?;
        live.session.as_mut().ok_or("no session")?.answer_permission(req, decision).map_err(|e| e.to_string())?;
        let still_open = !live.rules.is_empty();
        self.tr_update(slug, tid, |i| is_request(i, req), |b| {
            if let Item::Permission(PermissionAsk { status: s, text: t, .. }) = b {
                *s = status;
                if let Some(x) = text {
                    *t = x;
                }
            }
        });
        then(self);
        if !still_open {
            self.set_state(slug, tid, &Ev::PermissionAnswered);
        }
        Ok(())
    }

    /// Save a project rule chosen on a permission card: the tool (no grant), or the outside grant.
    fn keep_grant(&mut self, slug: &str, tool: &str, grant: Option<&crate::scope::OutsideGrant>) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        match grant {
            Some(g) if !p.meta.outside_grants.iter().any(|have| have.covers(g)) => p.meta.outside_grants.push(g.clone()),
            Some(_) => return,
            None if !p.meta.always_allow_tools.iter().any(|t| t.eq_ignore_ascii_case(tool)) => p.meta.always_allow_tools.push(tool.to_owned()),
            None => return,
        }
        let meta = p.meta.clone();
        self.save_project(slug);
        self.emit(UiEvent::Project(meta));
    }

    /// The open `AskUserQuestion` request of a thread, if any.
    pub(crate) fn open_question(&self, slug: &str, tid: &str) -> Option<String> {
        let live = self.projects.get(slug)?.live.get(tid)?;
        live.rules.iter().find(|(_, tool)| tool.as_str() == "AskUserQuestion").map(|(req, _)| req.clone())
    }

    /// Answer a thread's question card. `answers` maps each question's text to the chosen
    /// label(s) or the user's own words; `None` is Skip (the worker is told to use its judgment).
    pub(crate) fn answer_question(&mut self, slug: &str, tid: &str, req: &str, answers: Option<Vec<(String, String)>>) {
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else {
            self.toast("That question is no longer open.");
            return;
        };
        if live.rules.get(req).is_none_or(|t| t != "AskUserQuestion") {
            self.toast("That question was already answered.");
            return;
        }
        live.rules.remove(req);
        let (decision, status, shown) = match &answers {
            Some(a) => {
                let map: serde_json::Map<String, serde_json::Value> = a.iter().map(|(q, v)| (q.clone(), serde_json::Value::String(v.clone()))).collect();
                (Decision::Answer { answers: serde_json::Value::Object(map) }, ReqStatus::Answered, crate::questions::summary(a))
            }
            None => (Decision::Deny { message: Some("The user skipped this question. Proceed with your best judgment and say in your report what you assumed.".into()) }, ReqStatus::Skipped, String::new()),
        };
        let asked = answers.as_ref().map(|a| a.iter().map(|(q, _)| q.trim()).filter(|q| !q.is_empty()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        let picked = if status == ReqStatus::Skipped { "Skipped".to_owned() } else { shown.replace('\n', "; ") };
        if let Err(e) = self.answer_request(slug, tid, req, (decision, status, Some(shown)), |hub| hub.receipt(slug, tid, &asked, &picked)) {
            self.toast(format!("Could not answer the question: {e}"));
        }
    }

    /// A message typed in the thread composer while a question card is open answers it, in the
    /// user's own words, instead of being sent as a separate message. Returns true when it did.
    pub(crate) fn answer_question_with_text(&mut self, slug: &str, tid: &str, text: &str) -> bool {
        let text = text.trim();
        let Some(req) = self.open_question(slug, tid).filter(|_| !text.is_empty()) else { return false };
        let questions = self
            .rt(slug, tid)
            .and_then(|rt| {
                rt.items.iter().find_map(|i| {
                    if let Item::Permission(PermissionAsk { id, detail, .. }) = &i.body && *id == req {
                        serde_json::from_str::<serde_json::Value>(detail).ok()
                    } else {
                        None
                    }
                })
            })
            .map(|v| crate::questions::parse(&v))
            .unwrap_or_default();
        let answers: Vec<(String, String)> = if questions.is_empty() { vec![(String::new(), text.to_owned())] } else { questions.iter().map(|q| (q.question.clone(), text.to_owned())).collect() };
        self.answer_question(slug, tid, &req, Some(answers));
        true
    }

    pub(crate) fn set_thread_model(&mut self, slug: &str, tid: &str, model: String, effort: String) {
        let Some((cur_model, cur_effort, read_only)) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| (t.model.clone(), t.effort.clone(), t.read_only())) else { return };
        if read_only {
            return;
        }
        // Runnable thread: if mid-turn or preparing, hold the choice in `pending_model` and apply
        // when the turn finishes (or on the next start if the turn fails or stops). Picking the
        // currently running model and effort clears any queued switch.
        let busy = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.in_turn || l.preparing);
        if busy {
            if let Some(t) = self.thread_mut(slug, tid) {
                t.pending_model = (model != cur_model || effort != cur_effort).then_some(PendingModel { model, effort });
                t.model_notice = None;
            }
            self.save_thread(slug, tid);
            self.emit_threads(slug);
            return;
        }
        // Alive and idle: switch live in place, or close the idle process on error so the next turn
        // resumes with the new effort/model.
        let mut switched_live = false;
        let mut should_close = false;
        let live = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid));
        if let Some(live) = live
            && let Some(s) = live.session.as_mut()
            && s.is_alive()
        {
            let res = s.set_model(&model).and_then(|()| Effort::parse(&effort).ok_or_else(|| anyhow::anyhow!("unknown thinking level: {effort}")).and_then(|e| s.set_thinking_level(e)));
            if res.is_ok() {
                live.requested_effort = (!effort.is_empty()).then(|| effort.clone());
                switched_live = true;
            } else {
                should_close = true;
            }
        }
        if let Some(t) = self.thread_mut(slug, tid) {
            t.ensure_initial_route();
            t.pending_model = None;
            t.model_notice = None;
            if model != cur_model || effort != cur_effort {
                t.routed_by = crate::model::RoutedBy::User;
            }
            if !t.model.is_empty() && t.model_trail.last() != Some(&t.model) {
                t.model_trail.push(t.model.clone());
            }
            t.model = model.clone();
            t.effort = effort;
            if let Some(rk) = t.resume_key.as_mut() {
                rk.model = t.model.clone();
                rk.effort = t.effort.clone();
            }
            if !switched_live && t.model_trail.last() != Some(&model) {
                t.model_trail.push(model);
            }
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        if should_close {
            self.close_session(slug, tid);
        }
    }

    /// Force-stop an active turn and resume the thread immediately on `model` / `effort`,
    /// preserving session history, worktree state, and turn provenance.
    fn kill_in_turn_and_switch_model(&mut self, slug: &str, tid: &str, t: &ThreadMeta, model: String, effort: String, display: &str) {
        if let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) {
            let pgid = live.pgid;
            if live.session.as_mut().is_some_and(|s| s.is_alive()) {
                loom_engine::proc::signal_group(pgid, libc::SIGTERM);
            }
        }
        self.close_session(slug, tid);
        self.tr_edit(slug, tid, Persist::Whole, |items| {
            items.iter_mut().filter_map(|i| {
                if let Item::Tool(ToolCall { status: s @ ToolStatus::Running, .. }) = &mut i.body {
                    *s = ToolStatus::Interrupted;
                    Some(i.clone())
                } else {
                    None
                }
            }).collect()
        });
        self.refresh_git_on_end(slug, tid, t);
        if let Some(tm) = self.thread_mut(slug, tid) {
            tm.ensure_initial_route();
            tm.turns += 1;
            if tm.autopilot_state.stage.is_active() {
                tm.autopilot_state.deactivate();
            }
            tm.pending_model = None;
            tm.model_notice = None;
            if !tm.model.is_empty() && tm.model_trail.last() != Some(&tm.model) {
                tm.model_trail.push(tm.model.clone());
            }
            tm.model = model.clone();
            tm.effort = effort.clone();
            if let Some(rk) = tm.resume_key.as_mut() {
                rk.model = tm.model.clone();
                rk.effort = tm.effort.clone();
            }
            tm.routed_by = crate::model::RoutedBy::User;
            if tm.model_trail.last() != Some(&model) {
                tm.model_trail.push(model);
            }
            if !t.started && t.turns == 0 {
                tm.reseed = true;
            }
        }
        self.set_state(slug, tid, &Ev::TurnInterrupted);
        if let Some(tm) = self.thread_mut(slug, tid) {
            tm.coord_pending = t.coord_pending;
            tm.user_driven = t.user_driven;
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        self.tr_note(slug, tid, format!("Stopped turn and switched to {display} ({effort} effort). Resuming…"));
        self.checkpoint(slug, tid, CheckpointKind::Turn, &format!("Stopped before it finished: switched to {display}"));
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("switched to {display}") });
        if self.rt(slug, tid).is_some_and(|rt| rt.outbox.is_empty()) {
            let msg = format!("Your last turn was stopped to switch to {display} ({effort} effort). Check the state of your work (files, branch) and continue where you left off.");
            self.send_to_thread(slug, tid, &msg);
        } else {
            self.dispatch_outbox(slug, tid);
        }
        self.start_queued();
    }

    pub(crate) fn force_stop_and_switch_thread_model(&mut self, slug: &str, tid: &str, model: String, effort: String) {
        if !self.accepting(slug) {
            return;
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else {
            self.toast(THREAD_GONE);
            return;
        };
        if t.read_only() {
            self.toast("This thread is read-only.");
            return;
        }
        if self.is_landing(slug, tid) {
            self.toast("This thread is being merged. Wait for the merge to finish.");
            return;
        }
        if self.handoff_preparing(slug, tid) {
            self.toast("A handoff of this thread is being prepared.");
            return;
        }
        if self.awaits_answer(slug, tid) || (t.state.kind() == StateKind::WaitingOnYou && t.state.park().is_none()) {
            self.toast("Answer or deny the open request before force-stopping to switch models.");
            return;
        }
        let effort = if effort.trim().is_empty() { t.effort.clone() } else { effort };
        let display = loom_engine::model_display(&t.provider, &model);
        let (in_turn, preparing) = self.projects.get(slug).and_then(|p| p.live.get(tid)).map_or((false, false), |l| (l.in_turn, l.preparing));
        if preparing && !in_turn {
            if let Some(tm) = self.thread_mut(slug, tid) {
                apply_pending_model_to(tm, &PendingModel { model, effort: effort.clone() });
                tm.pending_model = None;
            }
            self.save_thread(slug, tid);
            self.emit_threads(slug);
            self.tr_note(slug, tid, format!("Switched to {display} ({effort} effort) before starting."));
            return;
        }
        if !in_turn {
            if t.state.park().is_some() {
                self.switch_parked_model(slug, tid, model, effort);
            } else if matches!(t.state, ThreadState::Stopped { .. } | ThreadState::Failed { .. }) {
                self.set_thread_model(slug, tid, model, effort);
                self.resume_thread(slug, tid);
            } else {
                self.set_thread_model(slug, tid, model, effort);
                self.toast(format!("Turn already finished; thread is now on {display}."));
            }
            return;
        }
        self.kill_in_turn_and_switch_model(slug, tid, &t, model, effort, &display);
    }

    /// Switch a limit-parked thread to a new model/effort in place (reusing `set_thread_model`)
    /// and resume it from the park (reusing `resume_from_park`).
    pub(crate) fn switch_parked_model(&mut self, slug: &str, tid: &str, model: String, effort: String) {
        if !self.accepting(slug) {
            return;
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else {
            self.toast(THREAD_GONE);
            return;
        };
        if t.read_only() {
            self.toast(format!("This thread ran on {} and is read-only, so its model cannot change.", t.provider));
            return;
        }
        if t.state.park().is_none() {
            self.toast("This thread is not parked on a usage limit.");
            return;
        }
        let target_effort = if effort.trim().is_empty() { t.effort.clone() } else { effort };
        let display = loom_engine::model_display(&t.provider, &model);
        self.set_thread_model(slug, tid, model, target_effort);
        let nudge = format!("Switched to {display}. Continue where you left off.");
        self.resume_from_park(slug, tid, false, Some(nudge));
    }

    // ---- the event stream -------------------------------------------------------------------

    fn on_agent_model_changed(&mut self, slug: &str, tid: &str, model: String, thinking_level: Option<String>, available_levels: Vec<String>) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let requested = p.live.get(tid).and_then(|l| l.requested_effort.clone());
        let mut changed = false;
        if let Some(t) = p.threads.get_mut(tid) {
            if !model.is_empty() {
                if t.model != model {
                    t.model = model.clone();
                    changed = true;
                }
                if t.model_trail.last() != Some(&model) {
                    t.model_trail.push(model.clone());
                    changed = true;
                }
            }
            if !available_levels.is_empty() && t.thinking_levels != available_levels {
                t.thinking_levels = available_levels;
                changed = true;
            }
            if let Some(level) = thinking_level {
                if t.effort != level {
                    t.effort = level.clone();
                    changed = true;
                }
                if let Some(wanted) = requested.as_deref()
                    && wanted != level
                    && !t.thinking_levels.is_empty()
                    && !t.thinking_levels.iter().any(|l| l == wanted)
                {
                    let notice = format!("Effort set to {level}: {} has no {wanted}.", loom_engine::model_display(&t.provider, &t.model));
                    if t.model_notice.as_deref() != Some(notice.as_str()) {
                        t.model_notice = Some(notice);
                        changed = true;
                    }
                }
            }
            if let Some(rk) = t.resume_key.as_mut()
                && (rk.model != t.model || rk.effort != t.effort)
            {
                rk.model = t.model.clone();
                rk.effort = t.effort.clone();
                changed = true;
            }
        }
        if changed {
            self.save_thread(slug, tid);
            self.emit_threads(slug);
        }
    }

    fn on_agent_permission_requested(&mut self, slug: &str, tid: &str, req: String, tool: String, input: serde_json::Value) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let Some(live) = p.live.get_mut(tid) else { return };
        if tool == "AskUserQuestion" {
            live.rules.insert(req.clone(), tool.clone());
            let questions = input.get("questions").cloned().unwrap_or_else(|| serde_json::json!([]));
            let first = crate::questions::parse(&questions).first().map(|q| q.question.clone()).unwrap_or_default();
            self.tr_push(slug, tid, Item::Permission(PermissionAsk { text: String::new(), tool, id: req, status: ReqStatus::Open, detail: questions.to_string(), scope: None, review: None }));
            self.set_state(slug, tid, &Ev::QuestionAsked { question: first });
            return;
        }
        if live.loop_guard.observe(&tool, &input) {
            let why = crate::autopilot::loop_block_reason(&tool);
            if let Some(s) = live.session.as_mut() {
                let _ = s.answer_permission(&req, Decision::Deny { message: Some(why.clone()) });
            }
            let detail = permission_detail(&tool, &input);
            self.tr_push(slug, tid, Item::Permission(PermissionAsk { text: why, tool, id: req, status: ReqStatus::Denied, detail, scope: None, review: None }));
            self.note_denial(slug, tid);
            return;
        }
        let cwd = p.threads.get(tid).map(|t| PathBuf::from(&t.cwd)).unwrap_or_default();
        let home = crate::scope::home_dir();
        let reach = crate::scope::reach_of_with_roots(&tool, &input, &cwd, &home, &live.read_roots, &live.write_roots);
        let detail = permission_detail(&tool, &input);
        let perm_mode = p.meta.effective(&self.cfg.project_defaults()).permission_mode;
        let policy = p.meta.permission_policy.clone();
        if self.apply_policy_layers(slug, tid, perm_mode, &policy, &req, &tool, &detail, &input, &reach) { return; }
        let Some(p) = self.projects.get_mut(slug) else { return };
        let Some(live) = p.live.get_mut(tid) else { return };
        if let Some(decision) = permission_mode_decision(perm_mode, &tool, &reach) {
            let denied = matches!(decision, Decision::Deny { .. });
            if let Some(s) = live.session.as_mut() { let _ = s.answer_permission(&req, decision); }
            if denied { self.note_denial(slug, tid); }
            return;
        }
        let by_rule = rule_auto_allow_status(p.threads.get(tid), &p.meta, (&live.read_roots, &live.write_roots), &tool, &input, &reach);
        if let Some(status) = by_rule && live.session.as_mut().is_some_and(|s| s.answer_permission(&req, Decision::Allow).is_ok()) {
            self.tr_push(slug, tid, Item::Permission(PermissionAsk { text: String::new(), tool, id: req, status, detail, scope: Some(reach), review: None }));
            return;
        }
        if perm_mode == PermissionMode::DontAsk {
            if let Some(s) = live.session.as_mut() { let _ = s.answer_permission(&req, Decision::Deny { message: Some("Denied automatically in dontAsk mode.".into()) }); }
            self.note_denial(slug, tid);
            return;
        }
        if policy.reviewer_enabled && reach.is_inside() {
            self.launch_perm_review(slug, tid, req, tool, input, detail, reach, &policy);
            return;
        }
        self.open_permission_ask(slug, tid, req, tool, detail, reach, String::new(), None);
    }

    #[expect(clippy::too_many_arguments, reason = "evaluates Layer 0 non-negotiable floor and Layer 1 deterministic policy")]
    fn apply_policy_layers(&mut self, slug: &str, tid: &str, perm_mode: PermissionMode, policy: &crate::perm_review::PermissionPolicy, req: &str, tool: &str, detail: &str, input: &serde_json::Value, reach: &ScopeReach) -> bool {
        if let Some(why) = crate::perm_review::layer0_floor(tool, input, reach) {
            let eff_reach = if reach.is_always_ask() { reach.clone() } else { ScopeReach::AlwaysAsk { reason: why } };
            self.escalate_or_deny_mode(slug, tid, perm_mode, req.to_owned(), tool.to_owned(), detail.to_owned(), eff_reach, String::new(), None);
            return true;
        }
        if let Some(l1) = crate::perm_review::layer1_eval(policy, tool, detail, input, reach) {
            let meta = crate::perm_review::PermReviewMeta { layer: 1, ..Default::default() };
            match l1 {
                crate::perm_review::Layer1Verdict::Block(why) => { self.settle_policy_perm(slug, tid, req.to_owned(), tool.to_owned(), detail.to_owned(), reach.clone(), ReqStatus::BlockedPolicy, why, meta); return true; }
                crate::perm_review::Layer1Verdict::Ask(why) => { self.escalate_or_deny_mode(slug, tid, perm_mode, req.to_owned(), tool.to_owned(), detail.to_owned(), reach.clone(), why, Some(meta)); return true; }
                crate::perm_review::Layer1Verdict::Allow(why) if perm_mode != PermissionMode::Plan => { self.settle_policy_perm(slug, tid, req.to_owned(), tool.to_owned(), detail.to_owned(), reach.clone(), ReqStatus::AllowedRule, why, meta); return true; }
                crate::perm_review::Layer1Verdict::Allow(_) => {}
            }
        }
        false
    }

    #[expect(clippy::too_many_arguments, reason = "settles a policy allow or block into the session and transcript")]
    fn settle_policy_perm(&mut self, slug: &str, tid: &str, req: String, tool: String, detail: String, reach: ScopeReach, status: ReqStatus, why: String, meta: crate::perm_review::PermReviewMeta) {
        let block = status == ReqStatus::BlockedPolicy;
        let dec = if block { Decision::Deny { message: Some(why.clone()) } } else { Decision::Allow };
        let ok = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)).and_then(|l| l.session.as_mut()).is_some_and(|s| s.answer_permission(&req, dec).is_ok());
        if ok || block {
            self.tr_push(slug, tid, Item::Permission(PermissionAsk { text: why, tool, id: req, status, detail, scope: Some(reach), review: Some(meta) }));
        }
        if block { self.note_denial(slug, tid); }
    }

    #[expect(clippy::too_many_arguments, reason = "handles Plan/DontAsk auto-deny or opens an escalated ask")]
    fn escalate_or_deny_mode(&mut self, slug: &str, tid: &str, perm_mode: PermissionMode, req: String, tool: String, detail: String, reach: ScopeReach, why: String, meta: Option<crate::perm_review::PermReviewMeta>) {
        let msg = match perm_mode {
            PermissionMode::Plan => Some("This project is in plan mode; only read-only tools inside the worktree are allowed."),
            PermissionMode::DontAsk => Some("Denied automatically in dontAsk mode."),
            PermissionMode::Auto | PermissionMode::AcceptEdits | PermissionMode::Manual => None,
        };
        if let Some(m) = msg {
            if let Some(s) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)).and_then(|l| l.session.as_mut()) { let _ = s.answer_permission(&req, Decision::Deny { message: Some(m.into()) }); }
            self.note_denial(slug, tid);
        } else {
            self.open_permission_ask(slug, tid, req, tool, detail, reach, why, meta);
        }
    }

    #[expect(clippy::too_many_arguments, reason = "permission ask opening needs request metadata and optional reviewer rationale")]
    fn open_permission_ask(&mut self, slug: &str, tid: &str, req: String, tool: String, detail: String, reach: ScopeReach, text: String, review: Option<crate::perm_review::PermReviewMeta>) {
        if let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) {
            live.rules.insert(req.clone(), tool.clone());
            live.scopes.insert(req.clone(), reach.clone());
        }
        let ask_phrase = permission_reason(&tool, &detail);
        self.tr_push(slug, tid, Item::Permission(PermissionAsk { text, tool: tool.clone(), id: req, status: ReqStatus::Open, detail, scope: Some(reach), review }));
        self.set_state(slug, tid, &Ev::PermissionAsked { tool, ask: ask_phrase });
    }

    #[expect(clippy::too_many_arguments, reason = "launching off-actor permission review needs full request context")]
    fn launch_perm_review(&mut self, slug: &str, tid: &str, req: String, tool: String, input: serde_json::Value, detail: String, reach: ScopeReach, policy: &crate::perm_review::PermissionPolicy) {
        if !reach.is_inside() { return self.open_permission_ask(slug, tid, req, tool, detail, reach, String::new(), None); }
        let now = self.now();
        let Some(p) = self.projects.get(slug) else { return };
        let t = p.threads.get(tid);
        let prov_id = t.map(|t| t.provider.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| "pi".into());
        let (worker_model, goal, cwd, project_env) = (t.map(|t| t.model.clone()).unwrap_or_default(), t.map(|t| t.title.clone()).unwrap_or_default(), t.map(|t| PathBuf::from(&t.cwd)).unwrap_or_default(), p.meta.env.clone());
        let fail_meta = Some(crate::perm_review::PermReviewMeta { layer: 2, ..Default::default() });
        let Ok(provider) = self.provider_for(&prov_id) else {
            return self.open_permission_ask(slug, tid, req, tool, detail, reach, "Reviewer unavailable — failed closed to Ask.".into(), fail_meta);
        };
        let probe_models = self.probes.iter().find(|pr| pr.provider == prov_id).map(|pr| pr.models.as_slice()).unwrap_or(&[]);
        let model = crate::perm_review::pick_reviewer_model(&worker_model, probe_models);
        let sys_file = self.store.thread_dir(slug, tid).join("perm-reviewer-system.md");
        if self.store.write_atomic(&sys_file, crate::perm_review::SYSTEM_PROMPT.as_bytes()).is_err() {
            return self.open_permission_ask(slug, tid, req, tool, detail, reach, "Could not prepare reviewer — failed closed to Ask.".into(), fail_meta);
        }
        let Some(prompt) = crate::perm_review::build_prompt(policy.preset, &goal, &tool, &input, &reach, &policy.guardrail_note) else { return self.open_permission_ask(slug, tid, req, tool, detail, reach, "Tool input exceeded the reviewer size limit — escalated to Ask.".into(), fail_meta); };
        let mut env = crate::model::merged_env(&self.cfg.env, &project_env);
        env.extend([("LOOM_ROLE".into(), "permission_reviewer".into()), ("LOOM_PROJECT".into(), slug.to_owned()), ("LOOM_THREAD_ID".into(), tid.to_owned())]);
        let cancel: PermCancelSlot = Arc::new(Mutex::new((false, None)));
        let label = format!("Reviewing {} against {} policy", crate::activity::tool_label(&tool), policy.preset.label());
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { return };
        live.perm_review_seq += 1;
        let seq = live.perm_review_seq;
        live.perm_reviews.insert(req.clone(), PendingPermReview { seq, provider: prov_id, model: model.clone(), tool, detail, input, reach, started_unix: now, label, cancel: cancel.clone() });
        self.emit_activity(slug);
        let spec = loom_engine::Oneshot { cwd, prompt, system_prompt_file: Some(sys_file), json_schema: Some(crate::perm_review::RESPONSE_SCHEMA.to_owned()), model, effort: Some(loom_engine::Effort::Off), tools: Vec::new(), max_tool_turns: None, env, max_budget_usd: self.cfg.max_budget_usd, timeout_secs: crate::perm_review::REVIEW_TIMEOUT_SECS };
        let (tx, slug_s, tid_s, req_s) = (self.tx.clone(), slug.to_owned(), tid.to_owned(), req);
        let _ = std::thread::Builder::new().name(format!("loom-perm-{tid}")).spawn(move || {
            let t0 = std::time::Instant::now();
            let mut on_spawn = |c: Arc<dyn Cancel>| { let mut g = cancel.lock().unwrap_or_else(|e| e.into_inner()); if g.0 { c.cancel(); } g.1 = Some(c); };
            let result = provider.oneshot(&spec, &mut |_| {}, &mut on_spawn).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::PermReviewDone { slug: slug_s, tid: tid_s, req: req_s, seq, duration_ms: t0.elapsed().as_millis() as u64, result });
        });
    }

    pub(crate) fn on_perm_review_done(&mut self, slug: &str, tid: &str, req: &str, seq: u64, duration_ms: u64, result: Result<TurnEnd, String>) {
        let now = self.now();
        let Some(p) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)).filter(|l| l.perm_reviews.get(req).is_some_and(|r| r.seq == seq)).and_then(|l| l.perm_reviews.remove(req)) else { return };
        self.emit_activity(slug);
        let cost_usd = result.as_ref().ok().and_then(|end| {
            let cost = end.usage.cost_total_usd;
            let row = crate::usage::row(now, "permission_review", Some(tid), &p.provider, &p.model, &end.usage, cost).with_telemetry(Some("off"), Some(duration_ms), Some(crate::model::RoutedBy::Default)).with_phase(Some(TurnPhase::PermissionReview));
            let _ = self.store.append_usage(slug, &row);
            self.emit_usage(slug);
            cost
        });
        let fail_msg = |s: &str| if s.to_ascii_lowercase().contains("time") { "Reviewer timed out after 4 s — failed closed to Ask." } else { "Reviewer failed — failed closed to Ask." }.to_owned();
        let (mut verdict, mut reason) = match result {
            Ok(end) if matches!(end.reason, EndReason::Completed) => crate::perm_review::parse_verdict(end.structured.as_ref(), &end.final_text).unwrap_or_else(|| (crate::perm_review::ReviewVerdict::Ask, "Reviewer returned an unreadable verdict — failed closed to Ask.".into())),
            Ok(end) => (crate::perm_review::ReviewVerdict::Ask, fail_msg(&match end.reason { EndReason::Error(e) => e, EndReason::UsageLimit { .. } => "usage limit".into(), EndReason::Completed | EndReason::Interrupted => "interrupted".into() })),
            Err(e) => (crate::perm_review::ReviewVerdict::Ask, fail_msg(&e)),
        };
        let Some((perm_mode, policy)) = self.projects.get(slug).map(|pr| (pr.meta.effective(&self.cfg.project_defaults()).permission_mode, pr.meta.permission_policy.clone())) else { return };
        if self.apply_policy_layers(slug, tid, perm_mode, &policy, req, &p.tool, &p.detail, &p.input, &p.reach) { return; }
        let meta = crate::perm_review::PermReviewMeta { layer: 2, model: p.model, duration_ms, cost_usd };
        if matches!(perm_mode, PermissionMode::Plan | PermissionMode::DontAsk) {
            return self.escalate_or_deny_mode(slug, tid, perm_mode, req.to_owned(), p.tool, p.detail, p.reach, reason, Some(meta));
        }
        if verdict == crate::perm_review::ReviewVerdict::Allow && (!policy.reviewer_enabled || !p.reach.is_inside() || crate::perm_review::input_exceeds_review_limit(&p.input)) {
            (verdict, reason) = (crate::perm_review::ReviewVerdict::Ask, "Current policy requires manual approval — escalated to Ask.".into());
        }
        match verdict {
            crate::perm_review::ReviewVerdict::Allow => self.settle_policy_perm(slug, tid, req.to_owned(), p.tool, p.detail, p.reach, ReqStatus::AllowedAi, reason, meta),
            crate::perm_review::ReviewVerdict::Block => self.settle_policy_perm(slug, tid, req.to_owned(), p.tool, p.detail, p.reach, ReqStatus::BlockedPolicy, format!("Blocked by AI permission reviewer: {reason}"), meta),
            crate::perm_review::ReviewVerdict::Ask => self.open_permission_ask(slug, tid, req.to_owned(), p.tool, p.detail, p.reach, reason, Some(meta)),
        }
    }

    fn on_agent_turn_ended(&mut self, slug: &str, tid: &str, reason: EndReason, final_text: String, usage: Option<loom_engine::TurnUsage>) {
        let (now, mono_now) = (self.now(), self.clock.monotonic());
        let Some(p) = self.projects.get_mut(slug) else { return };
        let Some(live) = p.live.get_mut(tid) else { return };
        let duration_ms = live
            .turn_started_mono
            .take()
            .map(|started| mono_now.saturating_duration_since(started).as_millis() as u64)
            .or_else(|| (live.turn_started > 0).then(|| (now - live.turn_started).max(0) as u64 * 1000));
        let turn_phase = p.rt.get(tid).and_then(|rt| rt.telemetry.phase).unwrap_or(TurnPhase::Worker);
        let mut recorded_cost = None;
        if let Some(u) = &usage {
            let Some(t) = p.threads.get_mut(tid) else { return };
            let cost = crate::usage::cost_delta(&mut t.cost_checkpoint_usd, u.cost_total_usd);
            recorded_cost = cost;
            live.session_cost_usd += cost.unwrap_or(0.0);
            let row = crate::usage::row(now, "thread", Some(tid), &t.provider, &t.model, u, cost)
                .with_telemetry(Some(&t.effort), duration_ms, Some(t.routed_by))
                .with_phase(Some(turn_phase));
            let _ = self.store.append_usage(slug, &row);
        }
        if let Some(rt) = p.rt.get_mut(tid) {
            rt.telemetry.last_duration_ms = duration_ms.unwrap_or(0);
            rt.telemetry.last_cost_usd = recorded_cost;
        }
        if live.turn_started > 0 {
            let secs = (now - live.turn_started).max(0);
            if let Some(t) = p.threads.get_mut(tid) {
                t.work_secs += secs;
            }
        }
        live.in_turn = false;
        live.loop_guard.reset();
        live.denials.reset();
        live.stop_deadline = None;
        live.pending_turns = if matches!(reason, EndReason::Interrupted) { 0 } else { live.pending_turns.saturating_sub(1) };
        let mono_after = self.clock.monotonic();
        live.gap_since = (live.pending_turns > 0).then_some(mono_after);
        live.idle_since = (live.pending_turns == 0).then_some(mono_after);
        live.stream.text.clear();
        let had_prompt = !std::mem::take(&mut live.rules).is_empty();
        live.scopes.clear();
        live.cancel_perm_reviews();
        if had_prompt {
            self.expire_permissions(slug, tid);
        }
        self.settle_transcript(slug, tid);
        if usage.is_some() {
            let already_booked = self.projects.get_mut(slug).and_then(|p| p.rt.get_mut(tid)).map_or(0.0, |rt| std::mem::take(&mut rt.telemetry.mid_turn_cost_booked));
            let remaining_cost = recorded_cost.map(|c| (c - already_booked).max(0.0));
            let budget_parked = self.record_scheduled_cost(slug, tid, remaining_cost);
            if let Some(rt) = self.projects.get_mut(slug).and_then(|p| p.rt.get_mut(tid)) {
                rt.telemetry.budget_parked = rt.telemetry.budget_parked.or(budget_parked);
            }
            self.save_thread(slug, tid);
            self.emit_usage(slug);
        }
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { return };
        let stderr = live.stderr_tail.iter().cloned().collect::<Vec<_>>().join("\n");
        self.emit(UiEvent::ThreadStream { slug: slug.to_owned(), tid: tid.to_owned(), text: String::new() });
        self.on_turn_ended(slug, tid, reason, &final_text, &stderr);
    }

    fn on_agent_turn_started(&mut self, slug: &str, tid: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let Some(live) = p.live.get_mut(tid) else { return };
        if !live.in_turn {
            live.pending_writes.clear();
            live.turn_declared_writes.clear();
            live.turn_declared_omitted = 0;
        }
        if let Some(rt) = p.rt.get_mut(tid) {
            rt.telemetry.mid_turn_cost_booked = 0.0;
        }
        live.in_turn = true;
        live.loop_guard.reset();
        live.denials.reset();
        live.idle_since = None;
        live.gap_since = None;
        live.tool_started_at.clear();
        if let Some(t) = p.threads.get_mut(tid) {
            t.model_notice = None;
        }
        if live.rules.is_empty() && p.threads.get(tid).is_some_and(|t| t.state.kind() != StateKind::Working) {
            self.set_state(slug, tid, &Ev::TurnStarted);
        }
    }

    fn on_agent_exited(&mut self, slug: &str, tid: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        let Some(mut live) = p.live.remove(tid) else { return };
        live.cancel_perm_reviews();
        let (pgid, was_in_turn) = (live.pgid, live.in_turn);
        let stderr = live.stderr_tail.iter().cloned().collect::<Vec<_>>().join("\n");
        let failed = p.threads.get(tid).is_some_and(|t| t.state.kind() == StateKind::Failed);
        let is_scheduled = p.threads.get(tid).is_some_and(ThreadMeta::is_scheduled);
        self.unregister_child(pgid);
        self.expire_permissions(slug, tid);
        if was_in_turn {
            self.sync_thread_head(slug, tid);
            if is_scheduled && !self.is_sleep_paused(slug, tid) {
                self.set_state(slug, tid, &Ev::Halted("The worker process exited unexpectedly".into()));
                self.checkpoint(slug, tid, CheckpointKind::Turn, "Interrupted: the worker process exited");
                self.on_scheduled_turn_settled(slug, tid, super::schedule::ScheduledTurnEnd::Failed { error: "The worker process exited unexpectedly".into() });
            } else {
                self.set_state(slug, tid, &Ev::Lost("The worker process exited unexpectedly".into()));
                self.checkpoint(slug, tid, CheckpointKind::Turn, "Interrupted: the worker process exited");
            }
        } else if failed && !stderr.trim().is_empty() {
            self.tr_note(slug, tid, format!("The worker process exited:\n\n```\n{}\n```", clip(stderr.trim(), 800)));
        }
        self.start_queued();
    }

    pub(crate) fn on_agent(&mut self, slug: &str, tid: &str, run: u64, ev: AgentEvent) {
        let (now, mono_now) = (self.now(), self.clock.monotonic());
        let renamed = {
            let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)).filter(|l| l.run == run && l.session.is_some()) else { return };
            let before = live.action.clone();
            Self::name_action(live, &ev, now, mono_now);
            live.action != before && live.in_turn
        };
        if renamed {
            self.emit_activity(slug);
        }
        let Some(p) = self.projects.get_mut(slug) else { return };
        let Some(live) = p.live.get_mut(tid).filter(|l| l.run == run && l.session.is_some()) else { return };
        match ev {
            AgentEvent::SessionStarted { .. } => {
                if let Some(t) = p.threads.get_mut(tid).filter(|t| !t.started) {
                    t.started = true;
                    self.save_thread(slug, tid);
                }
            }
            AgentEvent::TurnStarted => self.on_agent_turn_started(slug, tid),
            AgentEvent::ModelChanged { model, thinking_level, available_levels } => self.on_agent_model_changed(slug, tid, model, thinking_level, available_levels),
            AgentEvent::CostProgress { cost_total_usd } => self.on_scheduled_cost_progress(slug, tid, cost_total_usd),
            AgentEvent::TextDelta { text, .. } => {
                live.stream.text.push_str(&text);
                live.stream.dirty = true;
                let last_emit = live.stream.last_emit;
                if self.mono_elapsed(last_emit) >= Duration::from_millis(32) { self.flush_thread_stream(slug, tid); }
            }
            AgentEvent::ThinkingDelta { .. } | AgentEvent::StructuredDelta { .. } | AgentEvent::StructuredReset | AgentEvent::Raw { .. } | AgentEvent::ApiRetry { .. } => {}
            AgentEvent::MessageTaken { mid_turn } => {
                let Some(n) = live.steering.pop_front() else { return };
                if !mid_turn {
                    live.pending_turns += 1;
                    live.turn_started = now;
                    live.turn_started_mono = Some(mono_now);
                }
                self.tr_edit(slug, tid, Persist::Append, |items| newest(items, |i| i.n == n, |b| {
                    if let Item::User { steer, .. } = b { *steer = mid_turn.then_some(Steer::Steered); }
                }));
            }
            AgentEvent::Message { blocks } => self.on_agent_message(slug, tid, blocks, now),
            AgentEvent::ToolStarted { id, name, input } => self.on_agent_tool_started(slug, tid, id, name, input),
            AgentEvent::ToolOutput { id, output } => {
                self.tr_update_live(slug, tid, |i| is_tool_call(i, &id), |b| {
                    if let Item::Tool(ToolCall { tool, text, .. }) = b {
                        let cap = if crate::logstream::is_command_tool(tool) { crate::logstream::MAX_STORED_CHARS } else { 400 };
                        *text = crate::logstream::clip_tail(&output, cap);
                    }
                });
            }
            AgentEvent::ToolFinished { id, is_error, excerpt, duration_ms, exit_code } => self.on_agent_tool_finished(slug, tid, ToolFinishArgs { id, is_error, excerpt, duration_ms, exit_code }),
            AgentEvent::PermissionRequested { req, tool, input } => self.on_agent_permission_requested(slug, tid, req, tool, input),
            AgentEvent::PermissionDenied { tool, detail } => { self.tr_note(slug, tid, format!("{tool} was denied automatically. {detail}")); }
            AgentEvent::Stderr { line } => { live.stderr_tail.push_back(line); if live.stderr_tail.len() > 20 { live.stderr_tail.pop_front(); } }
            AgentEvent::TurnEnded { reason, final_text, usage, .. } => self.on_agent_turn_ended(slug, tid, reason, final_text, usage),
            AgentEvent::Exited { .. } => self.on_agent_exited(slug, tid),
        }
    }

    fn on_agent_message(&mut self, slug: &str, tid: &str, blocks: Vec<loom_engine::Block>, now: i64) {
        if let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) {
            live.stream.text.clear();
            live.stream.dirty = false;
        }
        self.emit(UiEvent::ThreadStream { slug: slug.to_owned(), tid: tid.to_owned(), text: String::new() });
        for b in blocks {
            if let loom_engine::Block::Text { text } = b {
                let (wait, stripped) = crate::stall::parse_wait(&text, now);
                if let Some(w) = wait
                    && let Some(l) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid))
                {
                    l.planned_wait = Some(w);
                }
                let shown = if stripped.contains("```loom-report") { report::parse(&stripped).1 } else { stripped };
                if !shown.trim().is_empty() {
                    self.tr_push(slug, tid, Item::Assistant { text: shown.trim().to_owned() });
                }
            }
        }
    }

    fn on_agent_tool_started(&mut self, slug: &str, tid: &str, id: String, name: String, input: serde_json::Value) {
        if crate::steps::is_list_tool(&name) {
            self.on_list_tool(slug, tid, &name, &input);
            return;
        }
        let started_mono = self.clock.monotonic();
        if let Some(p) = self.projects.get_mut(slug)
            && let Some(live) = p.live.get_mut(tid)
        {
            live.tool_started_at.insert(id.clone(), started_mono);
            if let Some(cwd) = p.threads.get(tid).map(|t| PathBuf::from(&t.cwd))
                && let Some(path) = crate::checkpoint::declared_write_path(&name, &input, &cwd)
            {
                live.pending_writes.insert(id.clone(), path);
            }
        }
        let detail = crate::activity::with_stats(&tool_detail(&name, &input), crate::activity::edit_stats(&name, &input));
        let step = self.running_step(slug, tid);
        self.tr_push(slug, tid, Item::Tool(ToolCall { text: String::new(), tool: name, id, status: ToolStatus::Running, detail, step, duration_ms: None, exit_code: None }));
    }

    fn on_agent_tool_finished(&mut self, slug: &str, tid: &str, fin: ToolFinishArgs) {
        let ToolFinishArgs { id, is_error, excerpt, duration_ms, exit_code } = fin;
        let mono_now = self.clock.monotonic();
        let elapsed_ms = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)).and_then(|live| {
            if let Some(path) = live.pending_writes.remove(&id)
                && !is_error
                && !live.turn_declared_writes.iter().any(|p| p == &path)
            {
                if live.turn_declared_writes.len() < crate::checkpoint::MAX_DECLARED_WRITES_PER_TURN {
                    live.turn_declared_writes.push(path);
                } else {
                    live.turn_declared_omitted = live.turn_declared_omitted.saturating_add(1);
                }
            }
            live.tool_started_at.remove(&id).map(|t| mono_now.saturating_duration_since(t).as_millis() as u64)
        });
        let final_duration_ms = duration_ms.or(elapsed_ms);
        self.tr_edit(slug, tid, Persist::Append, |items| newest(items, |i| is_tool_call(i, &id), |b| {
            if let Item::Tool(ToolCall { tool, text, status, duration_ms: d, exit_code: ec, .. }) = b {
                *status = if is_error { ToolStatus::Error } else { ToolStatus::Ok };
                let is_cmd = crate::logstream::is_command_tool(tool);
                *text = if is_cmd { crate::logstream::clip_tail(&excerpt, crate::logstream::MAX_STORED_CHARS) } else { clip(&excerpt, 400) };
                *d = final_duration_ms;
                *ec = exit_code.or_else(|| if is_cmd { parse_exit_code_from_output(&excerpt, is_error) } else { None });
            }
        }));
    }

    fn name_action(live: &mut Live, ev: &AgentEvent, now: i64, mono_now: MonoInstant) {
        live.last_event = now;
        super::watchdog::track_event(live, ev, now);
        match ev {
            AgentEvent::TurnStarted => {
                if live.turn_started == 0 || !live.in_turn {
                    live.turn_started = now;
                    live.turn_started_mono = Some(mono_now);
                }
                live.set_action(crate::activity::STARTING, now);
            }
            AgentEvent::TextDelta { .. } => live.set_action(crate::activity::WRITING, now),
            AgentEvent::ThinkingDelta { .. } | AgentEvent::ToolFinished { .. } => live.set_action(crate::activity::THINKING, now),
            // A task-list call keeps the line on what the thread is doing; the list itself is the news.
            AgentEvent::ToolStarted { name, .. } if crate::steps::is_list_tool(name) => {}
            AgentEvent::ToolStarted { name, input, .. } => live.set_action(&crate::activity::tool_phrase(name, input), now),
            AgentEvent::PermissionRequested { tool, .. } if tool != "AskUserQuestion" => live.set_action(&crate::activity::permission_phrase(tool), now),
            AgentEvent::SessionStarted { .. }
            | AgentEvent::StructuredReset
            | AgentEvent::StructuredDelta { .. }
            | AgentEvent::Message { .. }
            | AgentEvent::ToolOutput { .. }
            | AgentEvent::PermissionRequested { .. }
            | AgentEvent::ApiRetry { .. }
            | AgentEvent::PermissionDenied { .. }
            | AgentEvent::TurnEnded { .. }
            | AgentEvent::MessageTaken { .. }
            | AgentEvent::ModelChanged { .. }
            | AgentEvent::CostProgress { .. }
            | AgentEvent::Exited { .. }
            | AgentEvent::Stderr { .. }
            | AgentEvent::Raw { .. } => {}
        }
    }

    pub(crate) fn flush_thread_stream(&mut self, slug: &str, tid: &str) {
        let now = self.now();
        let mono_now = self.mono_now();
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { return };
        if !live.stream.dirty {
            return;
        }
        live.stream.dirty = false;
        live.stream.last_emit = mono_now;
        // Parse any completed `loom-wait` fence and hide half-streamed wait/report fences.
        let (wait, without_wait) = crate::stall::parse_wait(&live.stream.text, now);
        if let Some(w) = wait {
            live.planned_wait = Some(w);
        }
        let text = match without_wait.find("```loom-report") {
            Some(i) => without_wait[..i].to_owned(),
            None => without_wait,
        };
        self.emit(UiEvent::ThreadStream { slug: slug.to_owned(), tid: tid.to_owned(), text });
    }

    fn ingest_completed_turn_memory(
        &mut self,
        slug: &str,
        tid: &str,
        meta: &ThreadMeta,
        rep: &report::Report,
        worktree_changed: &[String],
        turn: u32,
    ) {
        let now = self.now();
        if !self.eff_of(slug).is_some_and(|e| e.memory_enabled) {
            return;
        }
        let dir = self.store.thread_dir(slug, tid);
        let mut discovered: Vec<String> = rep.files.clone();
        discovered.extend(worktree_changed.iter().cloned());
        let target_paths = if !discovered.is_empty() {
            accumulate_thread_target_paths(&self.store, &meta.title, &dir, "", &discovered)
        } else {
            thread_target_paths(&meta.title, &dir, "", &[])
        };
        let mem = self.memory(slug);
        for r in rep.remember.iter().filter(|r| !r.title.trim().is_empty() && !r.content.trim().is_empty()) {
            let source_turn = r.source_turn.filter(|&n| n > 0).or(Some(turn));
            if r.explicit {
                let file = crate::memory::safe_file(None, Some(&r.kind));
                let source = r.source.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(tid);
                let _ = mem.remember_with_meta(&file, &r.title, &r.content, r.kind.clone(), crate::memory::SectionMeta {
                    hook: None, paths: &r.paths, rejected_alternatives: &r.rejected_alternatives,
                    source: Some(source), source_turn, cue: r.cue.as_deref(),
                    evidence: r.evidence.as_deref(), confidence: r.confidence, verified: r.verified.as_deref(),
                }, now);
            } else {
                let paths = if r.paths.is_empty() && meta.kind() == ThreadKind::Code {
                    crate::memory::suggest_candidate_paths(&r.kind, worktree_changed, &r.title, &r.content, &target_paths)
                } else {
                    r.paths.clone()
                };
                let _ = mem.push_candidate(&crate::memory::Candidate {
                    thread: tid.to_owned(),
                    title: r.title.clone(),
                    kind: r.kind.clone(),
                    content: r.content.clone(),
                    paths,
                    rejected_alternatives: r.rejected_alternatives.clone(),
                    source: r.source.clone(),
                    source_turn,
                    cue: r.cue.clone(),
                    evidence: r.evidence.clone(),
                    confidence: r.confidence,
                    verified: r.verified.clone(),
                    ts: now,
                });
            }
        }
        if rep.remember.iter().any(|r| r.explicit) {
            self.emit_memory(slug);
        }
    }

    fn apply_completed_turn_safeguards(&mut self, slug: &str, tid: &str, rep: &report::Report, turn: u32) -> (Option<String>, crate::checks::ApplyOutcome) {
        let had_checks = !self.checks_of(slug, tid).is_empty();
        let head = if rep.safeguards.is_empty() && !had_checks { None } else { self.thread_head(slug, tid) };
        let guard = if rep.safeguards.is_empty() {
            crate::checks::ApplyOutcome::default()
        } else {
            let runs = self.turn_commands(slug, tid);
            let out = self.apply_safeguards(slug, tid, turn, head.as_deref(), &runs, &rep.safeguards);
            if !out.receipts.is_empty() {
                let seen_path = self.store.thread_dir(slug, tid).join("checks_seen.md");
                let seen = std::fs::read_to_string(&seen_path).unwrap_or_default();
                let list = crate::checks::apply_seen(&seen, &self.checks_of(slug, tid), head.as_deref(), &out.receipts);
                let _ = self.store.write_atomic(&seen_path, list.as_bytes());
            }
            out
        };
        (head, guard)
    }

    fn place_option_follow_ups(&self, slug: &str, options: &mut [crate::report::Choice]) {
        let Some(proj) = self.projects.get(slug).map(|p| &p.meta) else { return };
        for opt in options {
            if let Some(sug) = opt.follow_up.take() {
                opt.follow_up = Some(Suggestion { started: None, ..proj.place_suggestion(&sug, true) });
            }
        }
    }

    fn finish_completed_turn(
        &mut self,
        slug: &str,
        tid: &str,
        mut meta: ThreadMeta,
        final_text: &str,
        was_user_driven: bool,
        facts: &mut TurnFacts,
    ) -> CompletedTurnOutcome {
        let (now, turn) = (self.now(), meta.turns);
        self.record_genui_health(slug, "worker", Some(tid), u64::from(turn), final_text);
        let (mut rep, _) = report::parse(final_text);
        self.place_option_follow_ups(slug, &mut rep.options);
        let has_decision = !rep.options.is_empty() && (meta.kind() == ThreadKind::Research || rep.options.iter().any(|o| o.follow_up.is_some()));
        let dir = self.store.thread_dir(slug, tid);
        let _ = self.store.write_atomic(&dir.join(format!("reports/{turn:04}.md")), serde_json::to_string_pretty(&rep).unwrap_or_default().as_bytes());
        if !rep.harness_issues.is_empty() {
            let entries: Vec<FrictionEntry> = rep.harness_issues.iter().map(|i| FrictionEntry { ts: now, thread: tid.to_owned(), turn, what: i.what.clone(), evidence: i.evidence.clone() }).collect();
            self.record_friction(slug, &entries);
        }
        if self.library(slug).ingest_outbox(&self.store.outbox_dir(slug, tid), tid, &rep.files, turn, now).is_ok_and(|o| !o.added.is_empty()) {
            self.emit_library(slug, Vec::new());
        }
        let (mut git, new_base) = self.refresh_git_facts(slug, tid, &meta);
        if let (Some(oid), Workspace::Worktree { base_oid, .. }) = (new_base, &mut meta.workspace) { *base_oid = Some(oid); }
        if git.head.is_none() && meta.branch().is_some() { git.head = self.thread_head(slug, tid); }
        let (has_changes, ahead_now, dirty_now) = (git.ahead > 0 || git.dirty, git.ahead, git.dirty);
        let worktree_changed = if has_changes && let Workspace::Worktree { base_oid: Some(base_oid), .. } = &meta.workspace {
            crate::git::changed_files(std::path::Path::new(&meta.cwd), base_oid)
        } else {
            Vec::new()
        };
        self.ingest_completed_turn_memory(slug, tid, &meta, &rep, &worktree_changed, turn);
        let silenced = if has_changes { self.silenced_tests(&meta) } else { Vec::new() };
        let new_silenced: Vec<String> = silenced.iter().filter(|l| !meta.silenced_tests.contains(l)).cloned().collect();
        if let Some(t) = self.thread_mut(slug, tid) {
            let keep_landed = t.state.kind() == StateKind::Resolved && (t.git.landed || t.pr.as_ref().is_some_and(|p| p.state == crate::pr::PrState::Merged));
            t.git = git;
            if keep_landed { t.git.landed = true; }
            t.silenced_tests = silenced;
            t.last_report = clip(&rep.summary, 600);
        }
        self.carry_forward_on_clean_rebase(slug, tid);
        let (head, guard) = self.apply_completed_turn_safeguards(slug, tid, &rep, turn);
        self.push_completed_turn_transcript(slug, tid, &rep, &guard, &new_silenced);
        self.set_state(slug, tid, &Ev::TurnCompleted { status: rep.status, question: rep.question.clone(), has_changes, has_decision });
        let (sent, told) = self.deliver_thread_messages(slug, tid, &meta.title, &rep.messages);
        let proactive = filter_non_duplicate_suggestions(&rep.suggest_threads, &rep.options);
        let suggested = self.offer_report_suggestions(slug, tid, &meta.title, &proactive);
        let links = self.add_links(slug, tid, &rep.after, crate::model::LinkSource::Thread);
        *facts = TurnFacts { commits: ahead_now.saturating_sub(meta.git.ahead), dirty: dirty_now, skipped: new_silenced.len(), files: rep.files.clone(), question: rep.question.clone(), told, ..std::mem::take(facts) };
        let (scheduled, needs_input, has_findings) = (meta.is_scheduled(), matches!(rep.status, ReportStatus::NeedsInput | ReportStatus::Blocked), rep.findings || !rep.structured || !rep.suggest_threads.is_empty());
        let clean_scheduled = scheduled && rep.status == ReportStatus::Done && !has_changes && !has_decision && !has_findings;
        let advisor_done = (!scheduled && rep.status == ReportStatus::Done && (!has_decision || has_changes)).then(|| (rep.verify.clone().filter(|v| !v.trim().is_empty()), rep.files.clone()));
        let (autopilot_takes_turn, safeguard_nudge) = if scheduled { (false, None) } else { self.plan_post_turn_nudge(slug, tid, &rep, head.as_deref(), was_user_driven) };
        let answers = self.rt(slug, tid).and_then(|rt| rt.coord_message.take());
        let deferred_report = (!was_user_driven && !clean_scheduled).then(|| {
            self.maybe_queue_turn_report(slug, tid, &meta.title, &rep, TurnReportExtras { answers: answers.as_deref(), sent: &sent, links: &links, suggested: &suggested, new_silenced: &new_silenced, has_changes, defer: safeguard_nudge.is_some() || autopilot_takes_turn, now })
        }).flatten();
        if !scheduled && self.eff_of(slug).is_some_and(|e| e.notifications == NotifyMode::EveryTurn) {
            self.emit(UiEvent::Notify { slug: slug.to_owned(), kind: NotifyKind::Turn, title: meta.title, body: clip(&rep.summary, 160) });
        }
        let scheduled_end = scheduled.then(|| super::schedule::ScheduledTurnEnd::Completed { summary: rep.summary.clone(), clean: clean_scheduled, has_changes, has_decision, needs_input });
        CompletedTurnOutcome { completed: true, turn_summary: rep.summary, safeguard_nudge, autopilot_takes_turn, deferred_report, advisor_done, scheduled_end }
    }

    fn push_completed_turn_transcript(&mut self, slug: &str, tid: &str, rep: &report::Report, guard: &crate::checks::ApplyOutcome, new_silenced: &[String]) {
        let mut shown = rep.summary.clone();
        if let Some(q) = &rep.question {
            shown.push_str(&format!("\n\n**Question:** {q}"));
        }
        if let Some(v) = rep.verify.as_deref().filter(|v| !v.trim().is_empty()) {
            shown.push_str(&format!("\n\nVerified: {v}"));
        }
        self.tr_push(slug, tid, Item::Report(TurnReport {
            text: shown,
            status: rep.status,
            question: if rep.options.is_empty() { String::new() } else { rep.question.clone().unwrap_or_default() },
            options: rep.options.clone(),
            multi_select: rep.multi_select,
            recommended: rep.recommended,
            picked: None,
            decision: None,
            safeguards: guard.receipts.clone(),
            detail: if rep.structured { String::new() } else { "No report block; inferred from the reply.".into() },
            ui: Vec::new(),
        }));
        for note in &guard.notes {
            self.tr_note(slug, tid, note.clone());
        }
        if !new_silenced.is_empty() {
            self.tr_push(slug, tid, Item::System { text: silenced_note(new_silenced), mark: Some(SystemMark::SilencedTests) });
        }
    }

    fn plan_post_turn_nudge(&mut self, slug: &str, tid: &str, rep: &report::Report, head: Option<&str>, was_user_driven: bool) -> (bool, Option<(String, String)>) {
        let is_research = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.kind() == ThreadKind::Research);
        let has_decision = !rep.options.is_empty() && (is_research || rep.options.iter().any(|o| o.follow_up.is_some()));
        let waiting_human = matches!(rep.status, ReportStatus::NeedsInput | ReportStatus::Blocked) || has_decision;
        if was_user_driven && self.autopilot_enabled_ignoring_pause(slug, tid) {
            if let Some(t) = self.thread_mut(slug, tid) {
                t.autopilot_state.pause_by_user();
            }
        } else if waiting_human
            && let Some(t) = self.thread_mut(slug, tid)
            && t.autopilot_state.stage.is_active()
        {
            t.autopilot_state.pause_for_human(rep.question.clone().unwrap_or_else(|| "Thread needs your input.".into()));
        }
        let idle_now = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_none_or(|l| !l.in_turn && l.pending_turns == 0);
        let has_queued = self.rt(slug, tid).is_some_and(|rt| rt.after_interrupt || !rt.outbox.is_empty() || !rt.held.is_empty());
        let autopilot_takes_turn = rep.status == ReportStatus::Done && !waiting_human && !was_user_driven && idle_now && !has_queued && self.autopilot_active_for_thread(slug, tid);
        let mut safeguard_nudge = None;
        if !autopilot_takes_turn
            && !self.autopilot_enabled_ignoring_pause(slug, tid)
            && rep.status == ReportStatus::Done
            && !waiting_human
            && idle_now
            && !has_queued
            && self.eff_of(slug).is_some_and(|e| e.safeguard_nudge)
            && self.projects.get(slug).is_some_and(|p| p.meta.status == ProjectStatus::Active)
        {
            let head_key = head.unwrap_or("none");
            let already = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.safeguard_nudged_head.as_deref() == Some(head_key));
            if !already
                && let Some(msg) = crate::checks::nudge_message(&self.checks_of(slug, tid), head)
            {
                safeguard_nudge = Some((head_key.to_owned(), msg));
            }
        }
        (autopilot_takes_turn, safeguard_nudge)
    }

    fn maybe_queue_turn_report(&mut self, slug: &str, tid: &str, title: &str, rep: &report::Report, ex: TurnReportExtras<'_>) -> Option<(crate::checkin::PendingReport, bool)> {
        let status_word = match rep.status {
            ReportStatus::Done => "done",
            ReportStatus::NeedsInput => "needs input",
            ReportStatus::Blocked => "blocked",
            ReportStatus::InProgress => "in progress",
        };
        let summary_clipped = crate::checkin::clip_word(&rep.summary, crate::checkin::REPORT_SUMMARY_MAX);
        let mut line = format!("Thread {tid} \"{title}\" ended its turn ({status_word}): {summary_clipped}");
        if let Some(q) = &rep.question {
            line.push_str(&format!("\nIt asks: {q}"));
            if !rep.options.is_empty() {
                line.push_str(&format!("\n{}", decision_lines(&rep.options, rep.recommended)));
                if rep.multi_select || rep.options.iter().any(|o| o.follow_up.is_some()) {
                    line.push_str("\n(Decision card lives inside the thread; do not duplicate options into suggest_threads.)");
                }
            }
        }
        // A follow-up with an empty "say" leaves nothing in the conversation, so say that it was sent.
        if let Some(m) = ex.answers {
            line.push_str(&format!("\nThis turn answered your message to it: {m}"));
        }
        for s in ex.sent {
            line.push_str(&format!("\nIt messaged {s}"));
        }
        for l in ex.links {
            line.push_str(&format!("\nLand order: it {l}"));
        }
        if !ex.suggested.is_empty() {
            let n = ex.suggested.len();
            line.push_str(&format!("\nIt suggested {n} thread{}; a Start card is shown to the user, so do not suggest {} again: {}", if n == 1 { "" } else { "s" }, if n == 1 { "it" } else { "them" }, ex.suggested.join("; ")));
        }
        if ex.has_changes {
            line.push_str("\nIt has changes ready for review.");
        }
        if !ex.new_silenced.is_empty() {
            line.push_str(&format!("\n{}", silenced_note(ex.new_silenced)));
        }
        let is_research = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.kind() == ThreadKind::Research);
        let urgent = matches!(rep.status, ReportStatus::NeedsInput | ReportStatus::Blocked) || (!rep.options.is_empty() && (is_research || rep.options.iter().any(|o| o.follow_up.is_some())));
        let kind = if urgent { crate::checkin::ReportKind::NeedsYou } else { crate::checkin::ReportKind::Done };
        let pending = crate::checkin::PendingReport { tid: tid.to_owned(), title: title.to_owned(), kind, line, error: String::new(), at: ex.now };
        if ex.defer {
            Some((pending, urgent))
        } else {
            self.push_report(slug, pending, urgent);
            None
        }
    }

    fn finish_usage_limit_turn(&mut self, slug: &str, tid: &str, meta: &ThreadMeta, resets_at: Option<i64>, already_continued: bool, now: i64) {
        self.refresh_git_on_end(slug, tid, meta);
        if let Some(t) = self.thread_mut(slug, tid)
            && t.autopilot_state.stage.is_active()
        {
            t.autopilot_state.pause_for_human("Stopped by the usage limit.".into());
        }
        let auto = self.eff_of(slug).is_some_and(|e| e.auto_continue_on_limit);
        let armed = resets_at.filter(|r| auto && !already_continued && *r > now);
        let park = LimitPark { since: now, resets_at, auto: armed.is_some() };
        let why = if !auto {
            ManualWhy::AutoOff
        } else if already_continued {
            ManualWhy::AlreadyContinued
        } else {
            ManualWhy::ResetPassed
        };
        self.tr_note(slug, tid, park_text(&park, why));
        let notice = park_notice(&park);
        self.set_state(slug, tid, &Ev::UsageLimit(park));
        if meta.is_scheduled() {
            self.clear_schedule_active_tid(slug, tid);
        }
        self.hold_failure(slug, tid, &notice);
    }

    fn on_turn_ended(&mut self, slug: &str, tid: &str, reason: EndReason, final_text: &str, stderr: &str) {
        let now = self.now();
        let Some(t) = self.thread_mut(slug, tid) else { return };
        t.turns += 1;
        let completed_model = if matches!(reason, EndReason::Completed) {
            t.limit_continued = false;
            t.retried = false;
            Some(t.model.clone())
        } else {
            if matches!(reason, EndReason::Interrupted) {
                t.retried = false;
            }
            None
        };
        let (was_user_driven, meta) = (t.user_driven, t.clone());
        t.coord_pending = false;
        t.user_driven = false;
        if let Some(model) = completed_model {
            let _ = self.clear_model_backoff(&model);
        }
        if let Some(l) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) {
            l.tool_started_at.clear();
        }
        let mut facts = TurnFacts { secs: self.projects.get(slug).and_then(|p| p.live.get(tid)).filter(|l| l.turn_started > 0).map_or(0, |l| (now - l.turn_started).max(0)), ..TurnFacts::default() };
        let end_kind = match &reason {
            EndReason::Completed => EndKind::Completed,
            EndReason::Interrupted => EndKind::Interrupted,
            EndReason::Error(_) | EndReason::UsageLimit { .. } => EndKind::Failed,
        };
        if meta.branch().is_some() && std::path::Path::new(&meta.cwd).is_dir() {
            crate::git::cleanup_stale_rebase_refs(std::path::Path::new(&meta.cwd));
        }
        let budget_parked = self.projects.get_mut(slug).and_then(|p| p.rt.get_mut(tid)).and_then(|rt| rt.telemetry.budget_parked.take());
        let mut outcome = self.finish_turn_by_reason(slug, tid, reason, meta, (final_text, stderr), &mut facts);
        if let Some((spent_usd, cap_usd)) = budget_parked {
            outcome.scheduled_end = Some(super::schedule::ScheduledTurnEnd::BudgetParked { spent_usd, cap_usd });
        }
        self.record_ended_turn_pipeline(slug, tid, end_kind, was_user_driven);
        self.finalize_ended_turn(slug, tid, facts, outcome, was_user_driven);
    }

    fn finish_turn_by_reason(
        &mut self,
        slug: &str,
        tid: &str,
        reason: EndReason,
        meta: ThreadMeta,
        output: (&str, &str),
        facts: &mut TurnFacts,
    ) -> CompletedTurnOutcome {
        let (final_text, stderr) = output;
        let now = self.now();
        let (was_user_driven, already_continued) = (meta.user_driven, meta.limit_continued);
        match reason {
            EndReason::Completed => self.finish_completed_turn(slug, tid, meta, final_text, was_user_driven, facts),
            EndReason::Interrupted => {
                self.refresh_git_on_end(slug, tid, &meta);
                if let Some(t) = self.thread_mut(slug, tid) && t.autopilot_state.stage.is_active() {
                    t.autopilot_state.deactivate();
                }
                if self.is_sleep_paused(slug, tid) {
                    self.tr_note(slug, tid, "Paused for macOS sleep.");
                    self.set_state(slug, tid, &Ev::Halted(crate::schedule::SLEEP_HALT_REASON.into()));
                } else {
                    self.tr_note(slug, tid, "Stopped.");
                    self.set_state(slug, tid, &Ev::TurnInterrupted);
                }
                let mut out = CompletedTurnOutcome::non_completed("Stopped before it finished".to_owned());
                if meta.is_scheduled() {
                    out.scheduled_end = Some(super::schedule::ScheduledTurnEnd::Interrupted);
                }
                out
            }
            EndReason::Error(e) => {
                self.refresh_git_on_end(slug, tid, &meta);
                let mut out = CompletedTurnOutcome::non_completed(format!("Failed: {}", clip(&e, 100)));
                if self.on_transient_error(slug, tid, &e, stderr).is_none() {
                    if let Some(t) = self.thread_mut(slug, tid) && t.autopilot_state.stage.is_active() {
                        t.autopilot_state.pause_for_human(format!("The turn failed: {}", clip(&e, 160)));
                    }
                    let mut text = format!("The turn failed: {e}");
                    if !stderr.trim().is_empty() {
                        text.push_str(&format!("\n\n```\n{}\n```", clip(stderr.trim(), 800)));
                    }
                    self.tr_note(slug, tid, text);
                    if meta.is_scheduled() {
                        self.set_state(slug, tid, &Ev::Halted(format!("Scheduled run failed: {}", clip(&e, 120))));
                        out.scheduled_end = Some(super::schedule::ScheduledTurnEnd::Failed { error: e });
                    } else {
                        self.set_state(slug, tid, &Ev::TurnError(clip(&e, 160)));
                        self.hold_failure(slug, tid, &clip(&e, 300));
                    }
                }
                out
            }
            EndReason::UsageLimit { resets_at } => {
                self.finish_usage_limit_turn(slug, tid, &meta, resets_at, already_continued, now);
                CompletedTurnOutcome::non_completed("Stopped by the usage limit".to_owned())
            }
        }
    }

    fn classify_completed_turn_pipeline(&mut self, slug: &str, tid: &str, phase: TurnPhase, before: Option<u32>) -> (PipelineOutcome, Option<(u32, u32)>) {
        match phase {
            TurnPhase::SafeguardVerify => {
                let head = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| t.git.head.clone());
                let after = crate::autopilot::pending_safeguards(&self.store.checks_for_gate(slug, tid), head.as_deref()).len() as u32;
                let out = if before.is_some_and(|b| after >= b && after > 0) { PipelineOutcome::Churn } else { PipelineOutcome::Resolved };
                (out, before.map(|b| (b, after)))
            }
            TurnPhase::VerificationFix => {
                let all = crate::artifacts::collect_failures(&self.store.thread_dir(slug, tid));
                let after = crate::autopilot::unresolved_verification_failures(&all).len() as u32;
                let out = if before.is_some_and(|b| after >= b && after > 0) { PipelineOutcome::Churn } else { PipelineOutcome::Resolved };
                (out, before.map(|b| (b, after)))
            }
            TurnPhase::Rebase => {
                let already = !self.rebased_threads.insert((slug.to_owned(), tid.to_owned()));
                (if already { PipelineOutcome::Superseded } else { PipelineOutcome::Resolved }, None)
            }
            TurnPhase::AdvisorFix => {
                let repeated = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.autopilot_state.repeat_count >= 2);
                (if repeated { PipelineOutcome::Churn } else { PipelineOutcome::Resolved }, None)
            }
            TurnPhase::Worker | TurnPhase::Advisor | TurnPhase::PrPush | TurnPhase::Gate | TurnPhase::PermissionReview => (PipelineOutcome::Resolved, None),
        }
    }

    fn record_ended_turn_pipeline(&mut self, slug: &str, tid: &str, end_kind: EndKind, was_user_driven: bool) {
        let telemetry = self.projects.get_mut(slug).and_then(|p| p.rt.get_mut(tid)).map(|rt| std::mem::take(&mut rt.telemetry)).unwrap_or_default();
        let phase = telemetry.phase.unwrap_or(TurnPhase::Worker);
        let trigger = telemetry.trigger.unwrap_or_else(|| if was_user_driven { "user".into() } else { "coordinator".into() });
        let (outcome, findings_delta) = match end_kind {
            EndKind::Interrupted => (PipelineOutcome::Superseded, None),
            EndKind::Failed => (PipelineOutcome::Churn, None),
            EndKind::Completed => self.classify_completed_turn_pipeline(slug, tid, phase, telemetry.findings_before),
        };
        self.record_pipeline(
            slug,
            PipelineEvent::new(tid, phase, trigger, telemetry.last_duration_ms, outcome)
                .with_cost(telemetry.last_cost_usd)
                .with_findings_delta(findings_delta),
        );
    }

    fn finalize_ended_turn(&mut self, slug: &str, tid: &str, facts: TurnFacts, mut outcome: CompletedTurnOutcome, was_user_driven: bool) {
        let now = self.now();
        let completed = outcome.completed;
        let scheduled_end = outcome.scheduled_end.take();
        if scheduled_end.is_none() {
            self.push_outcome(slug, tid, facts);
        }
        self.settle_waits(slug);
        let (declared_writes, omitted) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)).map(|live| {
            live.pending_writes.clear();
            (std::mem::take(&mut live.turn_declared_writes), std::mem::take(&mut live.turn_declared_omitted))
        }).unwrap_or_default();
        let turn_num = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map_or(0, |t| t.turns);
        let _ = self.store.append_turn_change(slug, tid, &crate::checkpoint::TurnChangeRecord { turn: turn_num, ts: now, declared_writes, omitted });
        self.checkpoint(slug, tid, CheckpointKind::Turn, &outcome.turn_summary);
        self.after_turn(slug, tid, completed);
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        let turn_model = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| t.model.clone()).unwrap_or_default();
        if completed {
            let pending = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| (!t.read_only()).then(|| t.pending_model.clone()).flatten());
            if let Some(pm) = pending {
                self.set_thread_model(slug, tid, pm.model, pm.effort);
            }
        }
        if outcome.autopilot_takes_turn {
            let (verify_receipt, snap_files) = outcome.advisor_done.unwrap_or((None, Vec::new()));
            self.on_autopilot_turn_done(slug, tid, super::autopilot::AutopilotTurnCtx { verify_receipt, snap_files, deferred_report: outcome.deferred_report });
        } else if let Some((head_key, msg)) = outcome.safeguard_nudge {
            if self.projects.get(slug).and_then(|p| p.live.get(tid)).is_none_or(|l| !l.in_turn && l.pending_turns == 0) {
                if let Some(t) = self.thread_mut(slug, tid) {
                    t.safeguard_nudged_head = Some(head_key);
                    t.user_driven = was_user_driven;
                }
                self.save_thread(slug, tid);
                self.send_to_thread(slug, tid, &msg);
            } else if let Some((pending, urgent)) = outcome.deferred_report {
                self.push_report(slug, pending, urgent);
            }
        } else if completed
            && let Some((verify, files)) = outcome.advisor_done
        {
            self.maybe_auto_advisor(slug, tid, &turn_model, verify, files);
        }
        if let Some(end) = scheduled_end {
            self.on_scheduled_turn_settled(slug, tid, end);
        }
        self.start_queued();
    }

    /// Refresh `t.git` (including `head` and `workspace.base_oid` if rebased) after a
    /// non-completed turn end so commits made before an interrupt, error, limit, or turn cap stay
    /// reflected in cached `t.git.head`.
    fn refresh_git_on_end(&mut self, slug: &str, tid: &str, meta: &ThreadMeta) {
        if meta.branch().is_none() || !std::path::Path::new(&meta.cwd).is_dir() {
            return;
        }
        let (mut git, _) = self.refresh_git_facts(slug, tid, meta);
        if git.head.is_none() {
            git.head = self.thread_head(slug, tid);
        }
        if let Some(t) = self.thread_mut(slug, tid) {
            let keep_landed = t.state.kind() == StateKind::Resolved && (t.git.landed || t.pr.as_ref().is_some_and(|p| p.state == crate::pr::PrState::Merged));
            t.git = git;
            if keep_landed {
                t.git.landed = true;
            }
        }
        self.carry_forward_on_clean_rebase(slug, tid);
    }

    /// [`crate::git::silenced_tests`] for a thread with a worktree and a pinned base.
    fn silenced_tests(&self, t: &ThreadMeta) -> Vec<String> {
        match (t.base_oid(), t.branch()) {
            (Some(oid), Some(_)) => crate::git::silenced_tests(std::path::Path::new(&t.cwd), oid),
            _ => Vec::new(),
        }
    }

    /// The shell commands this turn ran: tool rows since the previous turn's report.
    fn turn_commands(&mut self, slug: &str, tid: &str) -> Vec<String> {
        let Some(rt) = self.rt(slug, tid) else { return Vec::new() };
        let from = rt.items.iter().rposition(|i| matches!(i.body, Item::Report(_))).map_or(0, |at| at + 1);
        rt.items[from..]
            .iter()
            .filter_map(|i| {
                if let Item::Tool(ToolCall { tool, detail, .. }) = &i.body && crate::logstream::is_command_tool(tool) {
                    Some(crate::activity::input_summary(tool, detail))
                } else {
                    None
                }
            })
            .filter(|c| !c.trim().is_empty())
            .collect()
    }

    /// Compute [`GitFacts`] and, if the thread rebased onto a newer base branch, update
    /// `workspace.base_oid` in memory. Returns `(facts, Some(new_oid))` when `base_oid` changed.
    pub(crate) fn refresh_git_facts(&mut self, slug: &str, tid: &str, t: &ThreadMeta) -> (GitFacts, Option<String>) {
        let (Some(repo), Some(oid), Some(base)) = (t.repo(), t.base_oid(), t.base()) else {
            return (GitFacts::default(), None);
        };
        if t.branch().is_none() {
            return (GitFacts::default(), None);
        }
        let Some(repo_path) = self.projects.get(slug).and_then(|p| p.meta.repo(repo)).map(|r| r.path.clone()) else {
            return (GitFacts::default(), None);
        };
        let (facts, eff) = crate::git::facts_and_base(std::path::Path::new(&t.cwd), oid, std::path::Path::new(&repo_path), base);
        let changed = if eff != oid {
            if let Some(tm) = self.thread_mut(slug, tid)
                && let Workspace::Worktree { base_oid, .. } = &mut tm.workspace
            {
                *base_oid = Some(eff.clone());
            }
            Some(eff)
        } else {
            None
        };
        (facts, changed)
    }

    pub(crate) fn git_facts(&self, slug: &str, t: &ThreadMeta) -> GitFacts {
        let (Some(repo), Some(oid), Some(base)) = (t.repo(), t.base_oid(), t.base()) else { return GitFacts::default() };
        let Some(r) = self.projects.get(slug).and_then(|p| p.meta.repo(repo)) else { return GitFacts::default() };
        if t.branch().is_none() {
            return GitFacts::default();
        }
        crate::git::facts(std::path::Path::new(&t.cwd), oid, std::path::Path::new(&r.path), base)
    }
}

/// Compact classification of how a turn ended, for `pipeline.jsonl` outcome tracking.
#[derive(Clone, Copy)]
enum EndKind {
    Completed,
    Interrupted,
    Failed,
}

/// The note shown in the thread and sent to the coordinator when a turn skipped old tests.
/// The facts of one ended turn that its outcome line can name.
#[derive(Default)]
struct TurnFacts {
    /// How long the turn ran, in seconds.
    secs: i64,
    /// Commits the turn added to the branch.
    commits: u32,
    dirty: bool,
    /// Tests the turn newly skipped or marked as expected to fail.
    skipped: usize,
    /// Deliverables the report declared.
    files: Vec<String>,
    question: Option<String>,
    told: Vec<report::ThreadMessage>,
}

/// "45s", "14m", "1h 05m": a turn's length on its outcome line.
fn turn_length(secs: i64) -> String {
    match secs.max(0) {
        s @ 0..=59 => format!("{s}s"),
        s @ 60..=3599 => format!("{}m", s / 60),
        s => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
    }
}

/// How a turn ended and the facts after the title, from the thread's state after the turn:
/// "Ready for review · <title> · +2 commits · 14m · 1 skipped test" is `("ready", "+2 commits ·
/// 14m · 1 skipped test")`. The app front-loads the state word and puts the title second.
/// `None` while the thread is still in a turn (an automatic retry).
fn outcome_words(t: &ThreadMeta, f: &TurnFacts) -> Option<(OutcomeStatus, String)> {
    let mut parts: Vec<String> = Vec::new();
    let status = match &t.state {
        ThreadState::ReadyForReview { .. } => {
            if f.commits > 0 {
                parts.push(format!("+{}", crate::words::plural(f.commits as usize, "commit")));
            }
            if f.dirty {
                parts.push("uncommitted changes".into());
            }
            parts.push(turn_length(f.secs));
            if f.skipped > 0 {
                parts.push(crate::words::plural(f.skipped, "skipped test"));
            }
            OutcomeStatus::Ready
        }
        ThreadState::WaitingOnYou(Wait::Limit(park)) => {
            parts.push(match park.armed() {
                Some(at) => format!("resumes {}", crate::clock::format_clock(at)),
                None => "resume it when the limit resets".into(),
            });
            OutcomeStatus::Parked
        }
        ThreadState::WaitingOnYou(_) => {
            let asks = f.question.clone().filter(|q| !q.trim().is_empty()).unwrap_or_else(|| t.reason().into_owned());
            if !asks.trim().is_empty() {
                parts.push(format!("asks: {}", clip(asks.split_whitespace().collect::<Vec<_>>().join(" ").as_str(), 160)));
            }
            OutcomeStatus::Waiting
        }
        ThreadState::Failed { why, .. } => {
            let why = why.strip_prefix("Error: ").unwrap_or(why);
            if !why.trim().is_empty() {
                parts.push(clip(why.trim(), 160));
            }
            OutcomeStatus::Failed
        }
        ThreadState::Stopped { .. } => OutcomeStatus::Stopped,
        ThreadState::Idle { .. } | ThreadState::Resolved { .. } => {
            let files: Vec<&str> = f.files.iter().map(|p| p.rsplit('/').next().unwrap_or(p)).filter(|n| !n.is_empty()).collect();
            match files.as_slice() {
                [] => {}
                [one] => parts.push(format!("wrote {one}")),
                [one, rest @ ..] => parts.push(format!("wrote {one} and {} more", rest.len())),
            }
            OutcomeStatus::Done
        }
        ThreadState::Queued { .. } | ThreadState::Working | ThreadState::Landing => return None,
    };
    Some((status, parts.join(" · ")))
}

/// Whether a turn's outcome line would only repeat the thread's last one: the same status, and
/// the turn left nothing new (no commits, files, uncommitted changes, skipped tests or thread
/// messages). A Ready line differs only in the turn's length; any other status must also say the
/// same words (a new question or a new error is news).
/// The tool call `id`.
fn is_tool_call(i: &TranscriptItem, id: &str) -> bool {
    i.tool_call().is_some_and(|c| c.id == id)
}

/// A failed command's exit code read from the end of its output, for providers that report none.
fn parse_exit_code_from_output(output: &str, is_error: bool) -> Option<i32> {
    if !is_error {
        return None;
    }
    output.lines().rev().take(6).find_map(|line| {
        let trimmed = line.trim();
        ["Command exited with code ", "exit status: ", "exit code "].iter().find_map(|prefix| {
            let digits: String = trimmed.strip_prefix(prefix)?.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
            digits.parse::<i32>().ok()
        })
    })
}

/// The permission request (or question) `req`.
#[derive(PartialEq)]
enum Persist {
    /// Rewrite the file, synced. For what decides whether something is sent or done again.
    Whole,
    /// While a turn runs, append the changed rows, synced (`Whole` outside one).
    Append,
    No,
}

/// Replacement rows a turn may append (or the size of the file, when that is larger) before the
/// file is written whole again.
const MAX_SUPERSEDING: u64 = 4 * 1024 * 1024;

/// Apply `f` to the newest item `pick` matches; returns that item if there was one.
fn newest(items: &mut [TranscriptItem], pick: impl Fn(&TranscriptItem) -> bool, f: impl FnOnce(&mut Item)) -> Vec<TranscriptItem> {
    items.iter_mut().rev().find(|i| pick(i)).map(|i| { f(&mut i.body); i.clone() }).into_iter().collect()
}

/// Close a permission card that is still open. Returns whether it was.
pub(crate) fn expire_permission(item: &mut Item) -> bool {
    let Item::Permission(PermissionAsk { status: s @ ReqStatus::Open, .. }) = item else { return false };
    *s = ReqStatus::Expired;
    true
}

/// What a crash leaves half done in a transcript: messages that may or may not have been sent,
/// tools that were running, and permission cards still open. Returns whether anything changed.
pub(crate) fn settle_after_crash(items: &mut [TranscriptItem]) -> bool {
    items.iter_mut().fold(false, |changed, i| {
        let hit = match &mut i.body {
            Item::User { status: s @ (Delivery::Pending | Delivery::Sending), .. } => { *s = Delivery::Uncertain; true }
            Item::Tool(ToolCall { status: s @ ToolStatus::Running, .. }) => { *s = ToolStatus::Interrupted; true }
            body @ Item::Permission(_) => expire_permission(body),
            Item::User { .. }
            | Item::Assistant { .. }
            | Item::System { .. }
            | Item::Tool(_)
            | Item::Report(_)
            | Item::Handoff { .. }
            | Item::Local { .. }
            | Item::Unknown(_) => false,
        };
        changed || hit
    })
}

/// What a new thread starts from; every field but the first three is optional.
pub(crate) struct NewThread<'a> {
    pub title: &'a str,
    pub prompt: &'a str,
    pub origin: ThreadOrigin,
    pub repo: Option<&'a str>,
    pub base: Option<&'a str>,
    pub kind: Option<ThreadKind>,
    pub provider: Option<&'a str>,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    /// A handoff packet the thread starts from.
    pub seed: Option<&'a str>,
    /// Optional explicit routing provenance override (`None` infers from origin + model/effort).
    pub routed_by: Option<crate::model::RoutedBy>,
}

impl<'a> NewThread<'a> {
    pub(crate) fn new(title: &'a str, prompt: &'a str, origin: ThreadOrigin) -> Self {
        NewThread { title, prompt, origin, repo: None, base: None, kind: None, provider: None, model: None, effort: None, seed: None, routed_by: None }
    }
}

/// Validate a requested thread `model` and `effort` against the provider's probed catalog,
/// falling back cleanly to the project defaults when empty, syntactically unknown, or unsupported.
pub(crate) fn resolve_thread_model_effort(
    probe: Option<&Probe>,
    requested_model: Option<&str>,
    requested_effort: Option<&str>,
    default_model: &str,
    default_effort: &str,
) -> (String, String) {
    let model = match requested_model.map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => {
            let catalog_known = probe.is_some_and(|pr| !pr.models.is_empty());
            if !catalog_known || probe.is_some_and(|pr| pr.models.iter().any(|known| known == m)) {
                m.to_owned()
            } else {
                default_model.to_owned()
            }
        }
        None => default_model.to_owned(),
    };

    let effort = match requested_effort.map(str::trim).filter(|e| !e.is_empty()) {
        Some(raw) => {
            let lower = raw.to_ascii_lowercase();
            let parsed = Effort::parse(&lower);
            let supported = probe
                .and_then(|pr| pr.model_thinking.get(&model))
                .filter(|levels| !levels.is_empty());
            match (parsed, supported) {
                (Some(eff), Some(levels)) if levels.iter().any(|l| l == eff.as_str()) => eff.as_str().to_owned(),
                (Some(eff), None) => eff.as_str().to_owned(),
                _ => default_effort.to_owned(),
            }
        }
        None => default_effort.to_owned(),
    };

    (model, effort)
}

fn is_request(i: &TranscriptItem, req: &str) -> bool {
    matches!(&i.body, Item::Permission(PermissionAsk { id, .. }) if id == req)
}

fn repeats(last: (OutcomeStatus, &str), status: OutcomeStatus, text: &str, f: &TurnFacts) -> bool {
    let nothing_new = f.commits == 0 && !f.dirty && f.skipped == 0 && f.files.is_empty() && f.told.is_empty();
    nothing_new && last.0 == status && (status == OutcomeStatus::Ready || last.1 == text)
}

fn silenced_note(lines: &[String]) -> String {
    let list: Vec<String> = lines.iter().map(|l| format!("- `{l}`")).collect();
    format!("This turn skipped tests that already existed, or marked them as expected to fail. Make sure this does not hide a failure:\n{}", list.join("\n"))
}

/// Worker slots a project's threads take: live turns, plus threads that wait on an answer to
/// their question. `except` is left out of the second count (it is the thread asking for a slot).
fn slots_taken(p: &Proj, except: Option<&str>) -> usize {
    let live = p.live.values().filter(|l| l.holds_slot()).count();
    let waiting = p.rt.keys().filter(|tid| except != Some(tid.as_str()) && holds_answer_slot(p, tid)).count();
    live + waiting
}

/// A thread keeps its slot while it waits on the user's answer to a question it asked in this
/// app session. A usage-limit park is not a question: it frees the slot. So do a paused project
/// and a thread whose live turn already counts.
fn holds_answer_slot(p: &Proj, tid: &str) -> bool {
    p.meta.status == ProjectStatus::Active
        && p.rt.get(tid).is_some_and(|rt| rt.awaiting_answer)
        && p.threads.get(tid).is_some_and(|t| t.state.wait().is_some_and(|w| !matches!(w, Wait::Limit(_))))
        && !p.live.get(tid).is_some_and(|l| l.holds_slot())
}

/// The worker ceiling, safety-critical: a thread may take a slot while fewer than
/// [`HARD_MAX_PARALLEL`] workers run in the whole app (`total`) and fewer than its project's own
/// cap run in that project (`in_project`). The cap is clamped to `1..=HARD_MAX_PARALLEL`.
fn may_start(total: usize, in_project: usize, project_cap: usize) -> bool {
    total < HARD_MAX_PARALLEL && in_project < project_cap.clamp(1, HARD_MAX_PARALLEL)
}

/// The desktop notification's body when a usage limit parks a thread: "parked", then when Loom
/// resumes it, or that only a manual resume will.
pub fn park_notice(park: &LimitPark) -> String {
    match (park.resets_at, park.auto) {
        (Some(t), true) => format!("Parked on a usage limit. Loom resumes it after the reset, {}.", crate::clock::format_local(t)),
        (Some(t), false) => format!("Parked on a usage limit (it resets {}). Manual resume only: press Resume when you are ready.", crate::clock::format_local(t)),
        (None, _) => "Parked on a usage limit with no reset time reported. Manual resume only: press Resume when you are ready.".to_owned(),
    }
}

/// Why a usage-limit park waits for the user instead of resuming alone.
pub(crate) enum ManualWhy {
    AutoOff,
    AlreadyContinued,
    ResetPassed,
}

/// What the thread says when a usage limit parks it. Manual-only parks say exactly that, and why.
pub(crate) fn park_text(park: &LimitPark, why: ManualWhy) -> String {
    match (park.resets_at, park.auto) {
        (Some(t), true) => format!("Usage limit reached. It resets {}. This thread is parked; Loom will resume it shortly after the reset, and nothing will be re-sent.", crate::clock::format_local(t)),
        (Some(t), false) => {
            let why = match why {
                ManualWhy::AutoOff => "auto-resume is off for this project",
                ManualWhy::AlreadyContinued => "it already resumed once for this limit and was stopped again",
                ManualWhy::ResetPassed => "that time has already passed",
            };
            format!("Usage limit reached. It resets {}. This thread is parked for manual resume only ({why}): press Resume when you are ready. Nothing will be re-sent.", crate::clock::format_local(t))
        }
        (None, _) => "Usage limit reached. The CLI did not report a reset time, so this thread is parked for manual resume only: press Resume once your limit has reset. Nothing will be re-sent.".to_owned(),
    }
}

type PermCancelSlot = Arc<Mutex<(bool, Option<Arc<dyn Cancel>>)>>;

pub(crate) struct PendingPermReview {
    pub seq: u64,
    pub provider: String,
    pub model: String,
    pub tool: String,
    pub detail: String,
    pub input: serde_json::Value,
    pub reach: ScopeReach,
    pub started_unix: i64,
    pub label: String,
    pub cancel: PermCancelSlot,
}

impl PendingPermReview {
    pub fn cancel(&self) {
        let mut g = self.cancel.lock().unwrap_or_else(|e| e.into_inner());
        g.0 = true;
        if let Some(c) = g.1.as_ref() { c.cancel(); }
    }
}

pub(super) fn new_live(run: u64, now: MonoInstant) -> Live {
    Live { session: None, run, pgid: 0, in_turn: false, idle_since: None, stream: StreamBuf::new(now), rules: HashMap::new(), scopes: HashMap::new(), stderr_tail: VecDeque::new(), preparing: false, pending_turns: 0, gap_since: None, steering: VecDeque::new(), action: String::new(), action_since: 0, turn_started: 0, turn_started_mono: None, last_event: 0, stop_deadline: None, progress_at: 0, api_retry: None, running: Vec::new(), planned_wait: None, read_roots: Vec::new(), write_roots: Vec::new(), requested_effort: None, session_cost_usd: 0.0, tool_started_at: HashMap::new(), loop_guard: Default::default(), denials: Default::default(), pending_writes: HashMap::new(), turn_declared_writes: Vec::new(), turn_declared_omitted: 0, perm_reviews: HashMap::new(), perm_review_seq: 0 }
}

/// What preparing a thread's workspace did.
pub(crate) struct Prepared {
    /// `(base_oid, base)` of a new worktree, for the hub to persist.
    pub pinned: Option<(String, String)>,
    /// Whether the new worktree's build folder started from a seed (`crate::builds`).
    pub seed: crate::builds::SeedOutcome,
    /// Calm note when the bounded pre-fork fetch failed and fell back to the local base.
    pub fetch_note: Option<String>,
    /// Resolved git identity (`(cache_key, identity)`) computed off-actor on `loom-prep-*`.
    pub git_identity: Option<(super::GitIdentityKey, crate::git::GitIdentity)>,
}

/// Runs on a worker thread: fetch `origin/<base>` (bounded, graceful offline fallback), create the
/// worktree (or work folder), start a new worktree's build folder from a seed under `seeds` (the
/// worktree root; `None` when Reuse recent builds is off), and run the repo's setup command. This
/// thread writes no project files but `setup_log`, the setup command's output when it fails.
fn prepare(t: &ThreadMeta, slug: &str, repo: Option<&Repo>, env: &[(String, String)], seeds: Option<&std::path::Path>, fetch_timeout: std::time::Duration, setup_log: &std::path::Path) -> anyhow::Result<Prepared> {
    let cwd = PathBuf::from(&t.cwd);
    match (repo, &t.workspace) {
        (Some(r), Workspace::Worktree { branch, base, base_oid, .. }) => {
            let repo_path = PathBuf::from(&r.path);
            let base = Some(base.clone()).filter(|b| !b.is_empty()).map(Ok).unwrap_or_else(|| crate::git::current_branch(&repo_path))?;
            let (oid, fetch_note) = match base_oid {
                // Pinned already, by an earlier preparation of this worktree.
                Some(oid) => (oid.clone(), None),
                // Fetch `origin/<base>` (bounded) and pin the base commit once, falling back cleanly offline.
                None => crate::git::fresh_base_oid(&repo_path, &base, fetch_timeout)?,
            };
            // Idempotent: a preparation interrupted at any point (a quit during setup, a crash
            // mid-create) picks the same worktree up again, or clears the partial folder.
            // A forked thread starts at `t.start_oid` while keeping `base_oid` pinned to `oid`.
            let checkout_oid = t.start_oid.as_deref().unwrap_or(&oid);
            let ready = crate::git::ensure_worktree(&repo_path, branch, &cwd, checkout_oid)?;
            // Before the setup command, so a build it runs starts from the seed too.
            let seed = match (ready, seeds) {
                (crate::git::WorktreeReady::Created, Some(root)) => crate::builds::seed_worktree(root, slug, &r.name, &cwd, env),
                _ => crate::builds::SeedOutcome::Nothing,
            };
            let git_identity = run_setup_cmd(&repo_path, &cwd, &r.setup_cmd, env, Some(setup_log))?;
            Ok(Prepared { pinned: Some((oid, base)), seed, fetch_note, git_identity })
        }
        _ => {
            std::fs::create_dir_all(&cwd)?;
            Ok(Prepared { pinned: None, seed: crate::builds::SeedOutcome::Nothing, fetch_note: None, git_identity: None })
        }
    }
}

/// How much of each stream of a failed setup command its log keeps (the end, where errors are).
const SETUP_LOG_KEEP: usize = 32 * 1024;

/// Keep what a failed setup command printed in `log`, for the Failed card's "Setup log"; a
/// setup that worked leaves no log. Best effort: a log that cannot be written is not an error.
fn write_setup_log(log: &std::path::Path, cmd: &str, out: &std::process::Output) {
    if out.status.success() {
        let _ = std::fs::remove_file(log);
        return;
    }
    let tail = |bytes: &[u8]| {
        let text = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(SETUP_LOG_KEEP)..]).into_owned();
        text.trim().to_owned()
    };
    let body = format!("$ {cmd}\n{}\n\n--- stdout ---\n{}\n\n--- stderr ---\n{}\n", out.status, tail(&out.stdout), tail(&out.stderr));
    if let Some(dir) = log.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(log, body);
}

/// One line of live resource facts. Fields Loom does not know are left out, never guessed.
fn status_line(now: i64, stall_after_secs: u64, budget: Option<(f64, f64)>, usage_resets: Option<i64>) -> String {
    let mut s = format!("<loom_status now=\"{}\" stall_after=\"{} min\"", crate::clock::format_local(now), stall_after_secs.div_ceil(60));
    if let Some((used, limit)) = budget {
        s.push_str(&format!(" budget=\"${used:.2} of ${limit:.2}\""));
    }
    if let Some(r) = usage_resets {
        s.push_str(&format!(" usage_limit_resets=\"{}\"", crate::clock::format_local(r)));
    }
    s.push_str("/>");
    s
}

/// Extract candidate file/directory paths from a thread's title, initial prompt, persisted
/// `memory_paths.txt`, optional message text, and explicit extra paths.
fn thread_target_paths(title: &str, dir: &std::path::Path, extra: &str, extra_paths: &[String]) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_to_string(dir.join("memory_paths.txt"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    let prompt = std::fs::read_to_string(dir.join("prompt.md")).unwrap_or_default();
    let mut combined = String::with_capacity(title.len() + prompt.len() + extra.len() + 2);
    combined.push_str(title);
    combined.push('\n');
    combined.push_str(&prompt);
    if !extra.is_empty() {
        combined.push('\n');
        combined.push_str(extra);
    }
    for p in crate::memory::extract_paths(&combined).into_iter().chain(extra_paths.iter().cloned()) {
        let p = p.trim().to_owned();
        if !p.is_empty() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// Like [`thread_target_paths`], and persists the merged path set to `memory_paths.txt` so
/// paths from earlier turns and changed worktree files carry forward monotonically.
fn accumulate_thread_target_paths(store: &Store, title: &str, dir: &std::path::Path, extra: &str, extra_paths: &[String]) -> Vec<String> {
    let paths = thread_target_paths(title, dir, extra, extra_paths);
    if !paths.is_empty() && dir.exists() {
        let mut buf = paths.join("\n");
        buf.push('\n');
        let _ = store.write_atomic(&dir.join("memory_paths.txt"), buf.as_bytes());
    }
    paths
}

/// The standing context every new thread starts with.
/// Static instructions and contracts come first so consecutive threads share a large prompt-cache
/// prefix; per-thread identity, workspace, memory, safeguards, and peer list follow at the end.
#[expect(clippy::too_many_arguments, reason = "each argument is a separate input of the brief; a struct for them comes with the thread model cut")]
fn compose_brief(p: &Project, set: &Settings, t: &ThreadMeta, others: &[(String, String)], app_instructions: &str, instructions: &str, principles_digest: &str, mem: &Memory, checks: &[crate::checks::Check], checks_head: Option<&str>, dir: &std::path::Path, outbox: &std::path::Path, stall_after_secs: u64) -> String {
    let mut out = format!("You are a worker thread in the Loom project \"{}\".", p.name);
    if !p.goal.trim().is_empty() { out.push_str(&format!(" Project goal: {}", p.goal.trim())); }
    out.push_str("\nA coordinator routes work to you; your report at the end of each turn is what it and the user see first.\n");
    if !app_instructions.trim().is_empty() { out.push_str(&format!("\n## Instructions for every project\n\n{}\n", app_instructions.trim())); }
    if !instructions.trim().is_empty() { out.push_str(&format!("\n## Project instructions\n\n{}\n", instructions.trim())); }
    if !principles_digest.trim().is_empty() { out.push_str(&bound_principles_digest(principles_digest)); }
    out.push_str("\nIf you need a decision from the user, do not guess. For a quick choice that blocks you mid-task, use the AskUserQuestion tool: the user answers in the thread and your turn continues. Otherwise end the turn with a report whose status is needs_input.\n");
    // The composers' slash picker puts `/skill-name` anywhere in a message, and every message
    // opens with a `<loom_status/>` line, so the CLI does not expand it as a command: say what it means.
    out.push_str("A message can ask for a skill as `/skill-name`, at its start or after a space anywhere in it: read its `SKILL.md` and follow it for that request. The words after the name are its arguments.\n");
    out.push_str(&format!(
        "Loom reports a thread as stalled after {} minutes with no progress; before a longer deliberate wait, write a ```loom-wait {{\"minutes\": 30, \"job\": \"what you are waiting for\"}}``` fence. Do not stop to write hand-off notes because a budget looks low: Loom parks and resumes threads.\n",
        stall_after_secs.div_ceil(60)
    ));
    out.push_str(crate::steps::PI_BRIEF);
    out.push_str(&format!("\n## Reply style\n\n{}", crate::pills::reply_style()));
    out.push_str(&format!("\n## Generative UI\n\n{}", crate::openui::prompt_section()));
    out.push_str(&format!("\n## Report contract\n\n{}\n", report::CONTRACT));
    out.push_str(&suggest_repos_line(p));

    // Per-thread dynamic tail (keeps the large static contract above cacheable across threads).
    out.push_str(&format!("\n# Loom thread {} — {}\n", t.id, t.title));
    if set.memory_enabled {
        let target_paths = thread_target_paths(&t.title, dir, "", &[]);
        let index = mem.brief_index(&target_paths, crate::memory::INDEX_MAX_CHARS);
        out.push_str(&format!(
            "\n## Project memory\n\nIndex (open the files under `{}` when an entry is relevant; never write there):\n\n{}\n",
            mem.dir.display(),
            index.trim()
        ));
    }
    out.push_str("\n## Workspace\n\n");
    match (&t.repo(), &t.branch()) {
        (Some(repo), Some(branch)) => {
            let base = t.base().unwrap_or("the base branch");
            out.push_str(&format!(
                "You are in a private git worktree of `{repo}` at `{}` on branch `{branch}`, forked from `origin/{base}` (falling back to `{base}` when offline).\nCommit your work on this branch. Never push, never switch branches, and never touch other worktrees or the main checkout. If you rebase, target `origin/{base}` (or `{base}` when no `origin/{base}` exists) and leave no stale `REBASE_HEAD`. Loom sets `commit.gpgsign=false` and propagates your configured git identity; do not pass `GIT_CONFIG_GLOBAL=/dev/null` or guess `user.email` for real branch commits or rebases (Hub signs at Land).\n",
                t.cwd,
            ));
        }
        (Some(repo), None) => out.push_str(&format!("You are working directly in the `{repo}` repository at `{}` (no worktree). Other threads may edit it at the same time. Never push.\n", t.cwd)),
        _ => out.push_str(&format!("This is a research/writing thread with a private work folder at `{}`.\n", t.cwd)),
    }
    out.push_str(&format!(
        "Put deliverables the user should see (documents, summaries, exports) in `{}` (also `$LOOM_OUTBOX`) and list their names in your report.\nProject context files are under `{}`.\n",
        outbox.display(),
        dir.parent().and_then(|d| d.parent()).map(|d| d.join("library")).unwrap_or_default().display()
    ));
    out.push_str(&crate::checks::brief_section(checks, checks_head));
    out.push_str("\n## Other threads\n\nYou can message another thread of this project through \"messages\" in your report (see the contract above). Message one only when its work depends on yours or yours on its; everything else goes in your summary for the coordinator.");
    if others.is_empty() {
        out.push_str(" No other threads are open right now; ones started later can still be messaged by id.\n");
    } else {
        out.push_str(" Open when you started:\n\n");
        for (id, title) in others {
            out.push_str(&format!("- {id}: {title}\n"));
        }
    }
    out
}

/// Hard safety guard (Safeguard #3): enforce `<= DIGEST_MAX_BYTES` (2,400 B) ceiling on the
/// Principles Digest injected in `compose_brief()`'s static prefix before `# Loom thread`.
fn bound_principles_digest(raw: &str) -> String {
    if raw.len() <= crate::principles::DIGEST_MAX_BYTES {
        return raw.to_owned();
    }
    let mut s = crate::principles::truncate_utf8(raw, crate::principles::DIGEST_MAX_BYTES - 1);
    s.push('\n');
    s
}

/// How a thread names where a suggested thread runs. Threads cannot see the project's
/// repositories otherwise, and a code suggestion without one would start as research.
fn suggest_repos_line(p: &Project) -> String {
    let names: Vec<String> = p.repos.iter().map(|r| format!("`{}`", r.name)).collect();
    match names.as_slice() {
        [] => "This project has no repositories: every suggested thread is a research thread.\n".into(),
        [only] => format!("In \"suggest_threads\", code work runs in {only} (its own worktree, branch and Review); set \"repo\":{} and \"kind\":\"code\". For research or writing with no code changes, set \"kind\":\"research\".\n", serde_json::json!(p.repos[0].name)),
        _ => format!("In \"suggest_threads\", set \"repo\" to the name of one of this project's repositories ({}) and \"kind\":\"code\" for code work (its own worktree, branch and Review). For research or writing with no code changes, set \"kind\":\"research\".\n", names.join(", ")),
    }
}

/// Plain one-line permission reason persisted on `ThreadMeta.reason` so the sidebar can show
/// `"allow Bash to run make test"` even for projects whose transcripts are not loaded.
/// Takes the first line only, clips at 100 chars, and preserves shell syntax like `$(...)` and `[...]`.
fn permission_reason(tool: &str, detail: &str) -> String {
    let first_line = detail.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let cleaned = first_line.replace('`', "");
    let clipped = clip(&cleaned, 100);
    let label = crate::activity::tool_label(tool);
    if clipped.is_empty() {
        return format!("allow {label}");
    }
    match tool.to_ascii_lowercase().as_str() {
        "bash" | "shell" | "exec" => format!("allow {label} to run {clipped}"),
        "read" | "write" | "edit" | "multiedit" => format!("allow {label} on {clipped}"),
        _ => format!("allow {label} {clipped}"),
    }
}

/// A compact one-line rendering of a tool input for the transcript pill.
/// The argument that names a tool call's work. Claude names tools `Bash`/`Read` with a
/// `file_path`; Pi names them `bash`/`read` with a `path`. Only input with no telling key is kept
/// as JSON.
fn tool_detail(name: &str, input: &serde_json::Value) -> String {
    let pick = |keys: &[&str]| keys.iter().find_map(|k| input.get(*k).and_then(|v| v.as_str()).filter(|v| !v.trim().is_empty()).map(str::to_owned));
    let lower = name.to_ascii_lowercase();
    let s = match lower.as_str() {
        "bash" | "shell" | "exec" => pick(&["command", "cmd"]),
        "read" | "write" | "edit" | "multiedit" | "notebookedit" | "ls" => pick(&["file_path", "path", "notebook_path"]),
        "glob" | "grep" | "find" => pick(&["pattern", "path"]),
        "webfetch" | "fetch" => pick(&["url"]),
        "websearch" => pick(&["query"]),
        "task" | "agent" => pick(&["description", "prompt"]),
        _ => None,
    }
    .or_else(|| if name.starts_with("mcp__") { None } else { pick(&["command", "file_path", "path", "pattern", "url", "query", "description"]) })
    .unwrap_or_else(|| if input.is_null() || input.as_object().is_some_and(|o| o.is_empty()) { String::new() } else { input.to_string() });
    clip(s.trim(), if matches!(lower.as_str(), "bash" | "shell" | "exec") { 2048 } else { 300 })
}

/// Permission-card detail: keeps the full path/command word for word and appends a compact size or
/// diff summary for file writes and edits (`path · 48 lines`, `path · −3 +12 lines`).
fn permission_detail(name: &str, input: &serde_json::Value) -> String {
    let base = tool_detail(name, input);
    let str_field = |keys: &[&str]| keys.iter().find_map(|k| input.get(*k).and_then(|v| v.as_str()));
    let summary = match name.to_ascii_lowercase().as_str() {
        "write" | "create" => str_field(&["content"]).filter(|s| !s.is_empty()).map(|c| {
            let n = c.lines().count();
            format!("{n} line{}", if n == 1 { "" } else { "s" })
        }),
        "edit" | "str_replace" => {
            let old = str_field(&["oldText", "old_string", "old"]);
            let new = str_field(&["newText", "new_string", "new"]);
            (old.is_some() || new.is_some()).then(|| {
                let o = old.map_or(0, |s| s.lines().count());
                let n = new.map_or(0, |s| s.lines().count());
                format!("−{o} +{n} lines")
            })
        }
        "multiedit" => input.get("edits").and_then(|v| v.as_array()).filter(|a| !a.is_empty()).map(|edits| {
            let (mut o, mut n) = (0usize, 0usize);
            for e in edits {
                o += e.get("old_string").or_else(|| e.get("oldText")).and_then(|v| v.as_str()).map_or(0, |s| s.lines().count());
                n += e.get("new_string").or_else(|| e.get("newText")).and_then(|v| v.as_str()).map_or(0, |s| s.lines().count());
            }
            let k = edits.len();
            format!("{k} edit{} (−{o} +{n} lines)", if k == 1 { "" } else { "s" })
        }),
        _ => None,
    };
    match summary {
        Some(s) if !base.is_empty() => format!("{base} · {s}"),
        Some(s) => s,
        None => base,
    }
}

/// Drop report `suggest_threads` items that duplicate an option's `follow_up` (by trimmed
/// case-insensitive title or prompt) while keeping unrelated proactive ideas for Coordinator.
fn filter_non_duplicate_suggestions(suggestions: &[Suggestion], options: &[crate::report::Choice]) -> Vec<Suggestion> {
    if options.is_empty() {
        return suggestions.to_vec();
    }
    let norm = |s: &str| s.trim().to_ascii_lowercase();
    suggestions
        .iter()
        .filter(|s| {
            let (st, sp) = (norm(&s.title), norm(&s.prompt));
            !options.iter().filter_map(|o| o.follow_up.as_ref()).any(|f| {
                (!st.is_empty() && norm(&f.title) == st) || (!sp.is_empty() && norm(&f.prompt) == sp)
            })
        })
        .cloned()
        .collect()
}

/// A decision card as plain lines for the coordinator: "1. Label: consequence (recommended)".
pub(crate) fn decision_lines(options: &[crate::report::Choice], recommended: Option<usize>) -> String {
    options
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let mut l = format!("  {}. {}", i + 1, c.label);
            if !c.description.is_empty() {
                l.push_str(&format!(": {}", c.description));
            }
            if recommended == Some(i) {
                l.push_str(" (recommended)");
            }
            l
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Resolve git identity for `cwd` and run the repository's `setup_cmd` (if configured) with
/// worker git config injected (`commit.gpgsign=false` + resolved identity). Shared by `prepare()`
/// and PR checkout worktrees.
pub(crate) fn run_setup_cmd(
    repo_path: &std::path::Path,
    cwd: &std::path::Path,
    setup_cmd: &str,
    env: &[(String, String)],
    setup_log: Option<&std::path::Path>,
) -> anyhow::Result<Option<(GitIdentityKey, crate::git::GitIdentity)>> {
    let identity = crate::git::configured_identity_with_env(cwd, env);
    if !setup_cmd.trim().is_empty() {
        let mut setup_env = env.to_vec();
        let inherited = std::env::var("GIT_CONFIG_COUNT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        inject_worker_git_config_with(&mut setup_env, inherited, &identity);
        let out = loom_engine::proc::output_locked(std::process::Command::new("/bin/sh").arg("-c").arg(setup_cmd).current_dir(cwd).envs(setup_env))?;
        if let Some(log) = setup_log {
            write_setup_log(log, setup_cmd, &out);
        }
        anyhow::ensure!(out.status.success(), "{}: {}", crate::model::SETUP_FAILED, clip(String::from_utf8_lossy(&out.stderr).trim(), 300));
    }
    Ok(Some(((repo_path.to_path_buf(), git_identity_env_key(env)), identity)))
}

/// Cache-key fingerprint of git-config-affecting env vars so changing project/app env invalidates
/// cached identities cleanly.
fn git_identity_env_key(env: &[(String, String)]) -> Vec<(String, String)> {
    let mut keys: Vec<(String, String)> = env
        .iter()
        .filter(|(k, v)| k.starts_with("GIT_CONFIG_") && !(k == "GIT_CONFIG_GLOBAL" && v.trim() == "/dev/null"))
        .cloned()
        .collect();
    keys.sort();
    keys
}

/// Inject `commit.gpgsign=false` plus resolved `user.name`/`user.email` via `GIT_CONFIG_*`
/// without touching `.git/config` or clobbering explicit `user.*` overrides in `env`.
fn inject_worker_git_config_with(env: &mut Vec<(String, String)>, inherited: usize, identity: &crate::git::GitIdentity) {
    append_git_config_with(env, inherited, "commit.gpgsign", "false");
    for (key, val) in [("user.name", identity.name.as_deref()), ("user.email", identity.email.as_deref())] {
        let already = env.iter().any(|(k, v)| k.starts_with("GIT_CONFIG_KEY_") && v.eq_ignore_ascii_case(key));
        if let Some(v) = val.map(str::trim).filter(|s| !s.is_empty() && !already) {
            append_git_config_with(env, inherited, key, v);
        }
    }
}

/// Append a `key=value` entry via git's `GIT_CONFIG_COUNT` / `GIT_CONFIG_KEY_N` /
/// `GIT_CONFIG_VALUE_N` env vars without clobbering existing entries or touching `.git/config`.
fn append_git_config_with(env: &mut Vec<(String, String)>, inherited: usize, key: &str, value: &str) {
    let base: usize = env
        .iter()
        .rev()
        .find(|(k, _)| k == "GIT_CONFIG_COUNT")
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(inherited);
    if let Some(slot) = env.iter_mut().rev().find(|(k, _)| k == "GIT_CONFIG_COUNT") {
        slot.1 = (base + 1).to_string();
    } else {
        env.push(("GIT_CONFIG_COUNT".to_owned(), (base + 1).to_string()));
    }
    env.push((format!("GIT_CONFIG_KEY_{base}"), key.to_owned()));
    env.push((format!("GIT_CONFIG_VALUE_{base}"), value.to_owned()));
}

struct SessionEnvAndRoots {
    env: Vec<(String, String)>,
    read_roots: Vec<PathBuf>,
}

struct ForkSource {
    src: ThreadMeta,
    src_base: String,
    repo_meta: Repo,
    worktree_root: PathBuf,
    head_oid: String,
    base_oid: Option<String>,
    src_working_or_dirty: bool,
}

struct OutboxPrepared {
    body: String,
    checks_write: Option<(PathBuf, String)>,
    had_seed: bool,
    had_pr_notice: bool,
}

struct ToolFinishArgs {
    id: String,
    is_error: bool,
    excerpt: String,
    duration_ms: Option<u64>,
    exit_code: Option<i32>,
}

struct CompletedTurnOutcome {
    completed: bool,
    turn_summary: String,
    safeguard_nudge: Option<(String, String)>,
    autopilot_takes_turn: bool,
    deferred_report: Option<(crate::checkin::PendingReport, bool)>,
    advisor_done: Option<(Option<String>, Vec<String>)>,
    scheduled_end: Option<super::schedule::ScheduledTurnEnd>,
}

impl CompletedTurnOutcome {
    fn non_completed(turn_summary: String) -> Self {
        Self { completed: false, turn_summary, safeguard_nudge: None, autopilot_takes_turn: false, deferred_report: None, advisor_done: None, scheduled_end: None }
    }
}

struct TurnReportExtras<'a> {
    answers: Option<&'a str>,
    sent: &'a [String],
    links: &'a [String],
    suggested: &'a [String],
    new_silenced: &'a [String],
    has_changes: bool,
    defer: bool,
    now: i64,
}

fn default_routed_by(origin: ThreadOrigin, has_override: bool) -> crate::model::RoutedBy {
    if !has_override {
        return crate::model::RoutedBy::Default;
    }
    match origin {
        ThreadOrigin::Coordinator | ThreadOrigin::Suggestion => crate::model::RoutedBy::Coordinator,
        ThreadOrigin::User => crate::model::RoutedBy::User,
        ThreadOrigin::Import | ThreadOrigin::Fork | ThreadOrigin::PullRequest | ThreadOrigin::Scheduled | ThreadOrigin::Other(_) => crate::model::RoutedBy::Default,
    }
}

fn apply_pending_model_to(t: &mut ThreadMeta, pm: &PendingModel) {
    t.ensure_initial_route();
    t.model = pm.model.clone();
    t.effort = pm.effort.clone();
    t.routed_by = crate::model::RoutedBy::User;
    t.model_notice = None;
    if let Some(rk) = t.resume_key.as_mut() {
        rk.model = t.model.clone();
        rk.effort = t.effort.clone();
    }
}

fn permission_mode_decision(perm_mode: PermissionMode, tool: &str, reach: &ScopeReach) -> Option<Decision> {
    let is_read = crate::scope::is_read_tool(tool);
    let is_edit = crate::scope::is_edit_tool(tool);
    match perm_mode {
        PermissionMode::Plan => Some(if is_read && reach.is_inside() {
            Decision::Allow
        } else {
            Decision::Deny { message: Some("This project is in plan mode; only read-only tools inside the worktree are allowed.".into()) }
        }),
        PermissionMode::Auto if !reach.is_always_ask() => Some(Decision::Allow),
        PermissionMode::AcceptEdits if (is_read || is_edit) && reach.is_inside() => Some(Decision::Allow),
        PermissionMode::Manual | PermissionMode::DontAsk if is_read && reach.is_inside() => Some(Decision::Allow),
        PermissionMode::Auto | PermissionMode::AcceptEdits | PermissionMode::Manual | PermissionMode::DontAsk => None,
    }
}

fn rule_auto_allow_status(
    thread: Option<&ThreadMeta>,
    meta: &Project,
    roots: (&[PathBuf], &[PathBuf]),
    tool: &str,
    input: &serde_json::Value,
    reach: &ScopeReach,
) -> Option<ReqStatus> {
    if reach.is_inside() && thread.is_some_and(|t| t.allowed_tools.iter().any(|x| x.eq_ignore_ascii_case(tool))) {
        return Some(ReqStatus::AllowedSession);
    }
    let cwd = thread.map(|t| PathBuf::from(&t.cwd)).unwrap_or_default();
    let home = crate::scope::home_dir();
    match reach {
        ScopeReach::Inside => meta.always_allow_tools.iter().any(|x| x.eq_ignore_ascii_case(tool)).then_some(ReqStatus::AllowedProject),
        ScopeReach::Outside { .. } => crate::scope::covered_by_grants_with_roots(tool, input, &cwd, &home, roots.0, roots.1, &meta.outside_grants).then_some(ReqStatus::AllowedOutside),
        ScopeReach::AlwaysAsk { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(state: &str, reason: &str) -> ThreadMeta {
        serde_json::from_value(serde_json::json!({"id": "t-0001", "title": "Fix flaky checkout total test", "state": state, "reason": reason, "provider": "pi", "native_session_id": "", "model": "", "effort": "", "kind": "", "cwd": "", "origin": "coordinator", "created": 0, "updated": 0})).unwrap()
    }

    #[test]
    fn exit_codes_are_read_from_failed_command_output() {
        assert_eq!(parse_exit_code_from_output("error: boom\nCommand exited with code 2", true), Some(2));
        assert_eq!(parse_exit_code_from_output("exit status: 127\n", true), Some(127));
        assert_eq!(parse_exit_code_from_output("Command exited with code 2", false), None);
        assert_eq!(parse_exit_code_from_output("plain failure", true), None);
    }

    #[test]
    fn a_crash_settles_what_was_in_flight_and_nothing_else() {
        let item = |n, body| TranscriptItem { n, ts: 0, body };
        let user = |n, status| item(n, Item::User { text: "go".into(), status, steer: None });
        let mut items = vec![user(1, Delivery::Pending), user(2, Delivery::Sending), user(3, Delivery::Sent), item(4, Item::Tool(ToolCall { text: String::new(), tool: "bash".into(), id: "c1".into(), status: ToolStatus::Running, detail: String::new(), step: String::new(), duration_ms: None, exit_code: None })), item(5, Item::Permission(PermissionAsk { text: String::new(), tool: "bash".into(), id: "r1".into(), status: ReqStatus::Open, detail: String::new(), scope: None, review: None }))];
        assert!(settle_after_crash(&mut items));
        let seen: Vec<String> = items.iter().map(|i| match &i.body {
            Item::User { status, .. } => format!("{status:?}"),
            Item::Tool(t) => format!("{:?}", t.status),
            Item::Permission(p) => format!("{:?}", p.status),
            Item::Assistant { .. }
            | Item::System { .. }
            | Item::Report(_)
            | Item::Handoff { .. }
            | Item::Local { .. }
            | Item::Unknown(_) => String::new(),
        }).collect();
        assert_eq!(seen, ["Uncertain", "Uncertain", "Sent", "Interrupted", "Expired"]);
        assert!(!settle_after_crash(&mut items), "settled twice changes nothing");
    }

    #[test]
    fn an_outcome_line_says_how_the_turn_ended_and_only_the_facts_it_has() {
        let f = |commits, skipped| TurnFacts { secs: 14 * 60 + 5, commits, skipped, ..TurnFacts::default() };
        assert_eq!(outcome_words(&meta("ready_for_review", ""), &f(2, 1)), Some((OutcomeStatus::Ready, "+2 commits · 14m · 1 skipped test".into())));
        assert_eq!(outcome_words(&meta("ready_for_review", ""), &f(0, 0)), Some((OutcomeStatus::Ready, "14m".into())), "no commit count it does not have");
        let done = TurnFacts { files: vec!["notes/repo-map.md".into()], ..TurnFacts::default() };
        assert_eq!(outcome_words(&meta("idle", ""), &done), Some((OutcomeStatus::Done, "wrote repo-map.md".into())));
        assert_eq!(outcome_words(&meta("idle", ""), &TurnFacts::default()), Some((OutcomeStatus::Done, String::new())));
        let asks = TurnFacts { question: Some("which locale\nlist?".into()), ..TurnFacts::default() };
        assert_eq!(outcome_words(&meta("waiting_on_you", "Needs your input"), &asks), Some((OutcomeStatus::Waiting, "asks: which locale list?".into())));
        assert_eq!(outcome_words(&meta("failed", "Error: rate limit (error 429)"), &TurnFacts::default()), Some((OutcomeStatus::Failed, "rate limit (error 429)".into())));
        assert_eq!(outcome_words(&meta("stopped", "Stopped by you"), &TurnFacts::default()), Some((OutcomeStatus::Stopped, String::new())));
        assert_eq!(outcome_words(&meta("working", ""), &TurnFacts::default()), None, "a turn that carries on has no outcome yet");
        assert_eq!(turn_length(45), "45s");
        assert_eq!(turn_length(3_900), "1h 05m");
    }

    #[test]
    fn a_turn_that_adds_nothing_writes_no_second_outcome_line() {
        let quiet = TurnFacts { secs: 60, ..TurnFacts::default() };
        assert!(repeats((OutcomeStatus::Ready, "+2 commits · 14m"), OutcomeStatus::Ready, "1m", &quiet), "Ready again with no work: no line");
        assert!(!repeats((OutcomeStatus::Waiting, "14m"), OutcomeStatus::Ready, "1m", &quiet), "a new status is news");
        for news in [
            TurnFacts { commits: 1, ..TurnFacts::default() },
            TurnFacts { dirty: true, ..TurnFacts::default() },
            TurnFacts { skipped: 1, ..TurnFacts::default() },
            TurnFacts { files: vec!["notes.md".into()], ..TurnFacts::default() },
            TurnFacts { told: vec![report::ThreadMessage { to: "t-0002".into(), text: "hi".into(), wait: false }], ..TurnFacts::default() },
        ] {
            assert!(!repeats((OutcomeStatus::Ready, "14m"), OutcomeStatus::Ready, "1m", &news), "a turn with work keeps its line");
        }
        assert!(repeats((OutcomeStatus::Waiting, "asks: which list?"), OutcomeStatus::Waiting, "asks: which list?", &quiet));
        assert!(!repeats((OutcomeStatus::Waiting, "asks: which list?"), OutcomeStatus::Waiting, "asks: which locale?", &quiet), "a new question is news");
    }

    #[test]
    fn the_project_cap_holds_up_to_the_app_ceiling() {
        assert!(may_start(0, 0, 2) && may_start(1, 1, 2));
        assert!(!may_start(2, 2, 2), "a project capped at 2: no third");
        assert!(may_start(2, 0, 2), "two running in another project do not use this project's slots");
        assert!(!may_start(1, 1, 1), "a project capped at 1");
        for n in 0..6 {
            assert!(may_start(n, n, 6), "a project capped at 6 with {n} running");
        }
        assert!(!may_start(6, 6, 6), "a project capped at 6: no seventh");
        assert!(!may_start(HARD_MAX_PARALLEL, 0, 2), "the app ceiling counts every project");
        assert!(!may_start(HARD_MAX_PARALLEL, HARD_MAX_PARALLEL, 50), "a cap above the ceiling is clamped");
        assert!(may_start(HARD_MAX_PARALLEL - 1, HARD_MAX_PARALLEL - 1, 50));
        assert!(may_start(0, 0, 0) && !may_start(1, 1, 0), "a cap of 0 is clamped to 1");
    }

    #[test]
    fn tool_details_are_short_and_readable() {
        assert_eq!(tool_detail("Bash", &serde_json::json!({"command": "cargo test"})), "cargo test");
        assert_eq!(tool_detail("Read", &serde_json::json!({"file_path": "/a/b.rs"})), "/a/b.rs");
        assert!(tool_detail("Custom", &serde_json::json!({"x": "y".repeat(900)})).chars().count() <= 300);
        assert_eq!(tool_detail("Custom", &serde_json::Value::Null), "");
    }

    #[test]
    fn pi_tool_details_name_the_work_not_the_json() {
        use serde_json::json;
        assert_eq!(tool_detail("bash", &json!({"command": "cd /w && git log -1", "timeout": 60})), "cd /w && git log -1");
        assert_eq!(tool_detail("read", &json!({"path": "/a/b.rs", "offset": 10})), "/a/b.rs");
        assert_eq!(tool_detail("write", &json!({"path": "/a/c.md", "content": "# Big\nbody"})), "/a/c.md");
        assert_eq!(tool_detail("edit", &json!({"path": "/a/b.rs", "oldText": "x", "newText": "y"})), "/a/b.rs");
        assert_eq!(tool_detail("grep", &json!({"pattern": "fn main", "path": "src"})), "fn main");
        assert_eq!(tool_detail("ls", &json!({"path": "src"})), "src");
        // An unknown tool with a telling key still reads as that key; an MCP call keeps its JSON
        // (the row picks the argument that names it).
        assert_eq!(tool_detail("todo", &json!({"path": "/x"})), "/x");
        assert_eq!(tool_detail("mcp__rex__run", &json!({"command": "ls"})), r#"{"command":"ls"}"#);
        assert_eq!(tool_detail("bash", &json!({})), "");
    }

    #[test]
    fn permission_detail_appends_compact_line_and_diff_summaries() {
        use serde_json::json;
        assert_eq!(permission_detail("write", &json!({"path": "/a/c.md", "content": "# Title\nbody\nmore"})), "/a/c.md · 3 lines");
        assert_eq!(permission_detail("write", &json!({"path": "/a/one.md", "content": "solo"})), "/a/one.md · 1 line");
        assert_eq!(permission_detail("edit", &json!({"path": "/a/b.rs", "oldText": "a\nb", "newText": "x\ny\nz"})), "/a/b.rs · −2 +3 lines");
        assert_eq!(
            permission_detail("MultiEdit", &json!({"file_path": "/a/b.rs", "edits": [{"old_string": "a", "new_string": "b\nc"}, {"old_string": "d\ne", "new_string": "f"}]})),
            "/a/b.rs · 2 edits (−3 +3 lines)"
        );
        assert_eq!(permission_detail("bash", &json!({"command": "cargo test"})), "cargo test");
    }

    #[test]
    fn permission_reason_keeps_first_line_shell_syntax_and_bounds_length() {
        assert_eq!(permission_reason("Bash", "make test\necho done"), "allow Bash to run make test");
        assert_eq!(permission_reason("Bash", "for i in $(seq 1 5); do [ -f a ] && echo $i; done"), "allow Bash to run for i in $(seq 1 5); do [ -f a ] && echo $i; done");
        assert_eq!(permission_reason("Write", "/tmp/a.rs"), "allow Write on /tmp/a.rs");
        assert_eq!(permission_reason("Bash", ""), "allow Bash");
        assert!(permission_reason("Bash", &"x".repeat(200)).chars().count() <= 130);
    }

    #[test]
    fn the_brief_teaches_generative_ui_before_the_report_contract() {
        let p: Project = serde_json::from_value(serde_json::json!({
            "id":"p1","slug":"demo","name":"Demo","goal":"","created":0,
            "coordinator":{"provider":"claude","model":"opus","effort":"low"},
            "threads":{"provider":"claude","model":"opus","effort":"medium"},"repos":[]
        }))
        .unwrap();
        let t: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id":"t-0001","title":"Audit","state":"working","provider":"claude","native_session_id":"s","model":"opus","effort":"medium",
            "kind":"research","cwd":"/w","origin":"coordinator","created":0,"updated":0
        }))
        .unwrap();
        let brief = compose_brief(&p, &p.effective(&Default::default()), &t, &[], "", "", "", &Memory::new("/tmp/loom-brief-memory"), &[], None, std::path::Path::new("/tmp/loom/projects/p/threads/t-0001"), std::path::Path::new("/tmp/loom-outbox/k/p/t-0001"), 1200);
        let (style, ui, contract) = (brief.find("## Reply style").expect("the reply style"), brief.find("## Generative UI").expect("the section"), brief.find("## Report contract").unwrap());
        assert!(style < ui && ui < contract);
        assert!(brief[style..ui].contains(&crate::pills::reply_style()));
        assert!(brief[style..ui].contains(crate::pills::SHELL_BLOCK_RULE), "threads put shell commands in sh blocks");
        assert!(brief[ui..contract].contains(&crate::openui::prompt_section()));
        assert!(brief[ui..contract].contains("```mermaid") && brief[ui..contract].contains("| Reply shape |"), "workers get the triggers");
        assert!(brief.contains("## Safeguards") && brief.contains("This thread has no safeguards yet."), "every brief carries the rules");

        let checks = vec![crate::checks::Check::new(1, "Run the migration", crate::checks::Origin::User, 0)];
        let brief_with_checks = compose_brief(&p, &p.effective(&Default::default()), &t, &[], "", "", "", &Memory::new("/tmp/loom-brief-memory"), &checks, Some("abc"), std::path::Path::new("/tmp/loom/projects/p/threads/t-0001"), std::path::Path::new("/tmp/loom-outbox/k/p/t-0001"), 1200);
        assert!(brief_with_checks.contains("## Safeguards\n\nSafeguards are risks you must prove"), "{brief_with_checks}");
        assert!(brief_with_checks.contains("- [1] Open · added by the user · Run the migration\n"), "{brief_with_checks}");
        assert!(brief.contains("stalled after 20 minutes") && brief.contains("```loom-wait") && brief.contains("Loom parks and resumes threads"));
        // A `/skill-name` anywhere in a message is a skill request, loaded from its SKILL.md.
        assert!(brief.contains("ask for a skill as `/skill-name`, at its start or after a space anywhere in it: read its `SKILL.md`"), "{brief}");
    }

    #[test]
    fn the_status_line_carries_only_known_facts() {
        let now = 1_800_000_000;
        let bare = status_line(now, 1200, None, None);
        assert_eq!(bare, format!("<loom_status now=\"{}\" stall_after=\"20 min\"/>", crate::clock::format_local(now)));
        let full = status_line(now, 1200, Some((3.456, 5.0)), Some(now + 3600));
        assert!(full.contains(" budget=\"$3.46 of $5.00\""), "{full}");
        assert!(full.contains(&format!(" usage_limit_resets=\"{}\"", crate::clock::format_local(now + 3600))), "{full}");
        assert!(!full.contains('\n') && full.ends_with("/>"));
    }

    #[test]
    fn the_brief_puts_app_instructions_before_project_instructions() {
        let p: Project = serde_json::from_value(serde_json::json!({"id":"p1","slug":"demo","name":"Demo","created":0})).unwrap();
        let t: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id":"t-0001","title":"Audit","state":"working","provider":"pi","native_session_id":"s","model":"m","effort":"low",
            "kind":"research","cwd":"/w","origin":"coordinator","created":0,"updated":0
        }))
        .unwrap();
        let brief = |app: &str, project: &str| compose_brief(&p, &p.effective(&Default::default()), &t, &[], app, project, "", &Memory::new("/tmp/loom-brief-memory"), &[], None, std::path::Path::new("/tmp/t"), std::path::Path::new("/tmp/o"), 1200);
        let both = brief("Write in plain English.", "Use Rust 2024.");
        let (app, own) = (both.find("## Instructions for every project\n\nWrite in plain English.").expect("app layer"), both.find("## Project instructions\n\nUse Rust 2024.").expect("project layer"));
        assert!(app < own, "app-level first");
        assert!(!brief("", "Use Rust 2024.").contains("## Instructions for every project"));
        assert!(!brief("Write in plain English.", " ").contains("## Project instructions"));
    }

    #[test]
    fn safeguard_nudge_skipped_when_not_idle_does_not_drop_coordinator_report() {
        let dir = std::env::temp_dir().join(format!("loom-bug1-nudge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut opts = HubOptions::new(&dir, Box::new(|_| {}));
        opts.providers = Some(Vec::new());
        let mut hub = Hub::new(opts, tx);
        let p: Project = serde_json::from_value(serde_json::json!({
            "id": "p1", "slug": "demo", "name": "Demo", "goal": "", "created": 1000,
            "safeguard_nudge": true, "repos": []
        }))
        .unwrap();
        hub.store.save_project(&p).unwrap();
        let t: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id": "t-0001", "title": "Fix bug", "state": "working", "provider": "pi",
            "native_session_id": "s1", "model": "m", "effort": "low", "kind": "research",
            "cwd": dir.to_string_lossy(), "origin": "coordinator", "created": 1000, "updated": 1000
        }))
        .unwrap();
        hub.store.save_thread("demo", &t).unwrap();
        hub.load_project("demo");
        hub.add_check("demo", "t-0001", "Verify edge case");
        // Simulate an owed follow-up turn (`pending_turns > 0`) when the current turn ends `done`.
        let mut live = new_live(1, MonoInstant::ZERO);
        live.pending_turns = 1;
        hub.projects.get_mut("demo").unwrap().live.insert("t-0001".into(), live);

        let reply = "Done.\n```loom-report\n{\"status\":\"done\",\"summary\":\"Finished part 1\"}\n```";
        hub.on_turn_ended("demo", "t-0001", EndReason::Completed, reply, "");

        let pending = &hub.projects["demo"].checkin.pending;
        assert!(
            pending.iter().any(|r| r.tid == "t-0001" && r.line.contains("Finished part 1")),
            "coordinator report must not be silently dropped when pending_turns > 0 skips the nudge: {pending:?}"
        );
        assert!(hub.projects["demo"].threads["t-0001"].safeguard_nudged_head.is_none(), "no nudge sent while not idle");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_git_config_adds_and_preserves_existing_entries() {
        let mut env = Vec::new();
        append_git_config_with(&mut env, 0, "commit.gpgsign", "false");
        assert_eq!(env, vec![
            ("GIT_CONFIG_COUNT".into(), "1".into()),
            ("GIT_CONFIG_KEY_0".into(), "commit.gpgsign".into()),
            ("GIT_CONFIG_VALUE_0".into(), "false".into()),
        ]);
        // Existing GIT_CONFIG_COUNT in env is incremented in place; earlier entries stay intact.
        append_git_config_with(&mut env, 0, "core.autocrlf", "false");
        assert_eq!(env, vec![
            ("GIT_CONFIG_COUNT".into(), "2".into()),
            ("GIT_CONFIG_KEY_0".into(), "commit.gpgsign".into()),
            ("GIT_CONFIG_VALUE_0".into(), "false".into()),
            ("GIT_CONFIG_KEY_1".into(), "core.autocrlf".into()),
            ("GIT_CONFIG_VALUE_1".into(), "false".into()),
        ]);
        // Inherited parent count is honoured when env has no GIT_CONFIG_COUNT yet.
        let mut env2 = Vec::new();
        append_git_config_with(&mut env2, 2, "commit.gpgsign", "false");
        assert_eq!(env2, vec![
            ("GIT_CONFIG_COUNT".into(), "3".into()),
            ("GIT_CONFIG_KEY_2".into(), "commit.gpgsign".into()),
            ("GIT_CONFIG_VALUE_2".into(), "false".into()),
        ]);
    }

    #[test]
    fn inject_worker_git_config_propagates_identity_without_clobbering_explicit_overrides() {
        let id = crate::git::GitIdentity {
            name: Some("Alex Rivera".into()),
            email: Some("alex@example.com".into()),
        };
        let mut env = Vec::new();
        inject_worker_git_config_with(&mut env, 0, &id);
        assert_eq!(env, vec![
            ("GIT_CONFIG_COUNT".into(), "3".into()),
            ("GIT_CONFIG_KEY_0".into(), "commit.gpgsign".into()),
            ("GIT_CONFIG_VALUE_0".into(), "false".into()),
            ("GIT_CONFIG_KEY_1".into(), "user.name".into()),
            ("GIT_CONFIG_VALUE_1".into(), "Alex Rivera".into()),
            ("GIT_CONFIG_KEY_2".into(), "user.email".into()),
            ("GIT_CONFIG_VALUE_2".into(), "alex@example.com".into()),
        ]);

        // An explicit user.email already in env is preserved while commit.gpgsign and user.name are added.
        let mut env_custom = vec![
            ("GIT_CONFIG_COUNT".into(), "1".into()),
            ("GIT_CONFIG_KEY_0".into(), "user.email".into()),
            ("GIT_CONFIG_VALUE_0".into(), "custom@example.com".into()),
        ];
        inject_worker_git_config_with(&mut env_custom, 0, &id);
        assert_eq!(env_custom, vec![
            ("GIT_CONFIG_COUNT".into(), "3".into()),
            ("GIT_CONFIG_KEY_0".into(), "user.email".into()),
            ("GIT_CONFIG_VALUE_0".into(), "custom@example.com".into()),
            ("GIT_CONFIG_KEY_1".into(), "commit.gpgsign".into()),
            ("GIT_CONFIG_VALUE_1".into(), "false".into()),
            ("GIT_CONFIG_KEY_2".into(), "user.name".into()),
            ("GIT_CONFIG_VALUE_2".into(), "Alex Rivera".into()),
        ]);
    }

    #[test]
    fn compose_brief_shares_large_static_prefix_across_threads() {
        let p: Project = serde_json::from_value(serde_json::json!({
            "id": "p1", "slug": "demo", "name": "Demo", "goal": "Ship v2 cleanly", "created": 0,
            "repos": [{"name": "app", "path": "/tmp/app", "base": "main", "use_worktree": true}]
        }))
        .unwrap();
        let set = p.effective(&Default::default());
        let t1: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id": "t-0001", "title": "Fix login timeout", "state": "working", "provider": "pi",
            "native_session_id": "s1", "model": "m", "effort": "medium", "kind": "code",
            "repo": "app", "branch": "loom/demo/t-0001-fix-login", "base": "main",
            "cwd": "/tmp/wt/t-0001", "origin": "coordinator", "created": 0, "updated": 0
        }))
        .unwrap();
        let t2: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id": "t-0002", "title": "Add billing receipt export", "state": "working", "provider": "pi",
            "native_session_id": "s2", "model": "m", "effort": "medium", "kind": "code",
            "repo": "app", "branch": "loom/demo/t-0002-billing", "base": "main",
            "cwd": "/tmp/wt/t-0002", "origin": "coordinator", "created": 10, "updated": 10
        }))
        .unwrap();
        let mem = Memory::new("/tmp/loom-brief-prefix-memory");
        let b1 = compose_brief(&p, &set, &t1, &[], "Always keep diffs small.", "Run cargo test.", "", &mem, &[], None, std::path::Path::new("/tmp/loom/projects/demo/threads/t-0001"), std::path::Path::new("/tmp/outbox/t-0001"), 1200);
        let b2 = compose_brief(&p, &set, &t2, &[("t-0001".into(), "Fix login timeout".into())], "Always keep diffs small.", "Run cargo test.", "", &mem, &[], None, std::path::Path::new("/tmp/loom/projects/demo/threads/t-0002"), std::path::Path::new("/tmp/outbox/t-0002"), 1200);
        let shared = b1.bytes().zip(b2.bytes()).take_while(|(a, b)| a == b).count();
        assert!(
            shared >= 8_000,
            "expected >= 8,000 bytes of identical static prefix between two threads in the same project, got {shared} bytes"
        );
    }

    #[test]
    fn compose_brief_injects_principles_digest_before_thread_header_under_2400_bytes_for_100kb_doc() {
        let dir = std::env::temp_dir().join(format!("loom-brief-prin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo_dir = dir.join("loom-repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let mut huge_design = String::from("# Design System: Loom\n\n**The Five Inks Rule.** Five state inks only.\n**The One Filled Button Rule.** One Contrast button per region.\n");
        for i in 0..2_600 {
            huge_design.push_str(&format!("- Long specification line {i} for typography, layout, and contrast checks.\n"));
        }
        assert!(huge_design.len() > 100_000, "test doc must exceed 100 KB");
        std::fs::write(repo_dir.join("DESIGN.md"), &huge_design).unwrap();

        let p: Project = serde_json::from_value(serde_json::json!({
            "id": "p1", "slug": "demo", "name": "Demo", "goal": "Ship cleanly", "created": 0,
            "repos": [{"name": "loom", "path": repo_dir.to_string_lossy(), "base": "main", "use_worktree": true}]
        }))
        .unwrap();
        let set = p.effective(&Default::default());
        let t1: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id": "t-0001", "title": "First task", "state": "working", "provider": "pi",
            "native_session_id": "s1", "model": "m", "effort": "medium", "kind": "code",
            "repo": "loom", "branch": "loom/t1", "base": "main", "cwd": "/tmp/wt/t1",
            "origin": "coordinator", "created": 0, "updated": 0
        }))
        .unwrap();
        let t2: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id": "t-0002", "title": "Second task", "state": "working", "provider": "pi",
            "native_session_id": "s2", "model": "m", "effort": "medium", "kind": "code",
            "repo": "loom", "branch": "loom/t2", "base": "main", "cwd": "/tmp/wt/t2",
            "origin": "coordinator", "created": 10, "updated": 10
        }))
        .unwrap();

        let mut reg = crate::principles::PrinciplesRegistry { version: 1, ..Default::default() };
        let mut entry = crate::principles::PrincipleEntry {
            id: "design-rules".into(), title: "Design Rules".into(),
            source: crate::principles::PrincipleSource::RepoFile { repo: "loom".into(), rel_path: "DESIGN.md".into() },
            always_inject: true, digest: String::new(), custom_digest: false,
            full_bytes: 0, content_hash: String::new(), updated_at: 0, seq: 1,
        };
        assert!(crate::principles::refresh_entry_from_disk(&mut entry, &p.repos, &dir, 100));
        reg.entries.push(entry);
        let section = crate::principles::format_brief_section(&reg, &p.repos, &dir);
        assert!(section.len() <= crate::principles::DIGEST_MAX_BYTES, "section len={}", section.len());

        let mem = Memory::new("/tmp/loom-brief-prin-mem");
        let b1 = compose_brief(&p, &set, &t1, &[], "", "Run gate.", &section, &mem, &[], None, std::path::Path::new("/tmp/t1"), std::path::Path::new("/tmp/o1"), 1200);
        let b2 = compose_brief(&p, &set, &t2, &[], "", "Run gate.", &section, &mem, &[], None, std::path::Path::new("/tmp/t2"), std::path::Path::new("/tmp/o2"), 1200);

        let prin_pos = b1.find("## Lasting principles").expect("principles section present");
        let thread_pos = b1.find("# Loom thread t-0001").expect("thread header present");
        assert!(prin_pos < thread_pos, "Principles Digest must appear strictly before `# Loom thread`");
        let shared = b1.bytes().zip(b2.bytes()).take_while(|(a, b)| a == b).count();
        assert!(shared > prin_pos + section.len(), "Principles Digest must sit inside the shared static prefix");

        // Even if an oversized raw digest string were passed directly, compose_brief enforces <= 2,400 B.
        let huge_raw = format!("\n## Lasting principles\n\n{}\n", "X".repeat(10_000));
        let b_clamped = compose_brief(&p, &set, &t1, &[], "", "", &huge_raw, &mem, &[], None, std::path::Path::new("/tmp/t1"), std::path::Path::new("/tmp/o1"), 1200);
        let p_start = b_clamped.find("\n## Lasting principles").unwrap();
        let next_sec = b_clamped[p_start + 1..].find("\nIf you need a decision").unwrap() + p_start + 1;
        assert!(next_sec - p_start <= crate::principles::DIGEST_MAX_BYTES, "clamped section len={}", next_sec - p_start);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn setup_demo_hub(tag: &str) -> (Hub, Arc<Mutex<Vec<UiEvent>>>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("loom-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(Mutex::new(Vec::<UiEvent>::new()));
        let ev_sink = events.clone();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut opts = HubOptions::new(&dir, Box::new(move |e| ev_sink.lock().unwrap().push(e)));
        opts.providers = Some(vec![Arc::new(loom_engine::pi::Pi::at("/usr/bin/pi"))]);
        let mut hub = Hub::new(opts, tx);
        let p: Project = serde_json::from_value(serde_json::json!({ "id": "p1", "slug": "demo", "name": "Demo", "goal": "", "created": 1000, "repos": [] })).unwrap();
        hub.store.save_project(&p).unwrap();
        hub.load_project("demo");
        (hub, events, dir)
    }

    fn user_queued_event(text: &str) -> QueuedEvent {
        QueuedEvent {
            seq: 1,
            event: crate::coordinator::prompt::Event::UserMessage { id: "m-1".into(), text: text.into(), attachments: Vec::new() },
            id: "m-1".into(),
            hop: 0,
            attempt: 0,
            origin: Origin::User,
            inbox_taken: 0,
            inbox_skip: 0,
            friction_taken: Vec::new(),
            told_taken: Vec::new(),
            repair_note: None,
            immediate: false,
            from_project_query: false,
        }
    }

    #[test]
    fn release_freeze_guards_coordinator_suggestions_and_direct_starts() {
        let (mut hub, events, dir) = setup_demo_hub("release-freeze");
        hub.handle_msg(HubMsg::Cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::FreezeNewThreads(true) }));
        assert!(hub.projects["demo"].meta.freeze_new_threads && hub.store.load_project("demo").unwrap().freeze_new_threads);

        events.lock().unwrap().clear();
        assert!(hub.start_thread("demo", NewThread::new("Direct", "do work", ThreadOrigin::User)).is_none());
        assert!(hub.projects["demo"].threads.is_empty());
        assert!(events.lock().unwrap().iter().any(|e| matches!(e, UiEvent::Toast(msg) if msg == RELEASE_FREEZE_TOAST)));

        events.lock().unwrap().clear();
        let action = crate::coordinator::envelope::Action::StartThread { title: "Frozen work".into(), prompt: "implement feature".into(), repo: None, base: None, kind: Some("research".into()), provider: None, model: None, effort: None, done_when: Vec::new(), after: Vec::new() };
        let q = user_queued_event("go");
        let mut read_batch = super::coord::PendingReadBatch::new();
        let res = hub.execute_one("demo", &q, 0, &action, false, &mut read_batch, &[]);
        assert!(res.contains("downgraded to suggestion"), "unexpected action result: {res}");
        assert!(hub.projects["demo"].threads.is_empty());
        let card_entry = hub.projects["demo"].conv.iter().find_map(|e| matches!(&e.body, ConvBody::Suggestions(_)).then_some(e.n)).expect("downgraded suggestion card");

        events.lock().unwrap().clear();
        hub.start_suggestion("demo", card_entry, Some(0));
        assert!(hub.projects["demo"].threads.is_empty());
        assert!(events.lock().unwrap().iter().any(|e| matches!(e, UiEvent::Toast(msg) if msg == RELEASE_FREEZE_TOAST)));

        hub.handle_msg(HubMsg::Cmd(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::FreezeNewThreads(false) }));
        assert!(!hub.projects["demo"].meta.freeze_new_threads);
        hub.start_suggestion("demo", card_entry, Some(0));
        assert_eq!(hub.projects["demo"].threads.len(), 1, "unfrozen project must start the suggestion");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_thread_model_effort_validates_against_probed_catalog() {
        let mut thinking = std::collections::BTreeMap::new();
        thinking.insert("anthropic/claude-opus-5-5".to_owned(), vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()]);
        thinking.insert("google/gemini-no-think".to_owned(), vec!["off".into()]);
        let probe = Probe {
            provider: "pi".into(),
            models: vec!["anthropic/claude-opus-5-5".into(), "google/gemini-no-think".into()],
            model_thinking: thinking,
            ..Probe::default()
        };

        // Valid effort on default model is accepted (case-normalized).
        assert_eq!(
            resolve_thread_model_effort(Some(&probe), None, Some("HIGH"), "anthropic/claude-opus-5-5", "medium"),
            ("anthropic/claude-opus-5-5".into(), "high".into())
        );
        // Invalid model falls back to default_model; valid effort on default_model still applies.
        assert_eq!(
            resolve_thread_model_effort(Some(&probe), Some("anthropic/nonexistent"), Some("low"), "anthropic/claude-opus-5-5", "medium"),
            ("anthropic/claude-opus-5-5".into(), "low".into())
        );
        // Effort unsupported by the resolved model falls back to default_effort.
        assert_eq!(
            resolve_thread_model_effort(Some(&probe), None, Some("max"), "anthropic/claude-opus-5-5", "medium"),
            ("anthropic/claude-opus-5-5".into(), "medium".into())
        );
        // Effort validated against the selected valid model's thinking levels.
        assert_eq!(
            resolve_thread_model_effort(Some(&probe), Some("google/gemini-no-think"), Some("high"), "anthropic/claude-opus-5-5", "medium"),
            ("google/gemini-no-think".into(), "medium".into())
        );
        assert_eq!(
            resolve_thread_model_effort(Some(&probe), Some("google/gemini-no-think"), Some("off"), "anthropic/claude-opus-5-5", "medium"),
            ("google/gemini-no-think".into(), "off".into())
        );
        // Unknown/hallucinated effort falls back even when probe has no catalog.
        assert_eq!(
            resolve_thread_model_effort(None, Some("custom/model"), Some("turbo"), "anthropic/claude-opus-5-5", "medium"),
            ("custom/model".into(), "medium".into())
        );
        // Blank strings fall back to defaults.
        assert_eq!(
            resolve_thread_model_effort(Some(&probe), Some("  "), Some(""), "anthropic/claude-opus-5-5", "medium"),
            ("anthropic/claude-opus-5-5".into(), "medium".into())
        );
    }

    #[test]
    fn create_thread_validates_coordinator_model_and_effort_and_downgrade_preserves_effort() {
        let (mut hub, _events, dir) = setup_demo_hub("effort-catalog");
        let mut thinking = std::collections::BTreeMap::new();
        thinking.insert("anthropic/claude-opus-5-5".to_owned(), vec!["low".into(), "medium".into(), "high".into()]);
        hub.probes = vec![Probe { provider: "pi".into(), path: Some(PathBuf::from("/usr/bin/pi")), models: vec!["anthropic/claude-opus-5-5".into()], model_thinking: thinking, ..Probe::default() }];
        hub.projects.get_mut("demo").unwrap().meta.threads = Some(AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "medium".into() });

        let tid_bad = hub.create_thread("demo", NewThread { model: Some("bogus/model"), effort: Some("max"), ..NewThread::new("Bad routing", "prompt", ThreadOrigin::Coordinator) }).expect("thread created");
        assert_eq!((hub.projects["demo"].threads[&tid_bad].model.as_str(), hub.projects["demo"].threads[&tid_bad].effort.as_str()), ("anthropic/claude-opus-5-5", "medium"));

        let tid_good = hub.create_thread("demo", NewThread { model: None, effort: Some("high"), ..NewThread::new("Deep work", "prompt", ThreadOrigin::Coordinator) }).expect("thread created");
        assert_eq!((hub.projects["demo"].threads[&tid_good].model.as_str(), hub.projects["demo"].threads[&tid_good].effort.as_str()), ("anthropic/claude-opus-5-5", "high"));

        hub.projects.get_mut("demo").unwrap().meta.require_go_ahead = Some(true);
        let action = crate::coordinator::envelope::Action::StartThread { title: "Rebase branch".into(), prompt: "Rebase onto origin/main".into(), repo: None, base: None, kind: Some("research".into()), provider: None, model: None, effort: Some("low".into()), done_when: Vec::new(), after: Vec::new() };
        let q = user_queued_event("rebase");
        let mut read_batch = super::coord::PendingReadBatch::new();
        assert!(hub.execute_one("demo", &q, 0, &action, false, &mut read_batch, &[]).contains("downgraded to suggestion"));
        let (card_entry, sugg_effort) = hub.projects["demo"].conv.iter().find_map(|e| if let ConvBody::Suggestions(c) = &e.body { Some((e.n, c.items.first().and_then(|i| i.effort.clone()))) } else { None }).expect("downgraded suggestion card");
        assert_eq!(sugg_effort.as_deref(), Some("low"));

        hub.start_suggestion("demo", card_entry, Some(0));
        let started_tid = hub.projects["demo"].conv.iter().find_map(|e| if let ConvBody::Suggestions(c) = &e.body && e.n == card_entry { c.items[0].started.clone() } else { None }).expect("suggestion started");
        assert_eq!(hub.projects["demo"].threads[&started_tid].effort, "low");
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct DummySession;
    impl loom_engine::Session for DummySession {
        fn send(&mut self, _: &str, _: loom_engine::Delivery) -> anyhow::Result<loom_engine::Sent> { Ok(loom_engine::Sent::Started) }
        fn answer_permission(&mut self, _: &str, _: loom_engine::Decision) -> anyhow::Result<()> { Ok(()) }
        fn interrupt(&mut self) -> anyhow::Result<()> { Ok(()) }
        fn close(&mut self) {}
        fn pgid(&self) -> i32 { 0 }
        fn is_alive(&mut self) -> bool { true }
    }

    fn assert_force_stop_model_switch_provenance(hub: &mut Hub, clock: &Arc<ManualClock>) {
        use crate::model::RoutedBy;
        let t_prep = hub.create_thread("demo", NewThread { effort: Some("high"), ..NewThread::new("Prep switch", "go", ThreadOrigin::Coordinator) }).expect("prep thread");
        let mut prep_live = new_live(1, clock.monotonic());
        prep_live.preparing = true;
        hub.projects.get_mut("demo").unwrap().live.insert(t_prep.clone(), prep_live);
        let prep_model = hub.projects["demo"].threads[&t_prep].model.clone();
        hub.force_stop_and_switch_thread_model("demo", &t_prep, prep_model, "low".into());
        assert_eq!((hub.projects["demo"].threads[&t_prep].effort.as_str(), hub.projects["demo"].threads[&t_prep].routed_by), ("low", RoutedBy::User));

        let t_force = hub.create_thread("demo", NewThread { effort: Some("low"), ..NewThread::new("Force switch", "go", ThreadOrigin::Coordinator) }).expect("force thread");
        let mut force_live = new_live(1, clock.monotonic());
        force_live.in_turn = true;
        hub.projects.get_mut("demo").unwrap().live.insert(t_force.clone(), force_live);
        let force_model = hub.projects["demo"].threads[&t_force].model.clone();
        hub.force_stop_and_switch_thread_model("demo", &t_force, force_model, "high".into());
        assert_eq!((hub.projects["demo"].threads[&t_force].effort.as_str(), hub.projects["demo"].threads[&t_force].routed_by), ("high", RoutedBy::User));
    }

    #[test]
    fn thread_routing_provenance_and_turn_usage_telemetry() {
        use crate::model::RoutedBy;

        let dir = std::env::temp_dir().join(format!("loom-telemetry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let clock = Arc::new(ManualClock::new(1_700_000_000));
        let (tx, _rx) = std::sync::mpsc::channel();
        let (sink, _ui_rx) = channel_sink();
        let mut opts = HubOptions::new(dir.clone(), sink);
        opts.clock = Some(clock.clone());
        opts.exclusive = false;
        let mut hub = Hub::new(opts, tx);
        let p: Project = serde_json::from_value(serde_json::json!({ "id": "p1", "slug": "demo", "name": "Demo", "goal": "", "created": 1000, "repos": [] })).unwrap();
        hub.store.save_project(&p).unwrap();
        hub.load_project("demo");

        let t_coord = hub.create_thread("demo", NewThread { effort: Some("high"), ..NewThread::new("Routed", "go", ThreadOrigin::Coordinator) }).expect("coord thread");
        assert_eq!((hub.projects["demo"].threads[&t_coord].routed_by, hub.projects["demo"].threads[&t_coord].effort.as_str()), (RoutedBy::Coordinator, "high"));

        let t_def = hub.create_thread("demo", NewThread::new("Defaulted", "go", ThreadOrigin::Coordinator)).expect("default thread");
        assert_eq!(hub.projects["demo"].threads[&t_def].routed_by, RoutedBy::Default);
        let cur_model = hub.projects["demo"].threads[&t_def].model.clone();
        hub.set_thread_model("demo", &t_def, cur_model, "low".into());
        assert_eq!((hub.projects["demo"].threads[&t_def].routed_by, hub.projects["demo"].threads[&t_def].effort.as_str()), (RoutedBy::User, "low"));

        let mut live = new_live(1, clock.monotonic());
        live.session = Some(Box::new(DummySession));
        live.in_turn = true;
        live.pending_turns = 1;
        live.turn_started = clock.now_unix();
        live.turn_started_mono = Some(clock.monotonic());
        hub.projects.get_mut("demo").unwrap().live.insert(t_coord.clone(), live);
        clock.advance(Duration::from_millis(2_500));

        let u = loom_engine::TurnUsage { input: 100, output: 25, cost_total_usd: Some(0.12), model: Some("test-model".into()), ..Default::default() };
        hub.on_agent("demo", &t_coord, 1, AgentEvent::TurnEnded { reason: EndReason::Completed, final_text: "done".into(), structured: None, usage: Some(u) });
        let rows = hub.store.usage("demo");
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].effort.as_deref(), rows[0].duration_ms, rows[0].routed_by, rows[0].cost_usd), (Some("high"), Some(2_500), Some(RoutedBy::Coordinator), Some(0.12)));

        let t_busy = hub.create_thread("demo", NewThread { effort: Some("high"), ..NewThread::new("Busy switch", "go", ThreadOrigin::Coordinator) }).expect("busy thread");
        let mut busy_live = new_live(1, clock.monotonic());
        busy_live.session = Some(Box::new(DummySession));
        busy_live.in_turn = true;
        hub.projects.get_mut("demo").unwrap().live.insert(t_busy.clone(), busy_live);
        let busy_model = hub.projects["demo"].threads[&t_busy].model.clone();
        hub.set_thread_model("demo", &t_busy, busy_model.clone(), "medium".into());
        assert_eq!((&hub.projects["demo"].threads[&t_busy].pending_model, hub.projects["demo"].threads[&t_busy].routed_by), (&Some(PendingModel { model: busy_model, effort: "medium".into() }), RoutedBy::Coordinator));

        hub.projects.get_mut("demo").unwrap().live.remove(&t_busy);
        let _ = hub.ensure_session("demo", &t_busy);
        let after = &hub.projects["demo"].threads[&t_busy];
        assert_eq!((after.effort.as_str(), &after.pending_model, after.routed_by), ("medium", &None, RoutedBy::User));

        assert_force_stop_model_switch_provenance(&mut hub, &clock);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
