//! Per-turn checkpoints and revert (files only, chat only, both).
//!
//! Rules this file keeps:
//! - every ended turn is checkpointed (files in a hidden ref, transcript position and session in
//!   `checkpoints.jsonl`);
//! - a revert is checkpointed first, so it can itself be reverted;
//! - a files revert stops, with a plain explanation, when the worktree changed outside the
//!   thread since its last checkpoint; nothing is ever forced;
//! - nothing outside the thread's own worktree and transcript is touched.

use super::*;
use crate::checkpoint::{self, Checkpoint, CheckpointKind, RevertWhat, Snapshots};

enum SnapSpec {
    Worktree(PathBuf),
    Private { git_dir: PathBuf, work_tree: PathBuf },
}

impl SnapSpec {
    fn open(&self) -> Result<Snapshots, String> {
        match self {
            SnapSpec::Worktree(cwd) => Ok(Snapshots::for_worktree(cwd)),
            SnapSpec::Private { git_dir, work_tree } => {
                Snapshots::private(git_dir, work_tree).map_err(|e| format!("File checkpoints are unavailable for this thread: {e}"))
            }
        }
    }
}

enum PrevOid {
    FromDisk(Option<String>),
    UseWorkerLast,
}

struct CheckpointJob {
    slug: String,
    tid: String,
    cp: Checkpoint,
    refname: String,
    message: String,
    spec: SnapSpec,
    /// `FromDisk` seeds the worker's per-thread last OID when no prior job was in flight;
    /// `UseWorkerLast` uses the OID produced by the preceding queued job for the same thread.
    prev_oid: PrevOid,
}

struct CheckpointResult {
    slug: String,
    tid: String,
    cp: Checkpoint,
    tree: Option<String>,
    err: Option<String>,
}

enum CheckpointReq {
    Job(Box<CheckpointJob>),
    Barrier(Sender<()>),
}

/// Dedicated FIFO background worker that runs `Snapshots::snapshot`, `changed_between`, and
/// `tree_of` off the Hub actor loop while preserving strict per-thread checkpoint ordering.
pub(crate) struct CheckpointWorker {
    req_tx: Sender<CheckpointReq>,
    done_rx: Receiver<CheckpointResult>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl CheckpointWorker {
    fn spawn(hub_tx: Sender<HubMsg>) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<CheckpointReq>();
        let (done_tx, done_rx) = mpsc::channel::<CheckpointResult>();
        let join = std::thread::Builder::new()
            .name("loom-checkpoint".into())
            .spawn(move || {
                let mut last_oid: HashMap<(String, String), Option<String>> = HashMap::new();
                while let Ok(req) = req_rx.recv() {
                    match req {
                        CheckpointReq::Job(mut job) => {
                            let key = (job.slug.clone(), job.tid.clone());
                            if let PrevOid::FromDisk(prev) = job.prev_oid {
                                last_oid.insert(key.clone(), prev);
                            }
                            let prev = last_oid.get(&key).cloned().flatten();
                            let (tree, err) = match job.spec.open() {
                                Ok(s) => match s.snapshot(&job.refname, &job.message) {
                                    Ok(oid) => {
                                        let changed = prev.as_deref().map_or(0, |p| s.changed_between(p, &oid).len() as u32);
                                        let tree = s.tree_of(&oid).ok();
                                        last_oid.insert(key, Some(oid.clone()));
                                        job.cp.oid = Some(oid);
                                        job.cp.refname = Some(job.refname);
                                        job.cp.files_changed = changed;
                                        (tree, None)
                                    }
                                    Err(e) => (None, Some(format!("{e:#}"))),
                                },
                                Err(_) => (None, None),
                            };
                            let _ = done_tx.send(CheckpointResult { slug: job.slug, tid: job.tid, cp: job.cp, tree, err });
                            let _ = hub_tx.send(HubMsg::CheckpointReady);
                        }
                        CheckpointReq::Barrier(ack) => {
                            let _ = ack.send(());
                        }
                    }
                }
            })
            .inspect_err(|e| eprintln!("loom-hub: failed to spawn checkpoint worker: {e}"))
            .ok();
        Self { req_tx, done_rx, join }
    }
}

