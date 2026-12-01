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
use crate::checkpoint::{self, Checkpoint, RevertWhat, Snapshots};

const SEED_CHARS: usize = 8_000;

impl Hub {
    fn checkpoints_path(&self, slug: &str, tid: &str) -> PathBuf {
        self.store.thread_dir(slug, tid).join("checkpoints.jsonl")
    }

    /// The transcript as it was at a checkpoint, once it can no longer be read off the live one.
    fn transcript_copy(&self, slug: &str, tid: &str, id: u64) -> PathBuf {
        self.store.thread_dir(slug, tid).join(format!("checkpoints/{id:04}.transcript.jsonl"))
    }

    pub(crate) fn checkpoints(&self, slug: &str, tid: &str) -> Vec<Checkpoint> {
        store::read_jsonl(&self.checkpoints_path(slug, tid))
    }

    /// Where this thread's file snapshots live, or, in plain words, why it has none.
    pub(crate) fn snapshots(&self, slug: &str, t: &ThreadMeta) -> Result<Snapshots, String> {
        if let Some(why) = super::import::no_snapshots(t) {
            return Err(why);
        }
        let cwd = std::path::Path::new(&t.cwd);
        match (&t.repo, &t.branch) {
            (Some(_), Some(_)) => {
                if !cwd.join(".git").exists() {
                    return Err("This thread's worktree has not been created yet, so there are no files to checkpoint.".into());
                }
                Ok(Snapshots::for_worktree(cwd))
            }
            (Some(repo), None) => Err(format!("This thread works directly in the `{repo}` repository, which it shares with you and with other threads. Its files are not checkpointed and cannot be reverted from here; its chat can.")),
            _ => {
                if !cwd.exists() {
                    return Err("This thread's work folder has not been created yet, so there are no files to checkpoint.".into());
                }
                Snapshots::private(&self.store.thread_dir(slug, tid_of(t)).join("checkpoints.git"), cwd).map_err(|e| format!("File checkpoints are unavailable for this thread: {e}"))
            }
        }
    }

