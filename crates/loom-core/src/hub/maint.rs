//! Timers, crash recovery, process bookkeeping, project lifecycle, review/merge and schedules.

use super::*;
use crate::coordinator::prompt::Event;
use crate::git::MergeOutcome;
use crate::schedule::Cron;
use crate::thread_fsm::Ev;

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

impl Hub {
    pub(crate) fn tick(&mut self) {
        let now = self.now();
        self.check_presence();
        let slugs: Vec<String> = self.projects.keys().cloned().collect();
        for slug in &slugs {
            // Flush coalesced live text.
            self.flush_coord_stream(slug);
            let tids: Vec<String> = self.projects[slug].live.iter().filter(|(_, l)| l.stream_dirty).map(|(t, _)| t.clone()).collect();
            for tid in tids {
                self.flush_thread_stream(slug, &tid);
            }
            // Batched thread reports: held while the person is away, batched while other
            // threads work, sent at once when one needs the person.
            if self.reports_ready(slug) {
                self.flush_reports(slug);
            }
            // Idle grace: a thread's process is closed after sitting idle; the next message resumes it.
            let grace = Duration::from_secs(self.cfg.idle_grace_secs);
            let idle: Vec<String> = self.projects[slug].live.iter().filter(|(_, l)| !l.holds_slot() && l.idle_since.is_some_and(|t| t.elapsed() >= grace)).map(|(t, _)| t.clone()).collect();
            for tid in idle {
                self.close_session(slug, &tid);
            }
            // A turn that was owed (a message queued mid-turn) but never started within 30 s is
            // written off, so a provider that dropped it cannot hold a worker slot forever.
            if let Some(p) = self.projects.get_mut(slug) {
                for l in p.live.values_mut().filter(|l| !l.in_turn && l.gap_since.is_some_and(|t| t.elapsed() > Duration::from_secs(30))) {
                    l.pending_turns = 0;
                    l.gap_since = None;
                    l.idle_since = Some(Instant::now());
                }
            }
            // Liveness: a process that vanished without an exit event is treated as lost.
            let dead: Vec<String> = self.projects.get_mut(slug).map(|p| p.live.iter_mut().filter_map(|(t, l)| (l.in_turn && l.last_emit.elapsed() > Duration::from_secs(10) && l.session.as_mut().is_some_and(|s| !s.is_alive())).then(|| t.clone())).collect()).unwrap_or_default();
            for tid in dead {
                if let Some(l) = self.projects.get_mut(slug).and_then(|p| p.live.remove(&tid)) {
                    self.unregister_child(l.pgid);
                }
                self.tr_push(slug, &tid, "system", "The worker process disappeared. Nothing was re-sent; send a message to continue.", |_| {});
                self.set_state(slug, &tid, &Ev::Lost("The worker process disappeared".into()));
                self.hold_failure(slug, &tid, "the worker process disappeared");
                self.checkpoint(slug, &tid, "turn", "Interrupted: the worker process disappeared");
            }
            // Usage limits: continue at the reported reset, once, if the project allows it.
            let resume: Vec<String> = self.projects[slug]
                .threads
                .values()
                .filter(|t| t.state == ThreadState::WaitingOnYou && t.limit_resets_at.is_some_and(|r| now >= r + self.cfg.limit_grace_secs))
                .map(|t| t.id.clone())
                .collect();
            let (auto, active) = (self.projects[slug].meta.auto_continue_on_limit, self.projects[slug].meta.status == ProjectStatus::Active);
            for tid in resume {
                if auto && active {
                    self.continue_after_limit(slug, &tid, true);
                }
            }
            self.run_schedules(slug, now);
            self.emit_activity(slug);
        }
        // Hourly: resolve threads idle for a week.
        if now - self.last_sweep >= 3600 {
            self.last_sweep = now;
            for slug in &slugs {
                self.sweep_idle(slug, now);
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
            .map(|(tid, l)| crate::activity::ThreadActivity { tid: tid.clone(), action: l.action.clone(), action_since: l.action_since, turn_started: l.turn_started, last_event: l.last_event, queued: p.rt.get(tid).map_or(0, |rt| rt.held.len()) })
            .collect();
        items.sort_by(|a, b| a.tid.cmp(&b.tid));
        let same = items.len() == p.activity_sent.len()
            && items.iter().zip(&p.activity_sent).all(|(a, b)| a.tid == b.tid && a.action == b.action && a.action_since == b.action_since && a.turn_started == b.turn_started && a.queued == b.queued && a.last_event - b.last_event < 5);
        if same {
            return;
        }
        p.activity_sent = items.clone();
        self.emit(UiEvent::Activity { slug: slug.to_owned(), items });
    }

    /// Resume a thread parked on a usage limit: `auto` when the reset (plus grace) arrived,
    /// otherwise the user pressed Resume. The provider session continues from the turn the limit
    /// stopped; only this app-written nudge is sent, never the user's message again.
    pub(crate) fn continue_after_limit(&mut self, slug: &str, tid: &str, auto: bool) {
        let Some(t) = self.thread_mut(slug, tid) else { return };
        let parked = t.state == ThreadState::WaitingOnYou && (t.limit_park.is_some() || t.limit_resets_at.is_some() || t.reason.starts_with("Usage limit"));
        if !parked {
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
        t.limit_resets_at = None;
        t.limit_park = None;
        // Once per limit: not re-armed until a turn completes normally.
        t.limit_continued = true;
        self.save_thread(slug, tid);
        let text = if auto { "Resumed after the limit reset" } else { "Resumed by you" };
        self.tr_push(slug, tid, "system", format!("{text}."), |_| {});
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: text.to_owned() });
        self.send_to_thread(slug, tid, "The usage limit has reset. Continue where you left off.");
    }

    fn sweep_idle(&mut self, slug: &str, now: i64) {
        let stale: Vec<String> = self.projects.get(slug).map(|p| p.threads.values().filter(|t| t.state == ThreadState::Idle && now - t.updated >= WEEK).map(|t| t.id.clone()).collect()).unwrap_or_default();
        for tid in stale {
            self.set_state(slug, &tid, &Ev::Resolve("Done: no activity for 7 days".into()));
        }
    }

    // ---- crash recovery ---------------------------------------------------------------------

    /// Reconcile what a crash (or quit) left behind. Nothing uncertain is ever replayed.
    pub(crate) fn recover_project(&mut self, slug: &str) {
        let Some(p) = self.projects.get(slug) else { return };
        let tids: Vec<(String, ThreadState, bool)> = p.threads.values().map(|t| (t.id.clone(), t.state, t.pending_prompt)).collect();
        for (tid, state, pending_prompt) in tids {
            // A handoff cut off before its switch: the thread is on its old provider.
            self.recover_handoffs(slug, &tid);
            let items = self.store.transcript(slug, &tid);
            let pending: Vec<(u64, String)> = items.iter().filter(|i| i.kind == "user" && i.status == "pending").map(|i| (i.n, i.text.clone())).collect();
            // A message caught between "about to write" and "written" may have reached the worker.
            let mid_send = items.iter().any(|i| i.kind == "user" && i.status == "sending");
            // Messages the user queued never left Loom: they are still queued (listed, removable,
            // sendable by hand, and sent after the next turn that completes). Never sent at launch.
            let queued: VecDeque<(u64, String)> = items.iter().filter(|i| i.kind == "user" && i.status == "queued").map(|i| (i.n, i.text.clone())).collect();
            if !queued.is_empty() {
                if let Some(p) = self.projects.get_mut(slug) {
                    p.rt.entry(tid.clone()).or_default().held = queued;
                }
            }
            match state {
                // A queued thread whose prompt never left the app is certain-not-dispatched: it may start.
                ThreadState::Queued if !mid_send && (pending_prompt || !pending.is_empty()) => {
                    if let Some(p) = self.projects.get_mut(slug) {
                        let rt = p.rt.entry(tid.clone()).or_default();
                        rt.items = items;
                        rt.loaded = true;
                        rt.outbox = pending.into();
                    }
                }
                ThreadState::Working | ThreadState::Landing | ThreadState::Queued => {
                    // A turn was in flight. Its outcome is unknown, so it is not resumed or re-sent.
                    let path = self.store.transcript_path(slug, &tid);
                    let mut items = items;
                    let mut touched = false;
                    for i in items.iter_mut().filter(|i| i.kind == "user" && (i.status == "pending" || i.status == "sending")) {
                        i.status = "uncertain".into();
                        touched = true;
                    }
                    for i in items.iter_mut().filter(|i| (i.kind == "tool" && i.status == "running") || (i.kind == "permission" && i.status == "open")) {
                        i.status = if i.kind == "permission" { "expired".into() } else { "interrupted".into() };
                        touched = true;
                    }
                    if touched {
                        let _ = store::write_jsonl(&path, &items);
                    }
                    self.tr_push(slug, &tid, "system", "Loom quit while this thread was working. Nothing was re-sent; send a message to continue from where it stopped.", |_| {});
                    self.set_state(slug, &tid, &Ev::Halted("Interrupted when Loom quit".into()));
                    // Whatever the cut-off turn left in the worktree is part of the thread's history.
                    self.checkpoint(slug, &tid, "turn", "Interrupted when Loom quit");
                }
                ThreadState::WaitingOnYou => {
                    // An open permission prompt died with its process.
                    if items.iter().any(|i| i.kind == "permission" && i.status == "open") {
                        let path = self.store.transcript_path(slug, &tid);
                        let mut items = items;
                        for i in items.iter_mut().filter(|i| i.kind == "permission" && i.status == "open") {
                            i.status = "expired".into();
                        }
                        let _ = store::write_jsonl(&path, &items);
                        self.set_state(slug, &tid, &Ev::Halted("Interrupted when Loom quit".into()));
                    }
                }
                _ => {}
            }
        }
        // A coordinator turn that never finished: say so, do not re-run it.
        let turns = self.store.project_dir(slug).join("coordinator/turns");
        let mut interrupted = false;
        if let Ok(rd) = std::fs::read_dir(&turns) {
            for e in rd.flatten() {
                if let Ok(mut v) = store::read_json::<serde_json::Value>(&e.path()) {
                    if v["state"] == "running" {
                        v["state"] = "interrupted".into();
                        let _ = store::write_json(&e.path(), &v);
                        interrupted = true;
                    }
                }
            }
        }
        // An action recorded as intended but never confirmed: uncertain, reported, never retried.
        let ledger = self.store.project_dir(slug).join("dispatch.jsonl");
        let rows: Vec<serde_json::Value> = store::read_jsonl(&ledger);
        let uncertain: Vec<String> = rows
            .iter()
            .filter(|r| r["state"] == "intent")
            .filter(|r| !rows.iter().any(|d| d["key"] == r["key"] && d["state"] != "intent"))
            .map(|r| format!("{} ({})", r["action"].as_str().unwrap_or("?"), r["key"].as_str().unwrap_or("?")))
            .collect();
        for u in &uncertain {
            let key = u.rsplit('(').next().unwrap_or("").trim_end_matches(')').to_owned();
            let _ = store::append_jsonl(&ledger, &serde_json::json!({"key": key, "action": "", "state": "uncertain", "detail": "interrupted before confirmation", "ts": self.now()}));
        }
        if interrupted || !uncertain.is_empty() {
            let mut text = String::from("Loom quit while the coordinator was working on your last message. It was not re-sent; send it again if you still need it.");
            if !uncertain.is_empty() {
                text.push_str(&format!(" These actions may or may not have run and were not retried: {}.", uncertain.join(", ")));
            }
            self.note(slug, text);
        }
        // A fan-out cut short between its merge and its archive is finished here.
        self.recover_fanouts(slug);
    }

    // ---- child process bookkeeping ----------------------------------------------------------

    fn children_path(&self) -> PathBuf {
        self.store.run_dir().join("children.json")
    }

    pub(crate) fn register_child(&self, pgid: i32, slug: &str, tid: &str) {
        let mut rows: Vec<ChildRow> = store::read_json(&self.children_path()).unwrap_or_default();
        rows.retain(|r| r.pgid != pgid);
        rows.push(ChildRow { pgid, slug: slug.to_owned(), tid: tid.to_owned(), hub_pid: std::process::id(), started: self.now() });
        let _ = store::write_json(&self.children_path(), &rows);
    }

    pub(crate) fn unregister_child(&self, pgid: i32) {
        let mut rows: Vec<ChildRow> = store::read_json(&self.children_path()).unwrap_or_default();
        let before = rows.len();
        rows.retain(|r| r.pgid != pgid);
        if rows.len() != before {
            let _ = store::write_json(&self.children_path(), &rows);
        }
    }

    /// Liveness check at launch: worker process groups left by a hub that is no longer running
    /// are terminated, so a stale worker can never keep editing after its app is gone.
    pub(crate) fn reap_stale_children(&self) {
        let rows: Vec<ChildRow> = store::read_json(&self.children_path()).unwrap_or_default();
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
        let _ = store::write_json(&self.children_path(), &kept);
    }

    /// Hold a `caffeinate -i` assertion while any thread is working (setting, default on).
    pub(crate) fn update_keep_awake(&mut self) {
        let working = self.cfg.keep_awake && !self.stopping && self.projects.values().any(|p| p.live.values().any(|l| l.holds_slot()));
        match (working, self.caffeinate.is_some()) {
            (true, false) => {
                // Long-lived, and started while worktree preparation may be running git on another
                // thread: the spawn must not overlap any other (`loom_engine::proc::spawn_locked`).
                self.caffeinate = loom_engine::proc::spawn_locked(std::process::Command::new("/usr/bin/caffeinate").args(["-i", "-w", &std::process::id().to_string()]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())).ok();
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
        self.update_keep_awake();
    }

    /// Stop the coordinator turn and close every worker process of a project, synchronously.
    fn halt_project(&mut self, slug: &str) {
        // A handoff summary in flight is cancelled: the thread stays on its old provider.
        self.cancel_handoffs(slug);
        let Some(p) = self.projects.get_mut(slug) else { return };
        if let Some(run) = p.coord.take() {
            if let Some(c) = run.cancel {
                c.cancel();
            }
            p.queue.push(run.q);
        }
        p.epoch += 1;
        // Say what will not be answered; thread reports are kept and flushed after a resume.
        let dropped: Vec<String> = p
            .queue
            .drain(..)
            .filter_map(|q| match q.event {
                Event::UserMessage { text, .. } | Event::Repair { original: text, .. } => Some(clip(&text, 80)),
                Event::ThreadReports { body } => {
                    p.pending_reports.push(body);
                    None
                }
                Event::CatchUp { body, away_secs } => {
                    p.pending_reports.push(body);
                    p.batch.catch_up = Some(away_secs);
                    None
                }
                _ => None,
            })
            .collect();
        p.reports_due = (!p.pending_reports.is_empty()).then(Instant::now);
        let lives: Vec<(String, Live)> = p.live.drain().collect();
        self.save_pending(slug);
        if !dropped.is_empty() && !self.stopping {
            self.note(slug, format!("Paused before the coordinator answered: {}. Send it again after resuming if you still need it.", dropped.iter().map(|d| format!("\"{d}\"")).collect::<Vec<_>>().join(", ")));
        }
        let mut joins = Vec::new();
        for (tid, mut live) in lives {
            let pgid = live.pgid;
            let had_session = live.session.is_some();
            if let Some(mut s) = live.session.take() {
                if live.in_turn {
                    let _ = s.interrupt();
                }
                joins.push(std::thread::spawn(move || s.close()));
            }
            self.unregister_child(pgid);
            self.expire_permissions(slug, &tid);
            if live.preparing && !had_session {
                // Still creating its worktree: nothing was dispatched, so the thread stays queued
                // with its prompt pending and starts when the project is active again.
                self.set_state(slug, &tid, &Ev::Enqueued);
            } else if live.in_turn || live.pending_turns > 0 {
                let why = if self.stopping { "Loom quit while this thread was working. Nothing was re-sent; send a message to continue from where it stopped." } else { "Stopped because the project was paused. Nothing will be re-sent on resume." };
                self.tr_push(slug, &tid, "system", why, |_| {});
                self.set_state(slug, &tid, &Ev::Halted(if self.stopping { "Interrupted when Loom quit".into() } else { "Paused".into() }));
                self.checkpoint(slug, &tid, "turn", if self.stopping { "Interrupted when Loom quit" } else { "Stopped: the project was paused" });
            }
        }
        for j in joins {
            let _ = j.join();
        }
    }

    // ---- project lifecycle ------------------------------------------------------------------

    pub(crate) fn pause(&mut self, slug: &str) {
        self.halt_project(slug);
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
    /// request and only when clean; dirty ones are left in place and listed in a recovery manifest.
    pub(crate) fn delete(&mut self, slug: &str, remove_worktrees: bool) {
        self.halt_project(slug);
        let archived = !self.projects.contains_key(slug);
        let dir = if archived { self.store.archive_dir().join(slug) } else { self.store.project_dir(slug) };
        let threads: Vec<ThreadMeta> = match self.projects.remove(slug) {
            Some(p) => p.threads.into_values().collect(),
            None => std::fs::read_dir(dir.join("threads")).map(|rd| rd.flatten().filter_map(|e| store::read_json(&e.path().join("thread.json")).ok()).collect()).unwrap_or_default(),
        };
        let repos: Vec<Repo> = store::read_json::<Project>(&dir.join("project.json")).map(|p| p.repos).unwrap_or_default();
        // Checkpoints are pruned with the project (the thread branches are kept, as before).
        self.prune_checkpoints(slug, &repos);
        let mut manifest = Vec::new();
        for t in threads.iter().filter(|t| t.branch.is_some() && t.imported.is_none()) {
            let wt = PathBuf::from(&t.cwd);
            if !wt.exists() {
                continue;
            }
            let repo = t.repo.as_deref().and_then(|r| repos.iter().find(|x| x.name == r));
            let dirty = crate::git::git(&wt, &["status", "--porcelain"]).map(|o| !o.stdout.trim().is_empty()).unwrap_or(true);
            let mut kept = true;
            if remove_worktrees && !dirty {
                if let Some(r) = repo {
                    // Never forced: git refuses if the worktree has changes.
                    kept = !crate::git::git(std::path::Path::new(&r.path), &["worktree", "remove", &t.cwd]).map(|o| o.ok).unwrap_or(false);
                }
            }
            manifest.push(serde_json::json!({"thread": t.id, "title": t.title, "branch": t.branch, "worktree": t.cwd, "worktree_kept": kept, "dirty": dirty, "repo": repo.map(|r| r.path.clone())}));
        }
        if !manifest.is_empty() {
            // The recovery manifest lives outside the project so it survives the delete.
            let path = self.store.home.join("deleted").join(format!("{slug}-{}.json", self.now()));
            let _ = store::write_json(&path, &serde_json::json!({"project": slug, "note": "Branches were kept. Worktrees marked worktree_kept=true are still on disk.", "threads": manifest}));
            self.toast(format!("Project deleted. Branches were kept; details in {}", path.display()));
        }
        if let Err(e) = std::fs::remove_dir_all(&dir) {
            self.toast(format!("Could not delete project files: {e}"));
        }
        self.emit(UiEvent::ProjectGone { slug: slug.to_owned() });
        self.emit_projects();
    }

    // ---- review and merge -------------------------------------------------------------------

    pub(crate) fn load_review(&mut self, slug: &str, tid: &str) {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        // An archived fan-out candidate has no worktree: its diff comes from its last checkpoint.
        if t.archived {
            return self.load_archived_review(slug, &t);
        }
        let facts = self.git_facts(slug, &t);
        if let Some(tm) = self.thread_mut(slug, tid) {
            tm.git = facts.clone();
        }
        // Landing by observation: merged outside the app counts.
        if facts.landed && matches!(t.state, ThreadState::ReadyForReview | ThreadState::Idle | ThreadState::Failed | ThreadState::Stopped | ThreadState::Landing) {
            self.set_state(slug, tid, &Ev::Landed);
        } else {
            self.save_thread(slug, tid);
            self.emit_threads(slug);
        }
        let repo = t.repo.as_deref().and_then(|r| self.projects.get(slug).and_then(|p| p.meta.repo(r))).cloned();
        let (diff, blocker, merge_cmd) = match (&repo, &t.base_oid, &t.branch, &t.base) {
            (Some(r), Some(oid), Some(branch), Some(base)) => {
                let rp = std::path::Path::new(&r.path);
                (crate::git::diff(std::path::Path::new(&t.cwd), oid).unwrap_or_else(|e| format!("Could not compute the diff: {e}")), crate::git::merge_blocker(rp, base).or_else(|| facts.dirty.then(|| "The thread has uncommitted changes; ask it to commit first.".to_owned())), crate::git::merge_command(rp, base, branch))
            }
            _ => (String::new(), Some("This thread has no branch to review.".to_owned()), String::new()),
        };
        self.emit(UiEvent::Review { slug: slug.to_owned(), tid: tid.to_owned(), diff, blocker, merge_cmd });
        self.emit_comments(slug, tid);
        // Opening Review also re-reads the thread's pull request, when it has one.
        self.refresh_pr(slug, tid);
    }

    /// The user pressed Merge. Runs off the hub thread; never pushes, never forces.
    /// Every merge goes through here: unchecked blocking todos refuse it, named (Q4).
    pub(crate) fn merge(&mut self, slug: &str, tid: &str) {
        if let Some(why) = self.fanout_merge_refusal(slug, tid) {
            self.toast(why);
            return;
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        if let Some(refusal) = self.todo_refusal(slug) {
            self.toast(refusal);
            self.emit_todos(slug);
            return;
        }
        let Some(repo) = t.repo.as_deref().and_then(|r| self.projects.get(slug).and_then(|p| p.meta.repo(r))).cloned() else { return };
        let (Some(branch), Some(base)) = (t.branch.clone(), t.base.clone()) else { return };
        if self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.in_turn) {
            self.toast("The thread is still working. Stop it or wait before merging.");
            return;
        }
        if self.git_facts(slug, &t).dirty {
            self.toast("The thread has uncommitted changes; ask it to commit first.");
            return;
        }
        self.set_state(slug, tid, &Ev::MergeStarted);
        let tx = self.tx.clone();
        let (s, th) = (slug.to_owned(), tid.to_owned());
        std::thread::spawn(move || {
            let result = crate::git::merge(std::path::Path::new(&repo.path), &base, &branch).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::Merged { slug: s, tid: th, result });
        });
    }

    pub(crate) fn on_merged(&mut self, slug: &str, tid: &str, result: Result<MergeOutcome, String>) {
        let merged = matches!(result, Ok(MergeOutcome::Merged));
        match result {
            Ok(MergeOutcome::Merged) => {
                self.tr_push(slug, tid, "system", "Merged into the base branch locally. Nothing was pushed.", |_| {});
                self.set_state(slug, tid, &Ev::MergeDone);
            }
            Ok(MergeOutcome::Conflict(paths)) => {
                let list = paths.join(", ");
                self.tr_push(slug, tid, "system", format!("The merge hit conflicts in {list} and was aborted. The base branch is unchanged."), |_| {});
                self.set_state(slug, tid, &Ev::MergeConflict(clip(&list, 160)));
            }
            Err(e) => {
                self.toast(format!("Merge not started: {e}"));
                // Back to review; nothing changed.
                self.set_state(slug, tid, &Ev::TurnCompleted { status: crate::report::ReportStatus::Done, question: None, has_changes: true });
            }
        }
        self.load_review(slug, tid);
        // A fan-out's winner: the others are archived now; anything but a merge archives nothing.
        self.fanout_after_merge(slug, tid, merged);
    }

    // ---- schedules --------------------------------------------------------------------------

    pub(crate) fn add_schedule(&mut self, slug: &str, title: &str, prompt: &str, cron: &str) {
        let now = self.now();
        let parsed = match Cron::parse(cron) {
            Ok(c) => c,
            Err(e) => {
                self.note(slug, format!("A schedule was not added: {e}"));
                return;
            }
        };
        if title.trim().is_empty() || prompt.trim().is_empty() {
            self.note(slug, "A schedule was not added: it needs a title and a prompt.");
            return;
        }
        let mut all = self.store.schedules(slug);
        let id = format!("s-{:03}", all.iter().filter_map(|s| s.id.strip_prefix("s-").and_then(|n| n.parse::<u32>().ok())).max().unwrap_or(0) + 1);
        all.push(Schedule { id, title: title.trim().to_owned(), prompt: prompt.trim().to_owned(), cron: cron.trim().to_owned(), enabled: true, last_run: None, next_run: parsed.next_after(now) });
        let _ = self.store.save_schedules(slug, &all);
        self.emit(UiEvent::Schedules { slug: slug.to_owned(), items: all });
    }

    pub(crate) fn edit_schedules(&mut self, slug: &str, f: impl FnOnce(&mut Vec<Schedule>)) {
        let now = self.now();
        let mut all = self.store.schedules(slug);
        f(&mut all);
        for s in all.iter_mut().filter(|s| s.enabled && s.next_run.is_none_or(|n| n <= now)) {
            s.next_run = Cron::parse(&s.cron).ok().and_then(|c| c.next_after(now));
        }
        let _ = self.store.save_schedules(slug, &all);
        self.emit(UiEvent::Schedules { slug: slug.to_owned(), items: all });
    }

    fn run_schedules(&mut self, slug: &str, now: i64) {
        // Schedules are skipped entirely while a project is paused.
        if self.projects.get(slug).is_none_or(|p| p.meta.status != ProjectStatus::Active) {
            return;
        }
        let all = self.store.schedules(slug);
        let due: Vec<String> = all.iter().filter(|s| s.enabled && s.next_run.is_some_and(|n| n <= now)).map(|s| s.id.clone()).collect();
        for id in due {
            self.fire_schedule(slug, &id);
        }
    }

    /// Nothing in flight or about to start (see [`UiEvent::Idle`]).
    pub(crate) fn is_idle(&self) -> bool {
        // A paused project runs nothing; its kept reports wait for a resume.
        self.projects.values().all(|p| {
            p.meta.status != ProjectStatus::Active
                || (p.coord.is_none()
                && p.queue.is_empty()
                && p.reports_due.is_none()
                && p.pending_reports.is_empty()
                && !p.curating
                && p.handoffs.is_empty()
                && p.live.values().all(|l| !l.preparing)
                && p.threads.values().all(|t| !matches!(t.state, ThreadState::Queued | ThreadState::Working | ThreadState::Landing)))
        })
    }

    pub(crate) fn set_background(&mut self, on: bool) {
        match crate::background::set_enabled(&self.store, on, None) {
            Ok(msg) => {
                self.cfg.background_schedules = on;
                self.toast(msg);
            }
            Err(e) => self.toast(format!("Background schedules were not {}: {e:#}", if on { "turned on" } else { "turned off" })),
        }
        self.emit(UiEvent::Background(self.cfg.background_schedules));
    }

    /// One tick = one routed event, however many windows were missed (never a backlog).
    pub(crate) fn fire_schedule(&mut self, slug: &str, id: &str) {
        let now = self.now();
        let mut all = self.store.schedules(slug);
        let Some(s) = all.iter_mut().find(|s| s.id == id) else { return };
        s.last_run = Some(now);
        s.next_run = Cron::parse(&s.cron).ok().and_then(|c| c.next_after(now));
        let (title, prompt) = (s.title.clone(), s.prompt.clone());
        let _ = self.store.save_schedules(slug, &all);
        self.emit(UiEvent::Schedules { slug: slug.to_owned(), items: all });
        if self.projects.get(slug).is_some_and(|p| p.meta.status == ProjectStatus::Active) {
            self.note(slug, format!("Scheduled task \"{title}\" fired."));
            self.enqueue(slug, Event::ScheduleFired { title, prompt }, Some(format!("s-{id}-{now}")), 0, 0);
        }
    }
}

/// The curator's instructions: merge, dedupe and shorten, never invent.
const CURATE_SYSTEM: &str = r#"You tidy a project's memory files. You are given every topic file. Merge duplicates, drop entries that are obsolete or contradicted by a newer entry, tighten wording, and keep each entry as a `## Title` section followed by a line `<!-- loom: kind=<decision|requirement|pitfall|preference|reference>; hook=<one-line summary> -->` and then its content. Never invent facts and never drop a still-valid decision, requirement or user preference. Reply with one JSON object: {"files": [{"file": "decisions.md", "content": "<the whole new file>"}]} containing only the files you changed."#;

const CURATE_SCHEMA: &str = r#"{"type":"object","properties":{"files":{"type":"array","items":{"type":"object","properties":{"file":{"type":"string"},"content":{"type":"string"}},"required":["file","content"]}}},"required":["files"]}"#;

impl Hub {
    /// Past the index budget, tidy memory with one model call (at most once an hour per project).
    /// Every file it rewrites is snapshotted first, so the change can be undone in Settings > Memory.
    pub(crate) fn maybe_curate(&mut self, slug: &str) {
        let now = self.now();
        let mem = self.memory(slug);
        let Some(p) = self.projects.get_mut(slug) else { return };
        if !p.meta.memory_enabled || p.curating || now - p.last_curated < 3600 || p.meta.status != ProjectStatus::Active || !mem.over_budget() {
            return;
        }
        let choice = p.meta.coordinator.clone();
        let Some(provider) = self.providers.get(&choice.provider).cloned() else { return };
        // Needs structured output; a provider without it keeps the files as they are.
        if !provider.caps().structured_output {
            return;
        }
        p.curating = true;
        p.last_curated = now;
        let dir = self.store.project_dir(slug).join("coordinator");
        let system_file = dir.join("curate.md");
        let _ = store::write_atomic(&system_file, CURATE_SYSTEM.as_bytes());
        let mut prompt = String::from("These are the project's memory files.\n\n");
        for f in mem.files() {
            prompt.push_str(&format!("<file name=\"{f}\">\n{}\n</file>\n", mem.read(&f)));
        }
        prompt.push_str("\n<event type=\"curate_memory\">\nThe index is over its budget. Tidy the files.\n</event>\n");
        let spec = loom_engine::Oneshot {
            cwd: self.store.project_dir(slug),
            prompt,
            system_prompt_file: Some(system_file),
            json_schema: Some(CURATE_SCHEMA.to_owned()),
            model: choice.model,
            effort: choice.effort,
            tools: Vec::new(),
            env: vec![("LOOM_ROLE".into(), "curator".into()), ("LOOM_PROJECT".into(), slug.to_owned())],
            max_budget_usd: self.cfg.max_budget_usd,
            timeout_secs: self.cfg.coordinator_timeout_secs,
        };
        let tx = self.tx.clone();
        let slug = slug.to_owned();
        std::thread::spawn(move || {
            let result = provider.oneshot(&spec, &mut |_| {}, &mut |_| {}).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::Curated { slug, result });
        });
    }

    pub(crate) fn on_curated(&mut self, slug: &str, result: Result<TurnEnd, String>) {
        let now = self.now();
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.curating = false;
        let (provider, model) = (p.meta.coordinator.provider.clone(), p.meta.coordinator.model.clone());
        let Ok(end) = result else { return };
        let row = crate::usage::row(now, "coordinator", None, &provider, &model, &end.usage, end.usage.cost_total_usd);
        let _ = self.store.append_usage(slug, &row);
        if end.reason != loom_engine::EndReason::Completed {
            return;
        }
        let Some(files) = end.structured.as_ref().and_then(|v| v["files"].as_array()).cloned() else { return };
        let mem = self.memory(slug);
        let known = mem.files();
        let mut changed = 0;
        for f in files.iter().take(12) {
            let (Some(name), Some(content)) = (f["file"].as_str(), f["content"].as_str()) else { continue };
            let name = crate::memory::safe_file(Some(name), None);
            // Only existing topic files are rewritten, and never to nothing.
            if !known.contains(&name) || content.trim().is_empty() || content == mem.read(&name) {
                continue;
            }
            if mem.write_file(&name, content, now).is_ok() {
                changed += 1;
            }
        }
        if changed > 0 {
            self.emit_memory(slug);
            self.toast(format!("Memory was tidied ({changed} file{}). Undo it in Settings > Memory.", if changed == 1 { "" } else { "s" }));
        }
        self.emit_usage(slug);
    }
}