const SEED_CHARS: usize = 8_000;
/// The first request in a cut reseed is kept up to this many characters.
const SEED_FIRST_CHARS: usize = 3_000;

/// The text that briefs a session after a chat revert: the conversation, newest part kept when it
/// is longer than [`SEED_CHARS`]. A cut never loses the user's first request: it stays in front,
/// word for word (up to [`SEED_FIRST_CHARS`]).
fn seed_text(items: &[TranscriptItem]) -> String {
    let sent = |i: &&TranscriptItem| !matches!(i.delivery(), Some(Delivery::Pending | Delivery::Sending | Delivery::Queued | Delivery::Removed));
    let mut out = String::new();
    for it in items.iter().filter(sent) {
        let line = match &it.body {
            Item::User { text, .. } => format!("user: {}", clip(text, 1_500)),
            Item::Assistant { text } => format!("you: {}", clip(text, 1_500)),
            Item::Report(TurnReport { text, status, .. }) => format!("your report ({}): {}", word(status), clip(text, 1_200)),
            Item::Tool(ToolCall { tool, status, detail, .. }) => format!("[you ran {tool} ({}): {}]", word(status), clip(detail, 200)),
            Item::System { .. } | Item::Permission(_) | Item::Handoff { .. } | Item::Local { .. } | Item::Unknown(_) => continue,
        };
        out.push_str(&line);
        out.push('\n');
    }
    let n = out.chars().count();
    if n <= SEED_CHARS {
        return out;
    }
    let tail: String = out.chars().skip(n - SEED_CHARS).collect();
    match items.iter().filter(sent).find(|i| matches!(i.body, Item::User { .. })) {
        Some(first) => format!("first request: {}\n[... earlier turns left out]\n{tail}", clip(first.text(), SEED_FIRST_CHARS)),
        None => tail,
    }
}

fn checkpoint_refname(slug: &str, tid: &str, turn: u32, kind: &CheckpointKind, id: u64) -> String {
    match kind {
        CheckpointKind::BeforeRevert => checkpoint::refname(slug, tid, turn, Some(id)),
        CheckpointKind::ReviewEdit => checkpoint::edit_refname(slug, tid, turn, id),
        CheckpointKind::Start | CheckpointKind::Turn | CheckpointKind::Import | CheckpointKind::Other(_) => {
            checkpoint::refname(slug, tid, turn, None)
        }
    }
}

impl Hub {
    fn checkpoints_path(&self, slug: &str, tid: &str) -> PathBuf {
        self.store.thread_dir(slug, tid).join("checkpoints.jsonl")
    }

    /// The transcript as it was at a checkpoint, once it can no longer be read off the live one.
    fn transcript_copy(&self, slug: &str, tid: &str, id: u64) -> PathBuf {
        self.store.thread_dir(slug, tid).join(format!("checkpoints/{id:04}.transcript.jsonl"))
    }

    pub(crate) fn checkpoints(&self, slug: &str, tid: &str) -> Vec<Checkpoint> {
        self.store.read_jsonl(&self.checkpoints_path(slug, tid))
    }

    /// Where this thread's file snapshots live, or, in plain words, why it has none.
    pub(crate) fn snapshots(&self, slug: &str, t: &ThreadMeta) -> Result<Snapshots, String> {
        self.snap_spec(slug, t)?.open()
    }

    fn snap_spec(&self, slug: &str, t: &ThreadMeta) -> Result<SnapSpec, String> {
        if let Some(why) = super::handoff::no_snapshots(t) {
            return Err(why);
        }
        let cwd = std::path::Path::new(&t.cwd);
        match (&t.repo(), &t.branch()) {
            (Some(_), Some(_)) => {
                if !cwd.join(".git").exists() {
                    return Err("This thread's worktree has not been created yet, so there are no files to checkpoint.".into());
                }
                Ok(SnapSpec::Worktree(cwd.to_path_buf()))
            }
            (Some(repo), None) => Err(format!("This thread works directly in the `{repo}` repository, which it shares with you and with other threads. Its files are not checkpointed and cannot be reverted from here; its chat can.")),
            _ => {
                if !cwd.exists() {
                    return Err("This thread's work folder has not been created yet, so there are no files to checkpoint.".into());
                }
                Ok(SnapSpec::Private { git_dir: self.store.thread_dir(slug, &t.id).join("checkpoints.git"), work_tree: cwd.to_path_buf() })
            }
        }
    }