    pub(crate) fn emit_checkpoints(&self, slug: &str, tid: &str) {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)) else { return };
        let note = self.snapshots(slug, t).err();
        self.emit(UiEvent::Checkpoints { slug: slug.to_owned(), tid: tid.to_owned(), items: self.checkpoints(slug, tid), files_note: note });
    }

    /// Record a checkpoint of the thread as it is now. `kind` is `start`, `turn`, `before_revert`
    /// or `archive` (the last one of a fan-out candidate before its worktree is removed).
    pub(crate) fn checkpoint(&mut self, slug: &str, tid: &str, kind: &str, summary: &str) -> Option<Checkpoint> {
        let now = self.now();
        let t = self.projects.get(slug)?.threads.get(tid)?.clone();
        let rows = self.checkpoints(slug, tid);
        let id = rows.last().map_or(1, |c| c.id + 1);
        let items = self.rt(slug, tid).map(|rt| rt.items.clone()).unwrap_or_default();
        // The starting point is before the first message, whatever is already waiting to be sent.
        let transcript_n = if kind == "start" { 0 } else { items.last().map_or(0, |i| i.n) };
        // An archive checkpoint gets a ref of its own: it must never replace the turn's.
        let refname = if kind == "archive" { format!("{}{:04}-archive-{id}", checkpoint::ref_prefix(slug, tid), t.turns) } else { checkpoint::refname(slug, tid, t.turns, (kind == "before_revert").then_some(id)) };
        let (oid, refname, files_changed) = match self.snapshots(slug, &t) {
            Ok(s) => match s.snapshot(&refname, &format!("Loom checkpoint: {slug}/{tid} {kind} (turn {})", t.turns)) {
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
                    self.toast(format!("Could not checkpoint the files of {tid}: {e:#}"));
                    (None, None, 0)
                }
            },
            Err(_) => (None, None, 0),
        };
        let cp = Checkpoint {
            id,
            ts: now,
            turn: t.turns,
            kind: kind.to_owned(),
            summary: clip(summary.lines().next().unwrap_or("").trim(), 140),
            files_changed,
            transcript_n,
            oid,
            refname,
            native_session_id: t.native_session_id.clone(),
            session_turns: t.turns,
            started: t.started,
            cost_checkpoint_usd: t.cost_checkpoint_usd,
            state: t.state,
            reason: t.reason.clone(),
            provider: t.provider.clone(),
        };
        if let Err(e) = store::append_jsonl(&self.checkpoints_path(slug, tid), &cp) {
            self.toast(format!("Could not record the checkpoint of {tid}: {e}"));
            return None;
        }
        if kind == "before_revert" {
            // The undo point of a revert keeps the whole conversation as it stands.
            let _ = store::write_jsonl(&self.transcript_copy(slug, tid, id), &items);
        }
        self.emit_checkpoints(slug, tid);
        Some(cp)
    }

    fn revert_blocked(&mut self, slug: &str, tid: &str, text: String) {
        self.emit(UiEvent::RevertBlocked { slug: slug.to_owned(), tid: tid.to_owned(), text, changed: Vec::new() });
    }

    /// Revert a thread to one of its checkpoints.
    pub(crate) fn revert(&mut self, slug: &str, tid: &str, id: u64, what: RevertWhat) {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        let busy = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.holds_slot()) || matches!(t.state, ThreadState::Working | ThreadState::Landing);
        if busy {
            return self.revert_blocked(slug, tid, "Nothing was reverted. This thread is working: stop it or wait for the turn to end, then revert.".into());
        }
        if self.handoff_preparing(slug, tid) {
            return self.revert_blocked(slug, tid, "Nothing was reverted. A handoff of this thread is being prepared; revert once it has finished.".into());
        }
        if t.archived {
            return self.revert_blocked(slug, tid, "Nothing was reverted. This candidate is archived and has no worktree; reopen it first.".into());
        }
        let rows = self.checkpoints(slug, tid);
        let Some(cp) = rows.iter().find(|c| c.id == id).cloned() else {
            return self.revert_blocked(slug, tid, "Nothing was reverted. That checkpoint no longer exists.".into());
        };
        // Check everything a files revert needs before anything is changed.
        let mut snaps = None;
        if what.files() {
            let s = match self.snapshots(slug, &t) {
                Ok(s) => s,
                Err(why) => return self.revert_blocked(slug, tid, format!("Nothing was reverted. {why}")),
            };
            let Some(oid) = cp.oid.clone() else {
                return self.revert_blocked(slug, tid, "Nothing was reverted. That checkpoint has no file snapshot.".into());
            };
            // The worktree must still be what the thread last left there (its last checkpoint,
            // or its last revert): anything else changed outside the thread, and a revert
            // would overwrite it.
            if let Some(latest) = t.checkpoint_tree.clone().or_else(|| rows.iter().rev().find_map(|c| c.oid.clone())) {
                match s.changed_since(&latest) {
                    Ok(changed) if changed.is_empty() => {}
                    Ok(changed) => {
                        let text = checkpoint::conflict_text(&changed);
                        self.emit(UiEvent::RevertBlocked { slug: slug.to_owned(), tid: tid.to_owned(), text, changed });
                        return;
                    }
                    Err(e) => return self.revert_blocked(slug, tid, format!("Nothing was reverted. The worktree could not be compared with its last checkpoint: {e:#}")),
                }
            }
            snaps = Some((s, oid));
        }
        let label = match cp.kind.as_str() {
            "start" => "the start of the thread".to_owned(),
            "before_revert" => format!("\"{}\"", cp.summary),
            _ => format!("turn {}", cp.turn),
        };
        // 1. The revert is checkpointed first: that row is how it is undone.
        let before = self.checkpoint(slug, tid, "before_revert", &format!("Before reverting {} to {label}", what.words()));
        // 2. Files.
        if let Some((s, oid)) = &snaps {
            if let Err(e) = s.restore(oid) {
                return self.revert_blocked(slug, tid, format!("The files could not be restored ({e:#}). The chat was not changed."));
            }
            // What the worktree is now expected to hold, for the next "changed outside?" check.
            let tree = s.tree_of(oid).ok();
            if let Some(tm) = self.thread_mut(slug, tid) {
                tm.checkpoint_tree = tree;
            }
        }
        // 3. Chat.
        if what.chat() {
            self.revert_chat(slug, tid, &cp);
        }
        let undo = before.map(|b| format!(" To undo, revert to the checkpoint \"{}\".", b.summary)).unwrap_or_default();
        self.tr_push(slug, tid, "system", format!("Reverted {} to {label}.{undo}", what.words()), |_| {});
        // The worktree may now have (or no longer have) changes to review.
        let facts = self.git_facts(slug, &t);
        if let Some(tm) = self.thread_mut(slug, tid) {
            let changed = facts.ahead > 0 || facts.dirty;
            tm.git = facts;
            if matches!(tm.state, ThreadState::ReadyForReview | ThreadState::Idle) && tm.branch.is_some() {
                tm.state = if changed { ThreadState::ReadyForReview } else { ThreadState::Idle };
            }
        }
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        self.emit_checkpoints(slug, tid);
        self.toast(format!("Reverted {} to {label}.", what.words()));
    }

    /// Put the conversation back to a checkpoint: the transcript, and the agent's own memory.
    fn revert_chat(&mut self, slug: &str, tid: &str, cp: &Checkpoint) {
        let now = self.now();
        let rows = self.checkpoints(slug, tid);
        let live = self.rt(slug, tid).map(|rt| rt.items.clone()).unwrap_or_default();
        // Every checkpoint so far can still be read off the live transcript (it only ever grew
        // since the last chat revert). Cutting it ends that, so keep each one's view first.
        for c in &rows {
            let copy = self.transcript_copy(slug, tid, c.id);
            if !copy.exists() {
                let view: Vec<&TranscriptItem> = live.iter().filter(|i| i.n <= c.transcript_n).collect();
                let _ = store::write_jsonl(&copy, &view);
            }
        }
        let target: Vec<TranscriptItem> = store::read_jsonl(&self.transcript_copy(slug, tid, cp.id));
        // An idle worker process belongs to the conversation being left.
        self.close_session(slug, tid);
        let _ = store::write_jsonl(&self.store.transcript_path(slug, tid), &target);
        if let Some(rt) = self.rt(slug, tid) {
            rt.outbox.clear();
            rt.after_interrupt = false;
            rt.held = target.iter().filter(|i| i.kind == "user" && i.status == "queued").map(|i| (i.n, i.text.clone())).collect();
            rt.items = target.clone();
        }
        // The provider session. If the checkpoint is the last thing that session ever did, the
        // session itself is that point in time and is resumed as it is (a true undo). Otherwise
        // the session has moved on: the thread starts a fresh one, and its next message carries
        // the conversation so far, because the agent will not remember it.
        let last_of_session = rows.iter().filter(|c| c.native_session_id == cp.native_session_id).map(|c| c.session_turns).max().unwrap_or(cp.session_turns);
        let reuse = cp.session_turns == last_of_session;
        let restored_model = self.projects.get(slug).and_then(|p| p.threads.get(tid))
            .filter(|t| reuse && !cp.provider.is_empty() && t.provider != cp.provider)
            .map(|t| {
                let model = self.handoff_model(slug, &cp.provider, &t.model);
                let effort = crate::handoff::effort_for(&cp.provider, &t.effort);
                (t.provider.clone(), model, effort)
            });
        let last_n = target.last().map_or(0, |i| i.n);
        if let Some(t) = self.thread_mut(slug, tid) {
            // A session that was opened by a handoff no longer needs its packet either way.
            t.seed_packet = None;
            if reuse {
                // The session is that point in time, on the provider it ran on (a revert across a
                // handoff goes back to the earlier provider, recorded as a segment).
                if let Some((current, model, effort)) = restored_model {
                    if t.segments.is_empty() {
                        t.segments.push(Segment { provider: current, native_session_id: t.native_session_id.clone(), since: t.created, since_turn: 0, since_n: 0 });
                    }
                    t.segments.push(Segment { provider: cp.provider.clone(), native_session_id: cp.native_session_id.clone(), since: now, since_turn: cp.turn, since_n: last_n });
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
                t.reseed = !target.is_empty();
            }
            // The thread is where it was then, except that nothing is running.
            t.state = match cp.state {
                ThreadState::Working | ThreadState::Queued | ThreadState::Landing => ThreadState::Idle,
                s => s,
            };
            t.reason = if matches!(cp.state, ThreadState::Working | ThreadState::Queued | ThreadState::Landing) { String::new() } else { cp.reason.clone() };
            t.resolved_at = (t.state == ThreadState::Resolved).then_some(now);
            t.limit_park = None;
            t.limit_resets_at = None;
            t.pending_prompt = false;
            t.updated = now;
        }
        self.save_thread(slug, tid);
        self.emit(UiEvent::Transcript { slug: slug.to_owned(), tid: tid.to_owned(), items: target });
        self.emit(UiEvent::ThreadStream { slug: slug.to_owned(), tid: tid.to_owned(), text: String::new() });
        if !reuse {
            self.tr_push(slug, tid, "system", "The agent starts a fresh session from this point: it no longer remembers the later turns. Its next message is briefed with the conversation above.", |_| {});
        }
    }

    /// The conversation up to now, for the first message of a session that starts after a chat
    /// revert (the new session has no memory of its own).
    pub(crate) fn conversation_so_far(&mut self, slug: &str, tid: &str) -> String {
        let items = self.rt(slug, tid).map(|rt| rt.items.clone()).unwrap_or_default();
        let mut out = String::new();
        for it in items.iter().filter(|i| !(i.kind == "user" && matches!(i.status.as_str(), "pending" | "sending" | "queued" | "removed"))) {
            let line = match it.kind.as_str() {
                "user" => format!("user: {}", clip(&it.text, 1_500)),
                "assistant" => format!("you: {}", clip(&it.text, 1_500)),
                "report" => format!("your report ({}): {}", it.status, clip(&it.text, 1_200)),
                "tool" => format!("[you ran {} ({}): {}]", it.tool, it.status, clip(&it.detail, 200)),
                _ => continue,
            };
            out.push_str(&line);
            out.push('\n');
        }
        let n = out.chars().count();
        if n > SEED_CHARS { out.chars().skip(n - SEED_CHARS).collect() } else { out }
    }

    /// A project is being deleted: its checkpoint refs go with it (the branches stay).
    pub(crate) fn prune_checkpoints(&self, slug: &str, repos: &[Repo]) {
        for r in repos {
            checkpoint::delete_refs(std::path::Path::new(&r.path), false, &checkpoint::project_ref_prefix(slug));
        }
    }
}

fn tid_of(t: &ThreadMeta) -> &str {
    &t.id
}
