//! Worker threads: creation, worktrees, sessions, delivery, the event stream and the report loop.

use super::*;
use crate::report::{self, ReportStatus};
use crate::thread_fsm::{self, Ev};
use loom_engine::{Delivery, EndReason, SessionSpec};

/// How many thread-to-thread hops a chain of messages may take before the user or the
/// coordinator speaks: A→B→A→B… stops at this depth.
pub(crate) const MAX_PEER_HOPS: u8 = 6;

impl Hub {
    /// Threads that hold a worker slot right now, across every project (the hard ceiling is per app).
    fn running_total(&self) -> usize {
        self.projects.values().map(|p| p.live.values().filter(|l| l.holds_slot()).count()).sum()
    }
    fn running_in(&self, slug: &str) -> usize {
        self.projects.get(slug).map(|p| p.live.values().filter(|l| l.holds_slot()).count()).unwrap_or(0)
    }
    /// May this thread take a worker slot now? The hard ceiling of 2, except for a member of an
    /// active fan-out group, which may start while fewer than 4 run (`crate::fanout::may_start`).
    pub(crate) fn has_slot_for(&self, slug: &str, tid: &str) -> bool {
        let cap = self.projects.get(slug).map(|p| p.meta.parallel_cap()).unwrap_or(1);
        crate::fanout::may_start(self.running_total(), self.running_in(slug), cap, self.fanout_member_active(slug, tid))
    }
    /// Workers holding a slot right now, across every project (tests and the fan-out dialog).
    pub(crate) fn workers_running(&self) -> usize {
        self.running_total()
    }