    pub(crate) fn emit_checkpoints(&self, slug: &str, tid: &str) {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)) else { return };
        let note = self.snapshots(slug, t).err();
        let turn_changes = self.store.read_turn_changes(slug, tid);
        self.emit(UiEvent::Checkpoints { slug: slug.to_owned(), tid: tid.to_owned(), items: self.checkpoints(slug, tid), files_note: note, turn_changes });
    }

    /// Apply every finished background checkpoint result waiting on the worker channel.
    pub(crate) fn drain_completed_checkpoints(&mut self) {
        let mut ready = Vec::new();
        if let Some(worker) = &self.checkpoint_worker {
            while let Ok(res) = worker.done_rx.try_recv() {
                ready.push(res);
            }
        }
        for res in ready {
            self.apply_checkpoint_result(res);
        }
    }

    /// Whether `(slug, tid)` has a background checkpoint snapshot queued or running.
    pub(crate) fn checkpoint_pending(&self, slug: &str, tid: &str) -> bool {
        self.checkpoints_pending.get(&(slug.to_owned(), tid.to_owned())).copied().unwrap_or(0) > 0
    }

    fn apply_checkpoint_result(&mut self, res: CheckpointResult) {
        let key = (res.slug.clone(), res.tid.clone());
        let mut drained_thread = false;
        if let Some(n) = self.checkpoints_pending.get_mut(&key) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.checkpoints_pending.remove(&key);
                self.checkpoint_next_id.remove(&key);
                drained_thread = true;
            }
        }
        if let Some(e) = res.err {
            self.toast(format!("Could not checkpoint the files of \"{}\": {e}", self.title_of(&res.slug, &res.tid)));
        }
        if !self.has_thread_entry(&res.slug, &res.tid) {
            return;
        }
        if let Some(tree) = res.tree {
            if let Some(tm) = self.thread_mut(&res.slug, &res.tid) {
                tm.checkpoint_tree = Some(tree);
            }
            self.save_thread(&res.slug, &res.tid);
        }
        if let Err(e) = self.store.append_jsonl(&self.checkpoints_path(&res.slug, &res.tid), &res.cp) {
            self.toast(format!("Could not record the checkpoint of \"{}\": {e}", self.title_of(&res.slug, &res.tid)));
            return;
        }
        self.emit_checkpoints(&res.slug, &res.tid);
        if drained_thread && !self.stopping {
            // A thread with a queued message waits in `Queued` until its turn-end snapshot
            // finishes so the next turn never edits the worktree mid-snapshot.
            self.start_queued();
        }
    }

    fn has_thread_entry(&self, slug: &str, tid: &str) -> bool {
        self.projects.get(slug).is_some_and(|p| p.threads.contains_key(tid))
    }

    fn wait_checkpoint_barrier(&mut self) {
        if let Some(worker) = &self.checkpoint_worker {
            let (ack_tx, ack_rx) = mpsc::channel();
            if worker.req_tx.send(CheckpointReq::Barrier(ack_tx)).is_ok() {
                let _ = ack_rx.recv();
            }
        }
        self.drain_completed_checkpoints();
    }

    /// Ensure every queued checkpoint for `(slug, tid)` has finished and been persisted.
    pub(crate) fn flush_checkpoints_for(&mut self, slug: &str, tid: &str) {
        self.drain_completed_checkpoints();
        if self.checkpoints_pending.get(&(slug.to_owned(), tid.to_owned())).copied().unwrap_or(0) > 0 {
            self.wait_checkpoint_barrier();
        }
    }

    /// Ensure every queued checkpoint for `slug` has finished and been persisted.
    pub(crate) fn flush_checkpoints_for_project(&mut self, slug: &str) {
        self.drain_completed_checkpoints();
        if self.checkpoints_pending.keys().any(|(s, _)| s == slug) {
            self.wait_checkpoint_barrier();
        }
    }

    /// Drain and join the background checkpoint worker during Hub shutdown.
    pub(crate) fn shutdown_checkpoint_worker(&mut self) {
        self.drain_completed_checkpoints();
        if let Some(worker) = self.checkpoint_worker.take() {
            let CheckpointWorker { req_tx, done_rx, mut join } = worker;
            drop(req_tx);
            if let Some(j) = join.take() {
                let _ = j.join();
            }
            while let Ok(res) = done_rx.try_recv() {
                self.apply_checkpoint_result(res);
            }
        }
    }

    /// Record a checkpoint of the thread as it is now.
    ///
    /// Regular turn-end checkpoints offload `Snapshots::snapshot` onto the FIFO `loom-checkpoint`
    /// worker thread so the Hub actor loop never stalls on git I/O. `Start`, `BeforeRevert`, and
    /// shutdown checkpoints run synchronously because their caller immediately depends on the
    /// persisted file snapshot or the Hub loop has already exited.
    pub(crate) fn checkpoint(&mut self, slug: &str, tid: &str, kind: CheckpointKind, summary: &str) -> Option<Checkpoint> {
        let sync_required = self.stopping || matches!(kind, CheckpointKind::Start | CheckpointKind::BeforeRevert | CheckpointKind::ReviewEdit);
        if !sync_required {
            self.drain_completed_checkpoints();
            let now = self.now();
            let t = self.projects.get(slug)?.threads.get(tid)?.clone();
            if let Ok(spec) = self.snap_spec(slug, &t) {
                let key = (slug.to_owned(), tid.to_owned());
                let pending = self.checkpoints_pending.get(&key).copied().unwrap_or(0);
                let (id, prev_oid) = if pending > 0 {
                    let id = self.checkpoint_next_id.get(&key).copied().unwrap_or(1);
                    (id, PrevOid::UseWorkerLast)
                } else {
                    let rows = self.checkpoints(slug, tid);
                    let id = rows.last().map_or(1, |c| c.id + 1);
                    let prev = rows.iter().rev().find_map(|c| c.oid.clone());
                    (id, PrevOid::FromDisk(prev))
                };
                let transcript_n = self.rt(slug, tid).and_then(|rt| rt.items.last().map(|i| i.n)).unwrap_or(0);
                let refname = checkpoint_refname(slug, tid, t.turns, &kind, id);
                let message = format!("Loom checkpoint: {slug}/{tid} {} (turn {})", kind.as_str(), t.turns);
                let cp = Checkpoint {
                    id,
                    ts: now,
                    turn: t.turns,
                    kind: kind.clone(),
                    summary: clip(summary.lines().next().unwrap_or("").trim(), 140),
                    files_changed: 0,
                    transcript_n,
                    oid: None,
                    refname: None,
                    native_session_id: t.native_session_id.clone(),
                    session_turns: t.turns,
                    started: t.started,
                    cost_checkpoint_usd: t.cost_checkpoint_usd,
                    state: t.state.clone(),
                    provider: t.provider.clone(),
                };
                let worker = self.checkpoint_worker.get_or_insert_with(|| CheckpointWorker::spawn(self.tx.clone()));
                if worker
                    .req_tx
                    .send(CheckpointReq::Job(Box::new(CheckpointJob {
                        slug: slug.to_owned(),
                        tid: tid.to_owned(),
                        cp,
                        refname,
                        message,
                        spec,
                        prev_oid,
                    })))
                    .is_ok()
                {
                    *self.checkpoints_pending.entry(key.clone()).or_insert(0) += 1;
                    self.checkpoint_next_id.insert(key, id + 1);
                    return None;
                }
            }
        }
        self.checkpoint_sync(slug, tid, kind, summary)
    }

    fn checkpoint_sync(&mut self, slug: &str, tid: &str, kind: CheckpointKind, summary: &str) -> Option<Checkpoint> {
        self.flush_checkpoints_for(slug, tid);
        let now = self.now();
        let t = self.projects.get(slug)?.threads.get(tid)?.clone();
        let rows = self.checkpoints(slug, tid);
        let id = rows.last().map_or(1, |c| c.id + 1);
        let items = self.rt(slug, tid).map(|rt| rt.items.clone()).unwrap_or_default();
        // The starting point is before the first message, whatever is already waiting to be sent.
        let transcript_n = if kind == CheckpointKind::Start { 0 } else { items.last().map_or(0, |i| i.n) };
        let refname = checkpoint_refname(slug, tid, t.turns, &kind, id);
        let (oid, refname, files_changed) = match self.snapshots(slug, &t) {
            Ok(s) => match s.snapshot(&refname, &format!("Loom checkpoint: {slug}/{tid} {} (turn {})", kind.as_str(), t.turns)) {
                Ok(oid) => {
                    let changed = rows.iter().rev().find_map(|c| c.oid.clone()).map_or(0, |prev| s.changed_between(&prev, &oid).len() as u32);
                    let tree = s.tree_of(&oid).ok();
                    if let Some(tm) = self.thread_mut(slug, tid) {
                        tm.checkpoint_tree = tree;
                    }
                    self.save_thread(slug, tid);
                    (Some(oid), Some(refname), changed)
                }
                Err(e) => {
                    self.toast(format!("Could not checkpoint the files of \"{}\": {e:#}", t.title));
                    (None, None, 0)
                }
            },
            Err(_) => (None, None, 0),
        };
        let cp = Checkpoint {
            id,
            ts: now,
            turn: t.turns,
            kind: kind.clone(),
            summary: clip(summary.lines().next().unwrap_or("").trim(), 140),
            files_changed,
            transcript_n,
            oid,
            refname,
            native_session_id: t.native_session_id.clone(),
            session_turns: t.turns,
            started: t.started,
            cost_checkpoint_usd: t.cost_checkpoint_usd,
            state: t.state.clone(),
            provider: t.provider.clone(),
        };
        if let Err(e) = self.store.append_jsonl(&self.checkpoints_path(slug, tid), &cp) {
            self.toast(format!("Could not record the checkpoint of \"{}\": {e}", t.title));
            return None;
        }
        if kind == CheckpointKind::BeforeRevert {
            // The undo point of a revert keeps the whole conversation as it stands.
            let _ = self.store.write_rows(&self.transcript_copy(slug, tid, id), &items);
        }
        self.emit_checkpoints(slug, tid);
        Some(cp)
    }

    fn revert_blocked(&mut self, slug: &str, tid: &str, text: String) {
        self.emit(UiEvent::RevertBlocked { slug: slug.to_owned(), tid: tid.to_owned(), text, changed: Vec::new() });
    }

    fn prepare_file_revert(
        &mut self,
        slug: &str,
        tid: &str,
        t: &ThreadMeta,
        rows: &[Checkpoint],
        cp: &Checkpoint,
    ) -> Option<(checkpoint::Snapshots, String)> {
        let s = match self.snapshots(slug, t) {
            Ok(s) => s,
            Err(why) => {
                self.revert_blocked(slug, tid, format!("Nothing was reverted. {why}"));
                return None;
            }
        };
        let Some(oid) = cp.oid.clone() else {
            self.revert_blocked(slug, tid, "Nothing was reverted. That checkpoint has no file snapshot.".into());
            return None;
        };
        if let Some(latest) = t.checkpoint_tree.clone().or_else(|| rows.iter().rev().find_map(|c| c.oid.clone())) {
            match s.changed_since(&latest) {
                Ok(changed) if changed.is_empty() => {}
                Ok(changed) => {
                    let text = checkpoint::conflict_text(&changed);
                    self.emit(UiEvent::RevertBlocked { slug: slug.to_owned(), tid: tid.to_owned(), text, changed });
                    return None;
                }
                Err(e) => {
                    self.revert_blocked(slug, tid, format!("Nothing was reverted. The worktree could not be compared with its last checkpoint: {e:#}"));
                    return None;
                }
            }
        }
        Some((s, oid))
    }

    /// Revert a thread to one of its checkpoints.
    pub(crate) fn revert(&mut self, slug: &str, tid: &str, id: u64, what: RevertWhat) {
        self.flush_checkpoints_for(slug, tid);
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        let busy = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.holds_slot()) || matches!(t.state, ThreadState::Working | ThreadState::Landing);
        if busy {
            return self.revert_blocked(slug, tid, "Nothing was reverted. This thread is working: stop it or wait for the turn to end, then revert.".into());
        }
        if self.handoff_preparing(slug, tid) {
            return self.revert_blocked(slug, tid, "Nothing was reverted. A handoff of this thread is being prepared; revert once it has finished.".into());
        }
        let rows = self.checkpoints(slug, tid);
        let Some(cp) = rows.iter().find(|c| c.id == id).cloned() else {
            return self.revert_blocked(slug, tid, "Nothing was reverted. That checkpoint no longer exists.".into());
        };
        let snaps = if what.files() {
            let Some(prepared) = self.prepare_file_revert(slug, tid, &t, &rows, &cp) else { return };
            Some(prepared)
        } else {
            None
        };
        let label = match cp.kind {
            CheckpointKind::Start => "the start of the thread".to_owned(),
            CheckpointKind::BeforeRevert => format!("\"{}\"", cp.summary),
            CheckpointKind::ReviewEdit => format!("review edit ({})", cp.summary),
            CheckpointKind::Turn | CheckpointKind::Import | CheckpointKind::Other(_) => format!("turn {}", cp.turn),
        };
        let before = self.checkpoint(slug, tid, CheckpointKind::BeforeRevert, &format!("Before reverting {} to {label}", what.words()));
        if let Some((s, oid)) = &snaps {
            if let Err(e) = s.restore(oid) {
                return self.revert_blocked(slug, tid, format!("The files could not be restored ({e:#}). The chat was not changed."));
            }
            let tree = s.tree_of(oid).ok();
            if let Some(tm) = self.thread_mut(slug, tid) {
                tm.checkpoint_tree = tree;
            }
        }
        if what.chat() {
            self.revert_chat(slug, tid, &cp);
        }
        let undo = before.map(|b| format!(" To undo, revert to the checkpoint \"{}\".", b.summary)).unwrap_or_default();
        self.tr_note(slug, tid, format!("Reverted {} to {label}.{undo}", what.words()));
        self.refresh_git_after_revert(slug, tid, &t);
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        self.emit_checkpoints(slug, tid);
        self.toast(format!("Reverted {} to {label}.", what.words()));
    }

    fn refresh_git_after_revert(&mut self, slug: &str, tid: &str, t: &ThreadMeta) {
        let facts = self.git_facts(slug, t);
        if let Some(tm) = self.thread_mut(slug, tid) {
            let changed = facts.ahead > 0 || facts.dirty;
            let keep_landed = tm.state.kind() == StateKind::Resolved && (tm.git.landed || tm.pr.as_ref().is_some_and(|p| p.state == crate::pr::PrState::Merged));
            tm.git = facts;
            if keep_landed {
                tm.git.landed = true;
            }
            if let ThreadState::ReadyForReview { why } | ThreadState::Idle { why } = &tm.state
                && tm.branch().is_some()
            {
                let why = why.clone();
                tm.state = if changed { ThreadState::ReadyForReview { why } } else { ThreadState::Idle { why } };
            }
        }
    }

    /// Put the conversation back to a checkpoint: the transcript, and the agent's own memory.
    fn revert_chat(&mut self, slug: &str, tid: &str, cp: &Checkpoint) {
        let now = self.now();
        let rows = self.checkpoints(slug, tid);
        let live = self.rt(slug, tid).map(|rt| rt.items.clone()).unwrap_or_default();
        for c in &rows {
            let copy = self.transcript_copy(slug, tid, c.id);
            if !copy.exists() {
                let view: Vec<TranscriptItem> = live.iter().filter(|i| i.n <= c.transcript_n).cloned().collect();
                let _ = self.store.write_rows(&copy, &view);
            }
        }
        let target: Vec<TranscriptItem> = self.store.read_rows(&self.transcript_copy(slug, tid, cp.id));
        self.close_session(slug, tid);
        let _ = self.store.write_rows(&self.store.transcript_path(slug, tid), &target);
        if let Some(rt) = self.rt(slug, tid) {
            rt.outbox.clear();
            rt.after_interrupt = false;
            rt.held = target.iter().filter(|i| i.delivery() == Some(Delivery::Queued)).map(|i| (i.n, i.text().to_owned())).collect();
            rt.items = target.clone();
        }
        let last_of_session = rows.iter().filter(|c| c.native_session_id == cp.native_session_id).map(|c| c.session_turns).max().unwrap_or(cp.session_turns);
        let reuse = cp.session_turns == last_of_session;
        let restored_model = (reuse && !cp.provider.is_empty())
            .then(|| self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| (t.provider.clone(), crate::handoff::model_for(&cp.provider, &t.model, "opus"), crate::handoff::effort_for(&cp.provider, &t.effort))))
            .flatten();
        let last_n = target.last().map_or(0, |i| i.n);
        if let Some(t) = self.thread_mut(slug, tid) {
            apply_chat_revert_meta(t, cp, ChatRevertSession { reuse, restored_model, last_n, has_items: !target.is_empty(), now });
        }
        self.save_thread(slug, tid);
        self.emit(UiEvent::Transcript { slug: slug.to_owned(), tid: tid.to_owned(), items: target });
        self.emit(UiEvent::ThreadStream { slug: slug.to_owned(), tid: tid.to_owned(), text: String::new() });
        if !reuse {
            self.tr_note(slug, tid, "The agent starts a fresh session from this point: it no longer remembers the later turns. Its next message is briefed with the conversation above.");
        }
    }

    /// The conversation up to now, for the first message of a session that starts after a chat
    /// revert (the new session has no memory of its own).
    pub(crate) fn conversation_so_far(&mut self, slug: &str, tid: &str) -> String {
        let items = self.rt(slug, tid).map(|rt| rt.items.clone()).unwrap_or_default();
        seed_text(&items)
    }

    /// A project is being deleted: its checkpoint refs go with it (the branches stay).
    pub(crate) fn prune_checkpoints(&self, slug: &str, repos: &[Repo]) {
        for r in repos {
            checkpoint::delete_refs(std::path::Path::new(&r.path), false, &checkpoint::project_ref_prefix(slug));
        }
    }

    /// Collect old file snapshots. A thread that has been Done for [`CHECKPOINT_KEEP_SECS`] keeps
    /// only its newest snapshot (what a reopen restores); the refs of the older ones are deleted,
    /// and their rows say they have no file snapshot. Chat reverts to them still work, and git
    /// removes the objects on its own schedule.
    pub(crate) fn collect_checkpoints(&mut self, slug: &str, now: i64) {
        self.flush_checkpoints_for_project(slug);
        let Some(p) = self.projects.get(slug) else { return };
        let old: Vec<ThreadMeta> = p.threads.values().filter(|t| t.state.resolved_at().is_some_and(|r| now - r >= CHECKPOINT_KEEP_SECS) && !p.live.get(&t.id).is_some_and(|l| l.holds_slot())).cloned().collect();
        for t in old {
            // Where the refs live: the project's repository (worktrees share its refs), or the
            // thread's private one. A thread in the repository itself has none.
            let (repo, bare) = match (&t.repo(), &t.branch()) {
                (Some(r), Some(_)) => match self.projects.get(slug).and_then(|p| p.meta.repo(r)) {
                    Some(r) => (PathBuf::from(&r.path), false),
                    None => continue,
                },
                (Some(_), None) => continue,
                _ => (self.store.thread_dir(slug, &t.id).join("checkpoints.git"), true),
            };
            let path = self.checkpoints_path(slug, &t.id);
            let mut rows = self.store.read_rows::<store::Row<Checkpoint>>(&path);
            let Some(newest) = rows.iter().rposition(|r| r.known().is_some_and(|c| c.oid.is_some())) else { continue };
            // Two checkpoints at the same turn share a ref: the one the newest uses stays.
            let kept_ref = rows[newest].known().and_then(|c| c.refname.clone());
            let mut n = 0;
            for c in rows[..newest].iter_mut().filter_map(store::Row::known_mut).filter(|c| c.refname.is_some()) {
                if c.refname == kept_ref || checkpoint::delete_ref(&repo, bare, c.refname.as_deref().unwrap_or_default()) {
                    c.oid = None;
                    c.refname = None;
                    n += 1;
                }
            }
            if n > 0 {
                let _ = self.store.write_rows(&path, &rows);
                self.emit_checkpoints(slug, &t.id);
            }
        }
    }
}