    pub(crate) fn save_thread(&self, slug: &str, tid: &str) {
        if let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)) {
            if let Err(e) = self.store.save_thread(slug, t) {
                self.toast(format!("Could not save thread {tid}: {e}"));
            }
        }
    }

    pub(crate) fn thread_mut(&mut self, slug: &str, tid: &str) -> Option<&mut ThreadMeta> {
        self.projects.get_mut(slug)?.threads.get_mut(tid)
    }

    /// Step the FSM, persist, and tell the UI.
    pub(crate) fn set_state(&mut self, slug: &str, tid: &str, ev: &Ev) {
        let now = self.now();
        let Some(t) = self.thread_mut(slug, tid) else { return };
        let before = t.state;
        let (state, reason) = thread_fsm::apply(t.state, &t.reason, ev);
        t.state = state;
        t.reason = reason;
        t.updated = now;
        t.resolved_at = (state == ThreadState::Resolved).then_some(now);
        let (title, reason) = (t.title.clone(), t.reason.clone());
        let park = t.limit_park.clone();
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        if state != before && state == ThreadState::WaitingOnYou {
            // A usage-limit park is not a question for the user: it says "parked" and when (or
            // whether) Loom resumes it.
            let (kind, body) = match (ev, park) {
                (Ev::UsageLimit { .. }, Some(park)) => ("thread_parked", park_notice(&park)),
                _ => ("thread_needs_input", reason),
            };
            self.emit(UiEvent::Notify { slug: slug.to_owned(), kind, title, body });
            self.emit(UiEvent::Attention { slug: slug.to_owned() });
        } else if state != before && state == ThreadState::Failed {
            // A failure needs the user as much as a question does: notify, and count it.
            self.emit(UiEvent::Notify { slug: slug.to_owned(), kind: "thread_error", title, body: reason });
            self.emit(UiEvent::Attention { slug: slug.to_owned() });
        } else if state != before && state == ThreadState::ReadyForReview {
            self.emit(UiEvent::Attention { slug: slug.to_owned() });
        }
    }

    // ---- transcript -------------------------------------------------------------------------

    pub(crate) fn rt(&mut self, slug: &str, tid: &str) -> Option<&mut ThreadRt> {
        let items = self.store.transcript(slug, tid);
        let p = self.projects.get_mut(slug)?;
        let rt = p.rt.entry(tid.to_owned()).or_default();
        if !rt.loaded {
            rt.items = items;
            rt.loaded = true;
        }
        Some(rt)
    }

    /// Append a transcript item: disk first, then the UI.
    pub(crate) fn tr_push(&mut self, slug: &str, tid: &str, kind: &str, text: impl Into<String>, f: impl FnOnce(&mut TranscriptItem)) -> u64 {
        let now = self.now();
        let path = self.store.transcript_path(slug, tid);
        let Some(rt) = self.rt(slug, tid) else { return 0 };
        let n = rt.items.last().map(|i| i.n + 1).unwrap_or(1);
        let mut item = TranscriptItem { n, ts: now, kind: kind.to_owned(), text: text.into(), tool: String::new(), id: String::new(), status: String::new(), detail: String::new(), ..Default::default() };
        f(&mut item);
        rt.items.push(item.clone());
        let _ = store::append_jsonl(&path, &item);
        self.emit(UiEvent::TranscriptItem { slug: slug.to_owned(), tid: tid.to_owned(), item });
        n
    }

    /// Update the newest item matching `pick` and rewrite the transcript atomically.
    pub(crate) fn tr_update(&mut self, slug: &str, tid: &str, pick: impl Fn(&TranscriptItem) -> bool, f: impl FnOnce(&mut TranscriptItem)) {
        let path = self.store.transcript_path(slug, tid);
        let Some(rt) = self.rt(slug, tid) else { return };
        let Some(item) = rt.items.iter_mut().rev().find(|i| pick(i)) else { return };
        f(item);
        let item = item.clone();
        let _ = store::write_jsonl(&path, &rt.items);
        self.emit(UiEvent::TranscriptItem { slug: slug.to_owned(), tid: tid.to_owned(), item });
    }

    pub(crate) fn open_thread(&mut self, slug: &str, tid: &str) {
        let Some(rt) = self.rt(slug, tid) else { return };
        let items = rt.items.clone();
        self.emit(UiEvent::Transcript { slug: slug.to_owned(), tid: tid.to_owned(), items });
        let text = self.projects.get(slug).and_then(|p| p.live.get(tid)).map(|l| l.stream.clone()).unwrap_or_default();
        self.emit(UiEvent::ThreadStream { slug: slug.to_owned(), tid: tid.to_owned(), text });
        self.emit_checkpoints(slug, tid);
        self.emit_comments(slug, tid);
    }

    // ---- creation ---------------------------------------------------------------------------

    /// Create a thread (validated), persist it, show its card, and queue its first prompt.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_thread(
        &mut self,
        slug: &str,
        title: &str,
        prompt: &str,
        repo: Option<&str>,
        base: Option<&str>,
        kind: Option<&str>,
        provider: Option<&str>,
        model: Option<&str>,
        effort: Option<&str>,
        origin: &str,
    ) -> Option<String> {
        let tid = self.create_thread(slug, title, prompt, repo, base, kind, provider, model, effort, origin, true)?;
        self.start_queued();
        Some(tid)
    }

    /// [`Hub::start_thread`] without giving out worker slots: the caller finishes setting the
    /// thread up (a fan-out pins its base) and then calls `start_queued`. `card`: show a thread
    /// card in the conversation.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_thread(
        &mut self,
        slug: &str,
        title: &str,
        prompt: &str,
        repo: Option<&str>,
        base: Option<&str>,
        kind: Option<&str>,
        provider: Option<&str>,
        model: Option<&str>,
        effort: Option<&str>,
        origin: &str,
        card: bool,
    ) -> Option<String> {
        let now = self.now();
        let worktree_root = self.store.worktree_root(&self.cfg);
        let p = self.projects.get_mut(slug)?;
        if prompt.trim().is_empty() {
            self.note(slug, "A thread was not started: it had no prompt.");
            return None;
        }
        // Executor allowlist: the repo must be one this project registered.
        let repo_meta = match repo.map(str::trim).filter(|r| !r.is_empty()) {
            Some(name) => match p.meta.repo(name).cloned() {
                Some(r) => Some(r),
                None => {
                    let known = p.meta.repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
                    self.note(slug, format!("A thread was not started: `{name}` is not one of this project's repositories ({known})."));
                    return None;
                }
            },
            None => None,
        };
        if let (Some(r), Some(b)) = (&repo_meta, base.map(str::trim).filter(|b| !b.is_empty())) {
            if !crate::git::is_local_branch(std::path::Path::new(&r.path), b) {
                self.note(slug, format!("A thread was not started: `{}` is not a local branch of `{}`.", clip(b, 60), r.name));
                return None;
            }
        }
        let p = self.projects.get_mut(slug)?;
        // Daily fuse.
        let day = now.div_euclid(86_400);
        if p.meta.fuse_day != day {
            p.meta.fuse_day = day;
            p.meta.fuse_count = 0;
        }
        if p.meta.fuse_count >= DAILY_THREAD_FUSE {
            self.note(slug, format!("A thread was not started: this project already started {DAILY_THREAD_FUSE} threads today."));
            return None;
        }
        p.meta.fuse_count += 1;

        let provider_id = provider.filter(|v| self.providers.contains_key(*v)).map(str::to_owned).unwrap_or_else(|| p.meta.threads.provider.clone());
        let tid = format!("t-{:04}", p.meta.next_thread);
        p.meta.next_thread += 1;
        let title = clip(title.trim().lines().next().unwrap_or("Untitled"), 80);
        let name = format!("{tid}-{}", slugify(&title, 28));
        let dir = self.store.thread_dir(slug, &tid);
        let (kind, cwd, branch, base_name) = match &repo_meta {
            Some(r) if r.use_worktree => ("code", worktree_root.join(slug).join(&r.name).join(&name), Some(format!("loom/{slug}/{name}")), Some(base.map(str::to_owned).filter(|b| !b.is_empty()).unwrap_or_else(|| r.base.clone()))),
            // Worktree off: run in the repository itself (the Settings toggle warns about concurrent edits).
            Some(r) => ("code", PathBuf::from(&r.path), None, Some(r.base.clone())),
            None => (if kind == Some("code") { "research" } else { kind.unwrap_or("research") }, dir.join("work"), None, None),
        };
        let model = model.unwrap_or(&p.meta.threads.model);
        let effort = effort.unwrap_or(&p.meta.threads.effort);
        let (model, effort) = if provider_id == "codex" {
            (crate::handoff::model_for("codex", model, ""), crate::handoff::effort_for("codex", effort))
        } else if p.meta.threads.provider == "codex" {
            (crate::handoff::model_for(&provider_id, model, "opus"), crate::handoff::effort_for(&provider_id, effort))
        } else {
            (model.to_owned(), effort.to_owned())
        };
        let meta = ThreadMeta {
            id: tid.clone(),
            title: title.clone(),
            state: ThreadState::Queued,
            reason: String::new(),
            provider: provider_id,
            native_session_id: uuid::Uuid::new_v4().to_string(),
            model,
            effort,
            kind: if kind == "code" { "code".into() } else { "research".into() },
            repo: repo_meta.as_ref().map(|r| r.name.clone()),
            base: base_name,
            base_oid: None,
            branch,
            cwd: cwd.to_string_lossy().into_owned(),
            origin: origin.to_owned(),
            created: now,
            updated: now,
            resolved_at: None,
            turns: 0,
            started: false,
            memory_rev: String::new(),
            context_hash: String::new(),
            git: GitFacts::default(),
            last_report: String::new(),
            cost_checkpoint_usd: 0.0,
            limit_resets_at: None,
            run_seq: 0,
            pending_prompt: true,
            allowed_tools: Vec::new(),
            // Running directly in the repository (worktree off) needs no preparation.
            prepared: repo_meta.as_ref().is_some_and(|r| !r.use_worktree),
            limit_continued: false,
            limit_park: None,
            reseed: false,
            checkpoint_tree: None,
            segments: Vec::new(),
            seed_packet: None,
            fanout: None,
            pr: None,
            archived: false,
            work_secs: 0,
            imported: None,
        };
        let _ = std::fs::create_dir_all(dir.join("outbox"));
        let _ = std::fs::create_dir_all(dir.join("reports"));
        let _ = store::write_atomic(&dir.join("prompt.md"), prompt.as_bytes());
        p.threads.insert(tid.clone(), meta);
        self.save_project(slug);
        self.save_thread(slug, &tid);
        self.take_pending_seed(slug, &tid);
        if card {
            self.conv_push(slug, "thread_card", title, |e| {
                e.thread = Some(tid.clone());
                e.asked = prompt.trim().to_owned();
            });
        }
        // The first prompt is persisted as a pending message, then delivered when a slot is free.
        let n = self.tr_push(slug, &tid, "user", prompt.trim(), |i| i.status = "pending".into());
        if let Some(rt) = self.rt(slug, &tid) {
            rt.outbox.push_back((n, prompt.trim().to_owned()));
        }
        self.set_state(slug, &tid, &Ev::Enqueued);
        Some(tid)
    }

    /// Give free worker slots to queued threads, oldest first.
    pub(crate) fn start_queued(&mut self) {
        loop {
            let mut next: Option<(String, String, i64)> = None;
            for (slug, p) in &self.projects {
                if p.meta.status != ProjectStatus::Active {
                    continue;
                }
                // Per thread: a fan-out member may fit where another thread does not.
                for t in p.threads.values().filter(|t| t.state == ThreadState::Queued && self.has_slot_for(slug, &t.id)) {
                    // A thread whose handoff is being prepared waits: it must start on its new provider.
                    let waiting = p.rt.get(&t.id).is_some_and(|rt| !rt.outbox.is_empty()) && !p.handoffs.contains_key(&t.id);
                    let busy = p.live.get(&t.id).is_some_and(|l| l.holds_slot());
                    if waiting && !busy && next.as_ref().is_none_or(|n| t.updated < n.2) {
                        next = Some((slug.clone(), t.id.clone(), t.updated));
                    }
                }
            }
            let Some((slug, tid, _)) = next else { break };
            self.begin(&slug, &tid);
        }
        self.update_keep_awake();
    }

    /// Take a slot for the thread: create its worktree if needed (off the hub thread), then deliver.
    fn begin(&mut self, slug: &str, tid: &str) {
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
        let live = p.live.entry(tid.to_owned()).or_insert_with(|| new_live(0));
        live.preparing = true;
        let repo = t.repo.as_deref().and_then(|r| p.meta.repo(r)).cloned();
        let env: Vec<(String, String)> = p.meta.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let tx = self.tx.clone();
        let (slug_o, tid_o) = (slug.to_owned(), tid.to_owned());
        std::thread::Builder::new()
            .name(format!("loom-prep-{tid}"))
            .spawn(move || {
                let result = prepare(&t, repo.as_ref(), &env).map_err(|e| format!("{e:#}"));
                let _ = tx.send(HubMsg::Prepared { slug: slug_o, tid: tid_o, result });
            })
            .expect("spawn prepare");
    }

    pub(crate) fn on_prepared(&mut self, slug: &str, tid: &str, result: Result<Option<(String, String)>, String>) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        // Fenced: the preparation must still be the one this thread is waiting on. A pause or
        // quit in the meantime drained the `Live`; the thread then simply stays queued.
        let still_wanted = p.live.get(tid).is_some_and(|l| l.preparing);
        if let Some(l) = p.live.get_mut(tid) {
            l.preparing = false;
        }
        match result {
            Ok(pinned) => {
                if let Some(t) = p.threads.get_mut(tid) {
                    t.prepared = true;
                    if let Some((oid, base)) = pinned {
                        t.base_oid = Some(oid);
                        t.base = Some(base);
                    }
                }
                let active = p.meta.status == ProjectStatus::Active;
                self.save_thread(slug, tid);
                // The thread's starting point: what "revert everything" goes back to.
                if self.checkpoints(slug, tid).is_empty() {
                    self.checkpoint(slug, tid, "start", "Start of the thread");
                }
                if still_wanted && active {
                    self.flush_outbox(slug, tid);
                } else {
                    // Nothing was dispatched: the first prompt is still pending and will start
                    // when the project resumes and a slot is free.
                    if let Some(p) = self.projects.get_mut(slug) {
                        if p.live.get(tid).is_some_and(|l| l.session.is_none()) {
                            p.live.remove(tid);
                        }
                    }
                    self.set_state(slug, tid, &Ev::Enqueued);
                }
            }
            Err(e) => {
                // Never drop a live worker because a stray preparation failed.
                if p.live.get(tid).is_some_and(|l| l.session.is_none()) {
                    p.live.remove(tid);
                }
                if still_wanted {
                    self.tr_push(slug, tid, "system", format!("Could not prepare the workspace: {e}"), |_| {});
                    self.set_state(slug, tid, &Ev::TurnError(format!("workspace could not be created: {}", clip(&e, 200))));
                }
                self.start_queued();
            }
        }
    }

    // ---- sessions and delivery --------------------------------------------------------------

    /// Accept a message for a thread: persist it as pending, then deliver when a slot allows.
    /// The thread composer comes straight here; it never goes through the coordinator.
    pub(crate) fn send_to_thread(&mut self, slug: &str, tid: &str, text: &str) {
        let text = text.trim();
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)) else {
            self.toast(format!("Thread {tid} not found"));
            return;
        };
        if text.is_empty() {
            return;
        }
        if t.archived || self.fanout_pending_archive(slug, tid) {
            self.toast(ARCHIVED_REFUSAL);
            return;
        }
        if let Some(why) = self.import_refusal(slug, tid) {
            return self.toast(format!("Not sent. {why}"));
        }
        if t.state == ThreadState::Resolved {
            self.set_state(slug, tid, &Ev::Woken);
        }
        let n = self.tr_push(slug, tid, "user", text, |i| i.status = "pending".into());
        if let Some(rt) = self.rt(slug, tid) {
            rt.outbox.push_back((n, text.to_owned()));
            // A thread message sets this again right after; any other sender starts a new chain.
            rt.peer_hops = 0;
        }
        self.dispatch_outbox(slug, tid);
    }

    /// Find the thread a report's message is for: its id, or a title that matches exactly one
    /// thread (ignoring case). Refuses the sender itself, archived threads and read-only imports.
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
        if t.archived || self.fanout_pending_archive(slug, &t.id) {
            return Err(format!("{} is archived", t.id));
        }
        if let Some(why) = self.import_refusal(slug, &t.id) {
            return Err(why);
        }
        Ok(t.id.clone())
    }

    /// Deliver a finished turn's thread messages. Each becomes a normal message to the target
    /// (it steers, starts or queues a turn there, and wakes a resolved thread). Every outcome is
    /// written in the sender's transcript; the returned lines go to the coordinator.
    pub(crate) fn deliver_thread_messages(&mut self, slug: &str, from: &str, from_title: &str, msgs: &[report::ThreadMessage]) -> Vec<String> {
        let mut sent = Vec::new();
        for m in msgs {
            let to = match self.resolve_peer(slug, from, &m.to) {
                Ok(to) => to,
                Err(why) => {
                    self.tr_push(slug, from, "system", format!("Message to {} not delivered: {why}.", m.to), |_| {});
                    continue;
                }
            };
            // The depth of the chain this message continues: one more than the message that
            // started the sender's turn (zero when the user or the coordinator started it).
            let hops = self.rt(slug, from).map_or(0, |r| r.peer_hops).saturating_add(1);
            if hops > MAX_PEER_HOPS {
                self.tr_push(slug, from, "system", format!("Message to {to} not delivered: threads have passed {MAX_PEER_HOPS} messages in a row with no word from you or the coordinator. The coordinator has the message in this turn's report."), |_| {});
                sent.push(format!("{to} (not delivered, too many thread messages in a row): {}", clip(&m.text, 300)));
                continue;
            }
            let to_title = self.projects.get(slug).and_then(|p| p.threads.get(&to)).map(|t| t.title.clone()).unwrap_or_default();
            let text = format!("Message from thread {from} \"{from_title}\":\n\n{}\n\n(To answer, add {{\"to\":\"{from}\",\"text\":\"...\"}} to \"messages\" in your report.)", m.text);
            self.send_to_thread(slug, &to, &text);
            if let Some(r) = self.rt(slug, &to) {
                r.peer_hops = hops;
            }
            self.tr_push(slug, from, "system", format!("Sent to {to} \"{to_title}\": {}", clip(&m.text, 300)), |_| {});
            sent.push(format!("{to} \"{to_title}\": {}", clip(&m.text, 300)));
        }
        sent
    }

    /// Resume a failed or stopped thread: the same session continues, told only that it was cut
    /// off. Nothing from the cut-off turn is re-sent. Any other state is left alone.
    pub(crate) fn resume_thread(&mut self, slug: &str, tid: &str) {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)) else { return };
        let msg = match t.state {
            ThreadState::Failed => "Your last turn failed or your process died before it finished. Check the state of your work (files, branch) and continue where you left off.",
            ThreadState::Stopped => "Your last turn was stopped before it finished. Check the state of your work and continue where you left off.",
            _ => return,
        };
        self.tr_push(slug, tid, "system", "Resumed by you.", |_| {});
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: "Resumed by you".into() });
        self.send_to_thread(slug, tid, msg);
    }

    /// Deliver what is in a thread's outbox: steer a running turn, start one if a slot is free,
    /// or wait for a slot.
    pub(crate) fn dispatch_outbox(&mut self, slug: &str, tid: &str) {
        // While a handoff is being prepared, messages wait (persisted as pending) and go to the
        // new provider after the switch.
        if self.handoff_preparing(slug, tid) {
            return;
        }
        let in_turn = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.in_turn);
        if in_turn || self.has_slot_for(slug, tid) {
            // Mid-turn messages steer the running process; they take no extra slot.
            if in_turn { self.flush_outbox(slug, tid) } else { self.begin(slug, tid) }
        } else {
            self.set_state(slug, tid, &Ev::Enqueued);
        }
        self.update_keep_awake();
    }

    /// A thread-composer message with a send mode (Enter / Cmd+Enter / Option+Enter).
    pub(crate) fn send_thread_with(&mut self, slug: &str, tid: &str, text: &str, mode: SendMode) {
        let text = text.trim();
        // An open question card takes the message as its answer (Cmd+Enter still interrupts).
        if mode != SendMode::Interrupt && self.answer_question_with_text(slug, tid, text) {
            return;
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)) else {
            self.toast(format!("Thread {tid} not found"));
            return;
        };
        if text.is_empty() {
            return;
        }
        if t.archived || self.fanout_pending_archive(slug, tid) {
            self.toast(ARCHIVED_REFUSAL);
            return;
        }
        let in_turn = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.in_turn);
        // A provider that cannot be steered mid-turn gets the message queued instead.
        let steers = self.providers.get(&t.provider).is_none_or(|p| p.caps().steer_mid_turn);
        if let Some(rt) = self.rt(slug, tid) {
            rt.peer_hops = 0;
        }
        let mode = if mode == SendMode::Steer && in_turn && !steers { SendMode::Queue } else { mode };
        match mode {
            SendMode::Queue if in_turn => {
                // Held by Loom, not written to the worker: it can still be removed.
                let n = self.tr_push(slug, tid, "user", text, |i| i.status = "queued".into());
                if let Some(rt) = self.rt(slug, tid) {
                    rt.held.push_back((n, text.to_owned()));
                }
                self.emit_activity(slug);
            }
            SendMode::Interrupt if in_turn => {
                // Persist first; it is delivered when the interrupted turn has ended.
                let n = self.tr_push(slug, tid, "user", text, |i| i.status = "pending".into());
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
            _ => self.send_to_thread(slug, tid, text),
        }
    }

    /// After a turn ended: send what an interrupt was for, or the next queued message.
    fn after_turn(&mut self, slug: &str, tid: &str, completed: bool) {
        if self.projects.get(slug).is_none_or(|p| p.meta.status != ProjectStatus::Active) {
            return;
        }
        let idle = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_none_or(|l| !l.in_turn && l.pending_turns == 0);
        let Some(rt) = self.rt(slug, tid) else { return };
        if std::mem::take(&mut rt.after_interrupt) && !rt.outbox.is_empty() {
            self.dispatch_outbox(slug, tid);
            return;
        }
        // Queued messages go one at a time, after a turn that finished normally. After a stop,
        // an error or a limit they stay queued (listed, removable, sendable by hand).
        if completed && idle {
            let Some((n, text)) = rt.held.pop_front() else { return };
            rt.outbox.push_back((n, text));
            self.tr_update(slug, tid, |i| i.n == n, |i| i.status = "pending".into());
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
        self.tr_update(slug, tid, |i| i.n == n, |i| i.status = "removed".into());
        self.emit_activity(slug);
    }

    pub(crate) fn send_queued_now(&mut self, slug: &str, tid: &str, n: u64) {
        let Some(rt) = self.rt(slug, tid) else { return };
        let Some(at) = rt.held.iter().position(|(x, _)| *x == n) else { return };
        let item = rt.held.remove(at).unwrap();
        rt.outbox.push_back(item);
        self.tr_update(slug, tid, |i| i.n == n, |i| i.status = "pending".into());
        if self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.state == ThreadState::Resolved) {
            self.set_state(slug, tid, &Ev::Woken);
        }
        self.dispatch_outbox(slug, tid);
        self.emit_activity(slug);
    }

    /// Deliver every pending message for a thread, spawning (or resuming) its process if needed.
    fn flush_outbox(&mut self, slug: &str, tid: &str) {
        let now = self.now();
        loop {
            let Some((n, text)) = self.rt(slug, tid).and_then(|rt| rt.outbox.pop_front()) else { break };
            if let Err(e) = self.ensure_session(slug, tid) {
                self.tr_update(slug, tid, |i| i.n == n, |i| i.status = "failed".into());
                self.tr_push(slug, tid, "system", format!("Could not start the worker: {e:#}"), |_| {});
                self.set_state(slug, tid, &Ev::TurnError(clip(&format!("{e:#}"), 200)));
                if let Some(p) = self.projects.get_mut(slug) {
                    p.live.remove(tid);
                }
                break;
            }
            // Memory changed since this thread last looked: tell it what was added and removed.
            let mut body = text.clone();
            let enabled = self.projects.get(slug).is_some_and(|p| p.meta.memory_enabled);
            if enabled {
                let mem = self.memory(slug);
                let seen_path = self.store.thread_dir(slug, tid).join("memory_index.md");
                let (seen, current) = (std::fs::read_to_string(&seen_path).unwrap_or_default(), mem.index());
                if let Some(block) = crate::memory::update_block(&seen, &current) {
                    body = format!("{block}{body}");
                }
                let _ = store::write_atomic(&seen_path, current.as_bytes());
                let rev = mem.index_hash();
                if let Some(t) = self.thread_mut(slug, tid) {
                    t.memory_rev = rev;
                }
            }
            // A session that starts after a chat revert has no memory: brief it with the
            // conversation as it now stands.
            if self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.reseed) {
                let so_far = self.conversation_so_far(slug, tid);
                body = format!("<conversation_so_far>\n{so_far}</conversation_so_far>\nThis thread was reverted to the point above and you are starting a fresh session: you remember nothing after it. Carry on from there.\n\n{body}");
                if let Some(t) = self.thread_mut(slug, tid) {
                    t.reseed = false;
                }
                self.save_thread(slug, tid);
            }
            // The first message to a session that a handoff started carries the packet: the new
            // session knows nothing else of the thread.
            let seed = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| t.seed_packet.clone());
            if let Some(file) = &seed {
                match std::fs::read_to_string(self.store.thread_dir(slug, tid).join("handoffs").join(file)) {
                    Ok(packet) => body = format!("<handoff_packet>\n{}\n</handoff_packet>\nYou are taking this thread over from another agent. The packet above is what you know of it. Carry on from there.\n\n{body}", packet.trim()),
                    Err(e) => {
                        self.tr_push(slug, tid, "system", format!("The handoff packet could not be read ({e}); this message was sent without it."), |_| {});
                    }
                }
            }
            // Durable before the write: if the app dies between here and the status update below,
            // recovery sees "sending" and treats the delivery as uncertain instead of re-sending.
            self.tr_update(slug, tid, |i| i.n == n, |i| i.status = "sending".into());
            let await_steer_ack = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| reports_steer_delivery(&t.provider));
            let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { break };
            let mid_turn = live.in_turn;
            let mode = if mid_turn { Delivery::Steer } else { Delivery::Now };
            let sent = live.session.as_mut().map(|s| s.send(&body, mode)).unwrap_or_else(|| Err(anyhow::anyhow!("no session")));
            match sent {
                Ok(()) => {
                    // One more turn is owed, unless the provider folds a steer into the running one.
                    // The adapter acknowledges delivery with `MessageTaken`; until then
                    // the turn is counted as owed, which is the safe side for the worker slots.
                    if !mid_turn || await_steer_ack {
                        live.pending_turns += 1;
                    }
                    if mid_turn && await_steer_ack {
                        live.steering.push_back(n);
                    }
                    live.gap_since = None;
                    if !mid_turn {
                        live.turn_started = now;
                        live.set_action(crate::activity::STARTING, now);
                    }
                    live.last_event = now;
                    live.in_turn = true;
                    live.idle_since = None;
                    // A message steered in while a permission prompt is open does not answer it:
                    // the thread is still waiting on the user.
                    let waiting_on_prompt = !live.rules.is_empty();
                    self.tr_update(slug, tid, |i| i.n == n, |i| {
                        i.status = "sent".into();
                        // Written mid-turn: the agent reads it at its next step.
                        if mid_turn {
                            i.detail = "steering".into();
                        }
                    });
                    if let Some(t) = self.thread_mut(slug, tid) {
                        t.pending_prompt = false;
                        // Delivered once: later messages go to a session that has it.
                        if seed.is_some() {
                            t.seed_packet = None;
                        }
                    }
                    if seed.is_some() {
                        self.save_thread(slug, tid);
                    }
                    if !waiting_on_prompt {
                        self.set_state(slug, tid, &Ev::TurnStarted);
                    }
                }
                Err(e) => {
                    // The write may or may not have reached the process: mark it, never resend it.
                    self.tr_update(slug, tid, |i| i.n == n, |i| i.status = "uncertain".into());
                    self.tr_push(slug, tid, "system", format!("Delivery of your last message is uncertain ({e}). It was not re-sent; send it again if needed."), |_| {});
                    self.set_state(slug, tid, &Ev::TurnError("message delivery uncertain".into()));
                    break;
                }
            }
        }
    }

    /// Make sure the thread has a live process: reuse it, or spawn with `--resume` after the first run.
    fn ensure_session(&mut self, slug: &str, tid: &str) -> anyhow::Result<()> {
        let now = self.now();
        let p = self.projects.get_mut(slug).ok_or_else(|| anyhow::anyhow!("no project"))?;
        if let Some(l) = p.live.get_mut(tid) {
            if l.session.as_mut().is_some_and(|s| s.is_alive()) {
                return Ok(());
            }
        }
        let t = p.threads.get(tid).cloned().ok_or_else(|| anyhow::anyhow!("no thread"))?;
        let provider = self.providers.get(&t.provider).cloned().ok_or_else(|| anyhow::anyhow!("the `{}` CLI is not available", t.provider))?;
        let dir = self.store.thread_dir(slug, tid);
        let brief = dir.join("brief.md");
        let mem = Memory::new(self.store.memory_dir(slug));
        if !brief.exists() {
            // The brief is a snapshot: later edits to instructions or memory reach new threads,
            // and running threads through `<memory_update>`.
            let others: Vec<(String, String)> = p.threads.values().filter(|o| o.id != t.id && !o.archived && o.state != ThreadState::Resolved).map(|o| (o.id.clone(), o.title.clone())).collect();
            let text = compose_brief(&p.meta, &t, &others, &self.store.instructions(slug), &mem, &dir);
            store::write_atomic(&brief, text.as_bytes())?;
            let _ = store::write_atomic(&dir.join("memory_index.md"), mem.index().as_bytes());
            let hash = crate::memory::hash(&text);
            let rev = mem.index_hash();
            if let Some(tm) = p.threads.get_mut(tid) {
                tm.context_hash = hash;
                tm.memory_rev = rev;
            }
        }
        let mut env: Vec<(String, String)> = p.meta.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        env.extend([
            ("LOOM_ROLE".to_owned(), "thread".to_owned()),
            ("LOOM_PROJECT".to_owned(), slug.to_owned()),
            ("LOOM_THREAD_ID".to_owned(), tid.to_owned()),
            ("LOOM_OUTBOX".to_owned(), dir.join("outbox").to_string_lossy().into_owned()),
        ]);
        let mut add_dirs = vec![self.store.library_dir(slug), dir.join("outbox")];
        if p.meta.memory_enabled {
            add_dirs.push(self.store.memory_dir(slug));
        }
        // Other project repositories are readable, never writable worktrees (plan R15).
        add_dirs.extend(p.meta.repos.iter().filter(|r| Some(&r.name) != t.repo.as_ref()).map(|r| PathBuf::from(&r.path)));
        let tm = p.threads.get_mut(tid).unwrap();
        tm.run_seq += 1;
        tm.updated = now;
        let run = tm.run_seq;
        let spec = SessionSpec {
            native_id: t.native_session_id.clone(),
            resume: t.started,
            cwd: PathBuf::from(&t.cwd),
            model: t.model.clone(),
            effort: t.effort.clone(),
            permission_mode: p.meta.permission_mode.clone(),
            brief_file: Some(brief),
            add_dirs,
            env,
            name: format!("{}/{} {}", p.meta.name, tid, t.title),
            max_budget_usd: self.cfg.max_budget_usd,
            session_file: None,
        };
        let spec = super::import::adjust_spec(&t, spec);
        let tx = self.tx.clone();
        let (s, th) = (slug.to_owned(), tid.to_owned());
        let mut session = provider.open(&spec, Box::new(move |ev| drop(tx.send(HubMsg::Agent { slug: s.clone(), tid: th.clone(), run, ev }))))?;
        if let Some(native_id) = session.native_id() {
            // Codex assigns the thread ID. Commit it before the first message can be sent.
            if !tm.started {
                if let Some(segment) = tm.segments.last_mut().filter(|seg| seg.provider == tm.provider && seg.native_session_id == tm.native_session_id) {
                    segment.native_session_id = native_id.to_owned();
                }
                tm.native_session_id = native_id.to_owned();
                tm.started = true;
            } else if tm.native_session_id != native_id {
                session.close();
                anyhow::bail!("The provider resumed a different session than the one saved for this thread.");
            }
        }
        if let Err(err) = self.store.save_thread(slug, tm) {
            session.close();
            return Err(err);
        }
        let pgid = session.pgid();
        let live = p.live.entry(tid.to_owned()).or_insert_with(|| new_live(run));
        live.session = Some(session);
        live.run = run;
        live.pgid = pgid;
        live.in_turn = false;
        live.preparing = false;
        live.stream.clear();
        self.register_child(pgid, slug, tid);
        Ok(())
    }

    pub(crate) fn stop_thread(&mut self, slug: &str, tid: &str) {
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { return };
        if live.in_turn {
            if let Some(s) = live.session.as_mut() {
                // Protocol interrupt first; the FSM moves on the provider's `Interrupted` end.
                if s.interrupt().is_err() {
                    self.close_session(slug, tid);
                    self.set_state(slug, tid, &Ev::TurnInterrupted);
                }
            }
        }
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
        let path = self.store.transcript_path(slug, tid);
        let Some(rt) = self.rt(slug, tid) else { return };
        let mut changed = Vec::new();
        for i in rt.items.iter_mut().filter(|i| i.kind == "permission" && i.status == "open") {
            i.status = "expired".into();
            changed.push(i.clone());
        }
        if changed.is_empty() {
            return;
        }
        let _ = store::write_jsonl(&path, &rt.items);
        for item in changed {
            self.emit(UiEvent::TranscriptItem { slug: slug.to_owned(), tid: tid.to_owned(), item });
        }
    }

/// Answer a thread's decision card with one of its options. The pick goes to the thread as the
    /// user's own message (so it reads the same in the transcript as a typed answer) and the card
    /// records it. A card that is no longer open is refused, never answered twice.
    pub(crate) fn answer_decision(&mut self, slug: &str, tid: &str, n: u64, pick: usize) {
        let waiting = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.state == ThreadState::WaitingOnYou);
        let card = self.rt(slug, tid).and_then(|rt| {
            let open = crate::model::open_decision(&rt.items)?;
            (open.n == n).then(|| open.clone())
        });
        let Some(card) = card.filter(|_| waiting) else {
            self.toast("That question is no longer open.");
            return;
        };
        let Some(choice) = card.options.get(pick) else { return };
        let mut text = format!("Picked option {}: {}", pick + 1, choice.label);
        if !choice.description.is_empty() {
            text.push_str(&format!(" ({})", choice.description));
        }
        self.tr_update(slug, tid, |i| i.n == n && i.kind == "report", |i| i.picked = Some(pick));
        self.send_thread_with(slug, tid, &text, SendMode::Steer);
    }

    pub(crate) fn answer_permission(&mut self, slug: &str, tid: &str, req: &str, choice: PermChoice) {
        let codex = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.provider == "codex");
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else {
            self.toast("That request is no longer open.");
            return;
        };
        let Some(tool) = live.rules.get(req).cloned() else {
            self.toast("That request was already answered.");
            return;
        };
        let (decision, status) = match choice {
            PermChoice::AllowOnce => (Decision::AllowOnce, "allowed"),
            // Codex scopes session grants to the individual operation in its own session.
            PermChoice::AllowSession if codex => (Decision::AllowSession { rule: None }, "allowed_process"),
            PermChoice::AllowSession => (Decision::AllowSession { rule: Some(loom_engine::claude::allow_tool_rule(&tool)) }, "allowed_session"),
            PermChoice::Deny => (Decision::Deny { message: "The user denied this request.".into() }, "denied"),
        };
        let result = live.session.as_mut().map(|s| s.answer_permission(req, decision)).unwrap_or_else(|| Err(anyhow::anyhow!("no session")));
        match result {
            Ok(()) => {
                live.rules.remove(req);
                let still_open = !live.rules.is_empty();
                let req = req.to_owned();
                self.tr_update(slug, tid, |i| i.kind == "permission" && i.id == req, |i| i.status = status.into());
                if status == "allowed_session" {
                    if let Some(t) = self.thread_mut(slug, tid).filter(|t| !t.allowed_tools.contains(&tool)) {
                        t.allowed_tools.push(tool);
                    }
                    self.save_thread(slug, tid);
                }
                if !still_open {
                    self.set_state(slug, tid, &Ev::PermissionAnswered);
                }
            }
            Err(e) => self.toast(format!("Could not answer the request: {e}")),
        }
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
        let (decision, status, shown) = match &answers {
            Some(a) => {
                let map: serde_json::Map<String, serde_json::Value> = a.iter().map(|(q, v)| (q.clone(), serde_json::Value::String(v.clone()))).collect();
                (Decision::Answer { answers: serde_json::Value::Object(map) }, "answered", crate::questions::summary(a))
            }
            None => (Decision::Deny { message: "The user skipped this question. Proceed with your best judgment and say in your report what you assumed.".into() }, "skipped", String::new()),
        };
        let result = live.session.as_mut().map(|s| s.answer_permission(req, decision)).unwrap_or_else(|| Err(anyhow::anyhow!("no session")));
        match result {
            Ok(()) => {
                live.rules.remove(req);
                let still_open = !live.rules.is_empty();
                let req = req.to_owned();
                self.tr_update(slug, tid, |i| i.kind == "permission" && i.id == req, |i| {
                    i.status = status.into();
                    i.text = shown;
                });
                if !still_open {
                    self.set_state(slug, tid, &Ev::PermissionAnswered);
                }
            }
            Err(e) => self.toast(format!("Could not answer the question: {e}")),
        }
    }

    /// A message typed in the thread composer while a question card is open answers it, in the
    /// user's own words, instead of being sent as a separate message. Returns true when it did.
    pub(crate) fn answer_question_with_text(&mut self, slug: &str, tid: &str, text: &str) -> bool {
        let text = text.trim();
        let Some(req) = self.open_question(slug, tid).filter(|_| !text.is_empty()) else { return false };
        let questions = self
            .rt(slug, tid)
            .and_then(|rt| rt.items.iter().find(|i| i.kind == "permission" && i.id == req).map(|i| i.detail.clone()))
            .and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok())
            .map(|v| crate::questions::parse(&v))
            .unwrap_or_default();
        let answers: Vec<(String, String)> = if questions.is_empty() { vec![(String::new(), text.to_owned())] } else { questions.iter().map(|q| (q.question.clone(), text.to_owned())).collect() };
        self.answer_question(slug, tid, &req, Some(answers));
        true
    }

    pub(crate) fn set_thread_model(&mut self, slug: &str, tid: &str, model: String, effort: String) {
        if let Some(t) = self.thread_mut(slug, tid) {
            t.model = model;
            t.effort = effort;
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        // Applies at the next process spawn; close an idle process so that is the next message.
        let idle = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| !l.in_turn && !l.preparing);
        if idle {
            self.close_session(slug, tid);
        }
    }

    // ---- the event stream -------------------------------------------------------------------

    pub(crate) fn on_agent(&mut self, slug: &str, tid: &str, run: u64, ev: AgentEvent) {
        let now = self.now();
        // What the thread is doing, for the activity strip: named from the real event, and
        // handed to the UI at once when the words change (the ticker covers everything else).
        let renamed = {
            let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)).filter(|l| l.run == run && l.session.is_some()) else { return };
            let before = live.action.clone();
            Self::name_action(live, &ev, now);
            live.action != before && live.in_turn
        };
        if renamed {
            self.emit_activity(slug);
        }
        let Some(p) = self.projects.get_mut(slug) else { return };
        // Run fencing: only the thread's current process may change its state.
        let Some(live) = p.live.get_mut(tid).filter(|l| l.run == run && l.session.is_some()) else { return };
        match ev {
            AgentEvent::SessionStarted { .. } => {
                if let Some(t) = p.threads.get_mut(tid).filter(|t| !t.started) {
                    t.started = true;
                    self.save_thread(slug, tid);
                }
            }
            AgentEvent::TurnStarted => {
                live.in_turn = true;
                live.idle_since = None;
                live.gap_since = None;
                // A message queued mid-turn runs as its own turn after the first one reported:
                // the thread is working again, whatever the first report said.
                let stale = live.rules.is_empty() && p.threads.get(tid).is_some_and(|t| t.state != ThreadState::Working);
                if stale {
                    self.set_state(slug, tid, &Ev::TurnStarted);
                }
            }
            AgentEvent::TextDelta { text, .. } => {
                live.stream.push_str(&text);
                live.stream_dirty = true;
                // Coalesce to about one UI update per 32 ms; the tick flushes the rest.
                if live.last_emit.elapsed() >= Duration::from_millis(32) {
                    self.flush_thread_stream(slug, tid);
                }
            }
            AgentEvent::ThinkingDelta { .. } | AgentEvent::StructuredDelta { .. } | AgentEvent::Raw { .. } => {}
            AgentEvent::MessageTaken { mid_turn } => {
                // The provider took the oldest message we wrote mid-turn. Folded into the running
                // turn (a steer), it owes no turn of its own; otherwise it starts one, as counted.
                let Some(n) = live.steering.pop_front() else { return };
                if mid_turn {
                    live.pending_turns = live.pending_turns.saturating_sub(1).max(1);
                }
                self.tr_update(slug, tid, |i| i.n == n, |i| i.detail = if mid_turn { "steered".into() } else { String::new() });
            }
            AgentEvent::Message { blocks } => {
                live.stream.clear();
                live.stream_dirty = false;
                self.emit(UiEvent::ThreadStream { slug: slug.to_owned(), tid: tid.to_owned(), text: String::new() });
                for b in blocks {
                    if let loom_engine::Block::Text { text } = b {
                        // The report block is for the app; the user sees the text around it.
                        let shown = if text.contains("```loom-report") { report::parse(&text).1 } else { text };
                        if !shown.trim().is_empty() {
                            self.tr_push(slug, tid, "assistant", shown.trim(), |_| {});
                        }
                    }
                }
            }
            AgentEvent::ToolStarted { id, name, input } => {
                let detail = tool_detail(&name, &input);
                self.tr_push(slug, tid, "tool", String::new(), |i| {
                    i.tool = name;
                    i.id = id;
                    i.status = "running".into();
                    i.detail = detail;
                });
            }
            AgentEvent::ToolFinished { id, is_error, excerpt } => {
                self.tr_update(slug, tid, |i| i.kind == "tool" && i.id == id, |i| {
                    i.status = if is_error { "error".into() } else { "ok".into() };
                    i.text = clip(&excerpt, 400);
                });
            }
            AgentEvent::PermissionRequested { req, tool, input, description, .. } => {
                // A question mid-turn: the turn waits on a question card in the thread, answered
                // with an option, the user's own words, or Skip. It reuses the permission record
                // (kind "permission", tool "AskUserQuestion") so expiry, quit recovery and the
                // conversation's mirror line treat it like any other open request.
                if tool == "AskUserQuestion" {
                    live.rules.insert(req.clone(), tool.clone());
                    let questions = input.get("questions").cloned().unwrap_or_else(|| serde_json::json!([]));
                    let first = crate::questions::parse(&questions).first().map(|q| q.question.clone()).unwrap_or_default();
                    self.tr_push(slug, tid, "permission", String::new(), |i| {
                        i.tool = tool;
                        i.id = req;
                        i.status = "open".into();
                        i.detail = questions.to_string();
                    });
                    self.set_state(slug, tid, &Ev::QuestionAsked { question: first });
                    return;
                }
                // Already allowed for this thread (possibly by an earlier process): answer without asking.
                // Codex applies its own session-scoped approval to a particular operation.
                if p.threads.get(tid).is_some_and(|t| t.provider != "codex" && t.allowed_tools.contains(&tool)) {
                    if let Some(s) = live.session.as_mut() {
                        if s.answer_permission(&req, Decision::AllowSession { rule: Some(loom_engine::claude::allow_tool_rule(&tool)) }).is_ok() {
                            let detail = tool_detail(&tool, &input);
                            self.tr_push(slug, tid, "permission", String::new(), |i| {
                                i.tool = tool;
                                i.id = req;
                                i.status = "allowed_session".into();
                                i.detail = detail;
                            });
                            return;
                        }
                    }
                }
                live.rules.insert(req.clone(), tool.clone());
                let detail = if description.trim().is_empty() { tool_detail(&tool, &input) } else { format!("{}\n{}", description.trim(), tool_detail(&tool, &input)) };
                let tool_name = tool.clone();
                self.tr_push(slug, tid, "permission", String::new(), |i| {
                    i.tool = tool_name;
                    i.id = req;
                    i.status = "open".into();
                    i.detail = detail;
                });
                self.set_state(slug, tid, &Ev::PermissionAsked { tool });
            }
            AgentEvent::PermissionDenied { tool, detail } => {
                self.tr_push(slug, tid, "system", format!("{tool} was denied automatically. {detail}"), |_| {});
            }
            AgentEvent::Usage(u) => {
                let Some(t) = p.threads.get_mut(tid) else { return };
                // Usage truth: tokens are per turn; cost is a delta against the persisted checkpoint.
                let cost = crate::usage::cost_delta(&mut t.cost_checkpoint_usd, u.cost_total_usd);
                let row = crate::usage::row(now, "thread", Some(tid), &t.provider, &t.model, &u, cost);
                let _ = self.store.append_usage(slug, &row);
                self.save_thread(slug, tid);
                self.emit_usage(slug);
                // A fan-out attempt's cost is on its compare card. The usage row can land after
                // the turn's last state change, so the card is recomputed here too: an open
                // compare page must not keep saying "cost not reported" until Refresh.
                self.fanout_usage_recorded(slug, tid);
            }
            AgentEvent::RateLimit { status, resets_at, five_hour, seven_day, five_hour_resets_at, seven_day_resets_at } => {
                let provider = p.threads.get(tid).map(|t| t.provider.clone()).unwrap_or_default();
                self.record_limits(&provider, status, resets_at, five_hour, seven_day, five_hour_resets_at, seven_day_resets_at);
            }
            AgentEvent::Stderr { line } => {
                live.stderr_tail.push_back(line);
                if live.stderr_tail.len() > 20 {
                    live.stderr_tail.pop_front();
                }
            }
            AgentEvent::TurnEnded { reason, final_text, .. } => {
                // Time in turns, for the compare view's "elapsed" (saved with the turn's end).
                if live.turn_started > 0 {
                    let secs = (now - live.turn_started).max(0);
                    if let Some(t) = p.threads.get_mut(tid) {
                        t.work_secs += secs;
                    }
                }
                live.in_turn = false;
                // An interrupt cancels what was queued behind it; otherwise one owed turn is paid.
                live.pending_turns = if matches!(reason, EndReason::Interrupted) { 0 } else { live.pending_turns.saturating_sub(1) };
                live.gap_since = (live.pending_turns > 0).then(Instant::now);
                live.idle_since = (live.pending_turns == 0).then(Instant::now);
                live.stream.clear();
                let had_prompt = !live.rules.is_empty();
                live.rules.clear();
                if had_prompt {
                    self.expire_permissions(slug, tid);
                }
                let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { return };
                let stderr = live.stderr_tail.iter().cloned().collect::<Vec<_>>().join("\n");
                self.emit(UiEvent::ThreadStream { slug: slug.to_owned(), tid: tid.to_owned(), text: String::new() });
                self.on_turn_ended(slug, tid, reason, &final_text, &stderr);
            }
            AgentEvent::Exited { .. } => {
                let pgid = live.pgid;
                let was_in_turn = live.in_turn;
                p.live.remove(tid);
                self.unregister_child(pgid);
                self.expire_permissions(slug, tid);
                if was_in_turn {
                    // The engine synthesizes an error end before `Exited`; this is the backstop.
                    self.set_state(slug, tid, &Ev::Lost("The worker process exited unexpectedly".into()));
                    self.checkpoint(slug, tid, "turn", "Interrupted: the worker process exited");
                }
                self.start_queued();
            }
        }
    }

    fn name_action(live: &mut Live, ev: &AgentEvent, now: i64) {
        live.last_event = now;
        match ev {
            AgentEvent::TurnStarted => {
                if live.turn_started == 0 || !live.in_turn {
                    live.turn_started = now;
                }
                live.set_action(crate::activity::STARTING, now);
            }
            AgentEvent::TextDelta { .. } => live.set_action(crate::activity::WRITING, now),
            AgentEvent::ThinkingDelta { .. } | AgentEvent::ToolFinished { .. } => live.set_action(crate::activity::THINKING, now),
            AgentEvent::ToolStarted { name, input, .. } => live.set_action(&crate::activity::tool_phrase(name, input), now),
            AgentEvent::PermissionRequested { tool, .. } if tool != "AskUserQuestion" => live.set_action(&crate::activity::permission_phrase(tool), now),
            _ => {}
        }
    }

    pub(crate) fn flush_thread_stream(&mut self, slug: &str, tid: &str) {
        let Some(live) = self.projects.get_mut(slug).and_then(|p| p.live.get_mut(tid)) else { return };
        if !live.stream_dirty {
            return;
        }
        live.stream_dirty = false;
        live.last_emit = Instant::now();
        // Never show a half-streamed report block.
        let text = match live.stream.find("```loom-report") {
            Some(i) => live.stream[..i].to_owned(),
            None => live.stream.clone(),
        };
        self.emit(UiEvent::ThreadStream { slug: slug.to_owned(), tid: tid.to_owned(), text });
    }

    fn on_turn_ended(&mut self, slug: &str, tid: &str, reason: EndReason, final_text: &str, stderr: &str) {
        let now = self.now();
        let Some(t) = self.thread_mut(slug, tid) else { return };
        t.turns += 1;
        t.limit_resets_at = None;
        t.limit_park = None;
        if matches!(reason, EndReason::Completed) {
            t.limit_continued = false;
        }
        let already_continued = t.limit_continued;
        let completed = matches!(reason, EndReason::Completed);
        let mut turn_summary = match &reason {
            EndReason::Completed => String::new(),
            EndReason::Interrupted => "Stopped before it finished".to_owned(),
            EndReason::Error(e) => format!("Failed: {}", clip(e, 100)),
            EndReason::MaxTurns => "Reached the turn limit".to_owned(),
            EndReason::UsageLimit { .. } => "Stopped by the usage limit".to_owned(),
        };
        let turn = t.turns;
        let meta = t.clone();
        match reason {
            EndReason::Completed => {
                let (rep, _) = report::parse(final_text);
                let dir = self.store.thread_dir(slug, tid);
                let _ = store::write_atomic(&dir.join(format!("reports/{turn:04}.md")), serde_json::to_string_pretty(&rep).unwrap_or_default().as_bytes());
                // Deliverables: only what the report declares, only from the outbox.
                match self.library(slug).ingest_outbox(&dir.join("outbox"), tid, &rep.files, now) {
                    Ok(out) if !out.added.is_empty() => self.emit_library(slug, Vec::new()),
                    _ => {}
                }
                // Memory inlet 2: explicit items apply now, the rest wait for the coordinator.
                let enabled = self.projects.get(slug).is_some_and(|p| p.meta.memory_enabled);
                if enabled {
                    let mem = self.memory(slug);
                    for r in rep.remember.iter().filter(|r| !r.title.trim().is_empty() && !r.content.trim().is_empty()) {
                        if r.explicit {
                            let file = crate::memory::safe_file(None, Some(&r.kind));
                            let _ = mem.remember(&file, &r.title, None, &r.content, &r.kind, now);
                        } else {
                            let _ = mem.push_candidate(&crate::memory::Candidate { thread: tid.to_owned(), title: r.title.clone(), kind: r.kind.clone(), content: r.content.clone(), ts: now });
                        }
                    }
                    if rep.remember.iter().any(|r| r.explicit) {
                        self.emit_memory(slug);
                    }
                }
                let git = self.git_facts(slug, &meta);
                let has_changes = git.ahead > 0 || git.dirty;
                let status_word = match rep.status {
                    ReportStatus::Done => "done",
                    ReportStatus::NeedsInput => "needs input",
                    ReportStatus::Blocked => "blocked",
                    ReportStatus::InProgress => "in progress",
                };
                if let Some(t) = self.thread_mut(slug, tid) {
                    t.git = git;
                    t.last_report = clip(&rep.summary, 600);
                }
                turn_summary = rep.summary.clone();
                let mut shown = rep.summary.clone();
                if let Some(q) = &rep.question {
                    shown.push_str(&format!("\n\n**Question:** {q}"));
                }
                if let Some(v) = rep.verify.as_deref().filter(|v| !v.trim().is_empty()) {
                    shown.push_str(&format!("\n\nVerified: {v}"));
                }
                self.tr_push(slug, tid, "report", shown, |i| {
                    i.status = status_word.replace(' ', "_");
                    if !rep.options.is_empty() {
                        i.question = rep.question.clone().unwrap_or_default();
                    }
                    i.options = rep.options.clone();
                    i.recommended = rep.recommended;
                    if !rep.structured {
                        i.detail = "No report block; inferred from the reply.".into();
                    }
                });
                self.set_state(slug, tid, &Ev::TurnCompleted { status: rep.status, question: rep.question.clone(), has_changes });
                let sent = self.deliver_thread_messages(slug, tid, &meta.title, &rep.messages);
                // The report loop: batch reports that land close together into one coordinator turn.
                let mut line = format!("Thread {tid} \"{}\" reported {status_word}: {}", meta.title, rep.summary);
                if let Some(q) = &rep.question {
                    line.push_str(&format!("\nIt asks: {q}"));
                    if !rep.options.is_empty() {
                        line.push_str(&format!("\n{}", decision_lines(&rep.options, rep.recommended)));
                    }
                }
                for s in &sent {
                    line.push_str(&format!("\nIt messaged {s}"));
                }
                if has_changes {
                    line.push_str("\nIt has changes ready for review.");
                }
                // A thread that needs the person is sent at once; others may wait for a batch.
                let urgent = matches!(rep.status, ReportStatus::NeedsInput | ReportStatus::Blocked);
                self.push_report(slug, line, urgent);
                let every_turn = self.projects.get(slug).is_some_and(|p| p.meta.notifications == NotifyMode::EveryTurn);
                if every_turn {
                    self.emit(UiEvent::Notify { slug: slug.to_owned(), kind: "thread_turn", title: meta.title.clone(), body: clip(&rep.summary, 160) });
                }
            }
            EndReason::Interrupted => {
                self.tr_push(slug, tid, "system", "Stopped.", |_| {});
                self.set_state(slug, tid, &Ev::TurnInterrupted);
            }
            EndReason::Error(e) => {
                let mut text = format!("The turn failed: {e}");
                if !stderr.trim().is_empty() {
                    text.push_str(&format!("\n\n```\n{}\n```", clip(stderr.trim(), 800)));
                }
                self.tr_push(slug, tid, "system", text, |_| {});
                self.set_state(slug, tid, &Ev::TurnError(clip(&e, 160)));
                self.hold_failure(slug, tid, &clip(&e, 300));
            }
            EndReason::MaxTurns => {
                self.tr_push(slug, tid, "system", "The thread reached its turn limit. Send a message to continue.", |_| {});
                self.set_state(slug, tid, &Ev::TurnError("reached the turn limit".into()));
                self.hold_failure(slug, tid, "it reached its turn limit");
            }
            EndReason::UsageLimit { resets_at } => {
                let auto = self.projects.get(slug).is_some_and(|p| p.meta.auto_continue_on_limit);
                // Auto-resume is armed once, and only for a reset that is still ahead: a limit
                // that keeps rejecting must not loop unattended.
                let armed = resets_at.filter(|r| auto && !already_continued && *r > now);
                // Park: the turn that hit the limit stays in the provider's session. Resuming
                // continues that session; the user's message is never sent a second time.
                let park = LimitPark { since: now, resets_at, auto: armed.is_some() };
                self.tr_push(slug, tid, "system", park_text(&park, auto, already_continued), |_| {});
                let notice = park_notice(&park);
                // Set before the state change so no reader ever sees the limit without its park.
                if let Some(t) = self.thread_mut(slug, tid) {
                    t.limit_resets_at = armed;
                    t.limit_park = Some(park);
                }
                self.set_state(slug, tid, &Ev::UsageLimit { resets_at });
                self.hold_failure(slug, tid, &notice);
            }
        }
        // Every ended turn is checkpointed, before anything queued behind it can start.
        self.checkpoint(slug, tid, "turn", &turn_summary);
        self.after_turn(slug, tid, completed);
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        self.fanout_member_changed(slug, tid);
        self.start_queued();
    }

    pub(crate) fn git_facts(&self, slug: &str, t: &ThreadMeta) -> GitFacts {
        let (Some(repo), Some(oid), Some(base)) = (t.repo.as_deref(), t.base_oid.as_deref(), t.base.as_deref()) else { return GitFacts::default() };
        let Some(r) = self.projects.get(slug).and_then(|p| p.meta.repo(repo)) else { return GitFacts::default() };
        if t.branch.is_none() {
            return GitFacts::default();
        }
        crate::git::facts(std::path::Path::new(&t.cwd), oid, std::path::Path::new(&r.path), base)
    }
}