/// How long a Done thread keeps every file snapshot before older ones are collected.
pub const CHECKPOINT_KEEP_SECS: i64 = 30 * 86_400;

struct ChatRevertSession {
    reuse: bool,
    restored_model: Option<(String, String, String)>,
    last_n: u64,
    has_items: bool,
    now: i64,
}

fn apply_chat_revert_meta(t: &mut ThreadMeta, cp: &Checkpoint, sess: ChatRevertSession) {
    t.seed_packet = None;
    if sess.reuse {
        if let Some((current, model, effort)) = sess.restored_model.filter(|(current, _, _)| *current != cp.provider) {
            if t.segments.is_empty() {
                t.segments.push(Segment { provider: current, native_session_id: t.native_session_id.clone(), since: t.created, since_turn: 0, since_n: 0 });
            }
            t.segments.push(Segment { provider: cp.provider.clone(), native_session_id: cp.native_session_id.clone(), since: sess.now, since_turn: cp.turn, since_n: sess.last_n });
            t.provider = cp.provider.clone();
            t.model = model;
            t.effort = effort;
        }
        t.native_session_id = cp.native_session_id.clone();
        t.started = cp.started;
        t.cost_checkpoint_usd = cp.cost_checkpoint_usd;
        t.reseed = false;
    } else {
        t.native_session_id = uuid::Uuid::new_v4().to_string();
        t.started = false;
        t.cost_checkpoint_usd = 0.0;
        t.reseed = sess.has_items;
    }
    t.state = match &cp.state {
        ThreadState::Working | ThreadState::Queued { .. } | ThreadState::Landing => ThreadState::Idle { why: String::new() },
        ThreadState::Resolved { why, .. } => ThreadState::Resolved { at: Some(sess.now), why: why.clone() },
        ThreadState::WaitingOnYou(Wait::Limit(p)) => ThreadState::WaitingOnYou(Wait::Limit(LimitPark { auto: false, ..p.clone() })),
        ThreadState::Failed { why, .. } => ThreadState::Failed { why: why.clone(), retry: None },
        s @ (ThreadState::ReadyForReview { .. }
        | ThreadState::Idle { .. }
        | ThreadState::Stopped { .. }
        | ThreadState::WaitingOnYou(Wait::Permission { .. } | Wait::Asked { .. } | Wait::MergeConflict { .. })) => s.clone(),
    };
    t.pending_prompt = false;
    t.updated = sess.now;
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::model::{Delivery, Item};

    fn item(body: Item) -> TranscriptItem {
        TranscriptItem { n: 0, ts: 0, body }
    }

    fn user(text: &str, status: Delivery) -> TranscriptItem {
        item(Item::User { text: text.into(), status, steer: None })
    }

    fn said(text: &str) -> TranscriptItem {
        item(Item::Assistant { text: text.into() })
    }

    #[test]
    fn a_short_reseed_carries_the_whole_conversation_and_skips_unsent_messages() {
        let items = [user("Fix the login bug.", Delivery::Sent), said("On it."), user("never sent", Delivery::Queued), item(Item::Report(crate::model::TurnReport { text: "Fixed.".into(), status: crate::report::ReportStatus::Done, question: String::new(), options: vec![], multi_select: false, recommended: None, picked: None, decision: None, safeguards: vec![], detail: String::new(), ui: vec![] }))];
        assert_eq!(seed_text(&items), "user: Fix the login bug.\nyou: On it.\nyour report (done): Fixed.\n");
    }

    #[test]
    fn a_long_reseed_keeps_the_first_request_word_for_word_in_front() {
        let mut items = vec![user("queued first", Delivery::Queued), user("Ship the original ask, exactly as typed.", Delivery::Sent)];
        for t in 0..40 {
            items.push(said(&format!("step {t} {}", "z".repeat(400))));
        }
        let s = seed_text(&items);
        assert!(s.starts_with("first request: Ship the original ask, exactly as typed.\n[... earlier turns left out]\n"), "{}", &s[..200]);
        assert!(s.contains("step 39 ") && !s.contains("step 0 ") && !s.contains("queued first"));
        assert!(s.chars().count() <= SEED_CHARS + SEED_FIRST_CHARS + 100);
    }
}