/// The desktop notification's body when a usage limit parks a thread: "parked", then when Loom
/// resumes it, or that only a manual resume will.
pub fn park_notice(park: &LimitPark) -> String {
    match (park.resets_at, park.auto) {
        (Some(t), true) => format!("Parked on a usage limit. Loom resumes it after the reset, {}.", crate::schedule::format_local(t)),
        (Some(t), false) => format!("Parked on a usage limit (it resets {}). Manual resume only: press Resume when you are ready.", crate::schedule::format_local(t)),
        (None, _) => "Parked on a usage limit with no reset time reported. Manual resume only: press Resume when you are ready.".to_owned(),
    }
}

/// What the thread says when a usage limit parks it. Manual-only parks say exactly that, and why.
pub(crate) fn park_text(park: &LimitPark, auto_setting: bool, already_continued: bool) -> String {
    match (park.resets_at, park.auto) {
        (Some(t), true) => format!("Usage limit reached. It resets {}. This thread is parked; Loom will resume it shortly after the reset, and nothing will be re-sent.", crate::schedule::format_local(t)),
        (Some(t), false) => {
            let why = if !auto_setting {
                "auto-resume is off for this project"
            } else if already_continued {
                "it already resumed once for this limit and was stopped again"
            } else {
                "that time has already passed"
            };
            format!("Usage limit reached. It resets {}. This thread is parked for manual resume only ({why}): press Resume when you are ready. Nothing will be re-sent.", crate::schedule::format_local(t))
        }
        (None, _) => "Usage limit reached. The CLI did not report a reset time, so this thread is parked for manual resume only: press Resume once your limit has reset. Nothing will be re-sent.".to_owned(),
    }
}

fn new_live(run: u64) -> Live {
    Live { session: None, run, pgid: 0, in_turn: false, idle_since: None, stream: String::new(), stream_dirty: false, last_emit: Instant::now(), rules: HashMap::new(), stderr_tail: VecDeque::new(), preparing: false, pending_turns: 0, gap_since: None, steering: VecDeque::new(), action: String::new(), action_since: 0, turn_started: 0, last_event: 0 }
}

/// What an archived fan-out candidate says when it is sent a message.
pub(crate) const ARCHIVED_REFUSAL: &str = "This candidate was archived when another attempt was picked. Reopen it to send it messages.";

/// Claude and Codex acknowledge whether a message joined the running turn.
/// Pi folds a steer into the current run without sending a separate delivery event.
fn reports_steer_delivery(provider: &str) -> bool {
    matches!(provider, "claude" | "codex")
}

/// Runs on a worker thread: create the worktree (or work folder) and run the repo's setup
/// command. Returns the pinned base for the hub to persist; this thread writes no project files.
fn prepare(t: &ThreadMeta, repo: Option<&Repo>, env: &[(String, String)]) -> anyhow::Result<Option<(String, String)>> {
    let cwd = PathBuf::from(&t.cwd);
    match (repo, &t.branch) {
        (Some(r), Some(branch)) => {
            let repo_path = PathBuf::from(&r.path);
            let base = t.base.clone().filter(|b| !b.is_empty()).map(Ok).unwrap_or_else(|| crate::git::current_branch(&repo_path))?;
            // A preparation interrupted after the worktree was created (a quit during setup)
            // picks the same worktree up again rather than failing on "already exists".
            let resumed = cwd.join(".git").exists() && crate::git::current_branch(&cwd).is_ok_and(|b| &b == branch);
            let oid = match &t.base_oid {
                // Pinned already: by an earlier preparation of this worktree, or by a fan-out,
                // whose attempts all start from the one commit it pinned at creation.
                Some(oid) => oid.clone(),
                // Pin the base to a commit once. No fetch.
                None => crate::git::resolve_oid(&repo_path, &base)?,
            };
            if !resumed {
                if let Err(e) = crate::git::worktree_add(&repo_path, branch, &cwd, &oid) {
                    // Lost a race with an earlier preparation of this same thread: fine if the
                    // worktree is now there on the right branch, an error otherwise.
                    let there = cwd.join(".git").exists() && crate::git::current_branch(&cwd).is_ok_and(|b| &b == branch);
                    if !there {
                        return Err(e);
                    }
                }
            }
            if !r.setup_cmd.trim().is_empty() {
                let out = loom_engine::proc::output_locked(std::process::Command::new("/bin/sh").arg("-c").arg(&r.setup_cmd).current_dir(&cwd).envs(env.iter().cloned()))?;
                anyhow::ensure!(out.status.success(), "setup command failed: {}", clip(String::from_utf8_lossy(&out.stderr).trim(), 300));
            }
            Ok(Some((oid, base)))
        }
        _ => {
            std::fs::create_dir_all(&cwd)?;
            Ok(None)
        }
    }
}

/// The standing context every new thread starts with.
fn compose_brief(p: &Project, t: &ThreadMeta, others: &[(String, String)], instructions: &str, mem: &Memory, dir: &std::path::Path) -> String {
    let mut out = format!("# Loom thread {} — {}\n\nYou are a worker thread in the Loom project \"{}\".", t.id, t.title, p.name);
    if !p.goal.trim().is_empty() {
        out.push_str(&format!(" Project goal: {}", p.goal.trim()));
    }
    out.push_str("\nA coordinator routes work to you; your report at the end of each turn is what it and the user see first.\n");
    if !instructions.trim().is_empty() {
        out.push_str(&format!("\n## Project instructions\n\n{}\n", instructions.trim()));
    }
    if p.memory_enabled {
        out.push_str(&format!(
            "\n## Project memory\n\nIndex (open the files under `{}` when an entry is relevant; never write there):\n\n{}\n",
            mem.dir.display(),
            mem.index().trim()
        ));
    }
    out.push_str("\n## Workspace\n\n");
    match (&t.repo, &t.branch) {
        (Some(repo), Some(branch)) => out.push_str(&format!(
            "You are in a private git worktree of `{repo}` at `{}` on branch `{branch}`, forked from `{}`.\nCommit your work on this branch. Never push, never fetch, never switch branches, and never touch other worktrees or the main checkout.\n",
            t.cwd,
            t.base.as_deref().unwrap_or("the base branch")
        )),
        (Some(repo), None) => out.push_str(&format!("You are working directly in the `{repo}` repository at `{}` (no worktree). Other threads may edit it at the same time. Never push.\n", t.cwd)),
        _ => out.push_str(&format!("This is a research/writing thread with a private work folder at `{}`.\n", t.cwd)),
    }
    out.push_str(&format!(
        "Put deliverables the user should see (documents, summaries, exports) in `{}` (also `$LOOM_OUTBOX`) and list their names in your report.\nProject context files are under `{}`.\n",
        dir.join("outbox").display(),
        dir.parent().and_then(|d| d.parent()).map(|d| d.join("library")).unwrap_or_default().display()
    ));
    out.push_str("If you need a decision from the user, do not guess. If the AskUserQuestion tool is available, use it for a quick choice that blocks you mid-task. Otherwise end the turn with a needs_input report containing the question and options.\n");
    out.push_str("\n## Other threads\n\nYou can message another thread of this project through \"messages\" in your report (see the contract below). Message one only when its work depends on yours or yours on its; everything else goes in your summary for the coordinator.");
    if others.is_empty() {
        out.push_str(" No other threads are open right now; ones started later can still be messaged by id.\n");
    } else {
        out.push_str(" Open when you started:\n\n");
        for (id, title) in others {
            out.push_str(&format!("- {id}: {title}\n"));
        }
    }
    out.push_str(&format!("\n## Report contract\n\n{}\n", report::CONTRACT));
    out
}

/// A compact one-line rendering of a tool input for the transcript pill.
fn tool_detail(name: &str, input: &serde_json::Value) -> String {
    let pick = |k: &str| input.get(k).and_then(|v| v.as_str()).map(str::to_owned);
    let s = match name {
        "Bash" => pick("command"),
        "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => pick("file_path"),
        "Glob" | "Grep" => pick("pattern"),
        "WebFetch" => pick("url"),
        "WebSearch" => pick("query"),
        "Task" | "Agent" => pick("description"),
        _ => None,
    }
    .unwrap_or_else(|| if input.is_null() { String::new() } else { input.to_string() });
    clip(s.trim(), 300)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_details_are_short_and_readable() {
        assert_eq!(tool_detail("Bash", &serde_json::json!({"command": "cargo test"})), "cargo test");
        assert_eq!(tool_detail("Read", &serde_json::json!({"file_path": "/a/b.rs"})), "/a/b.rs");
        assert!(tool_detail("Custom", &serde_json::json!({"x": "y".repeat(900)})).chars().count() <= 300);
        assert_eq!(tool_detail("Custom", &serde_json::Value::Null), "");
    }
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
