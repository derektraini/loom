//! Fan-out compare (Q2): one prompt, several attempts, pick the winner.
//!
//! Rules this file keeps:
//! - persist first: the group is in `fanouts.json` before any member exists, and a pick is
//!   recorded (`picked`) before anything is archived;
//! - every attempt starts from **one commit** of the base branch, pinned when the group is created
//!   (`ThreadMeta.base_oid` is set before preparation, and preparation never re-resolves it);
//! - the ceiling exception is exactly `crate::fanout::may_start`: members of an active group may
//!   start while fewer than 4 workers run in total; everything else still needs fewer than 2;
//! - the user's main checkout is never written, except by the existing guarded merge (`Hub::merge`)
//!   for the winner; a merge that does not happen (refused, blocked, conflicting) archives nothing;
//! - archiving a loser is lossless: a final checkpoint first, verified equal to the worktree file
//!   for file, and only then the worktree is removed. Branches and checkpoint refs are never
//!   deleted. If the checkpoint cannot be taken or does not match, the worktree is kept and the
//!   thread says so. Reopening recreates the worktree on its branch and restores those files;
//! - a fan-out never starts unasked: the coordinator can only propose one as a card.

use super::*;
use crate::checkpoint::Snapshots;
use crate::fanout::Candidate;
use crate::thread_fsm::Ev;
use std::path::Path;

impl Hub {
    // ---- lookups ----------------------------------------------------------------------------

    /// Is this thread a member of a fan-out group that is still active (the ceiling exception)?
    pub(crate) fn fanout_member_active(&self, slug: &str, tid: &str) -> bool {
        let Some(p) = self.projects.get(slug) else { return false };
        let Some(g) = p.threads.get(tid).filter(|t| !t.archived).and_then(|t| t.fanout.as_deref()) else { return false };
        p.fanouts.iter().any(|f| f.id == g && f.is_active())
    }

    fn group(&self, slug: &str, gid: &str) -> Option<FanoutGroup> {
        self.projects.get(slug)?.fanouts.iter().find(|g| g.id == gid).cloned()
    }

    fn group_of(&self, slug: &str, tid: &str) -> Option<FanoutGroup> {
        let gid = self.projects.get(slug)?.threads.get(tid)?.fanout.clone()?;
        self.group(slug, &gid)
    }

    fn edit_group(&mut self, slug: &str, gid: &str, f: impl FnOnce(&mut FanoutGroup)) {
        let now = self.now();
        let Some(p) = self.projects.get_mut(slug) else { return };
        let Some(g) = p.fanouts.iter_mut().find(|g| g.id == gid) else { return };
        f(g);
        g.updated = now;
        if let Err(e) = self.store.save_fanouts(slug, &p.fanouts) {
            self.toast(format!("Could not save the fan-out: {e}"));
        }
    }

    /// A loser of a picked group that is waiting for its turn to stop before it is archived.
    pub(crate) fn fanout_pending_archive(&self, slug: &str, tid: &str) -> bool {
        self.group_of(slug, tid).is_some_and(|g| g.status == "picked" && g.winner.as_deref() != Some(tid) && g.notes.get(tid).is_some_and(|n| n == PENDING))
    }

    /// Repositories whose main checkout has uncommitted changes (the dialog says they are not
    /// part of a fan-out). Read by the hub; the UI never touches project files.
    fn dirty_repos(&self, slug: &str) -> Vec<String> {
        let Some(p) = self.projects.get(slug) else { return Vec::new() };
        p.meta.repos.iter().filter(|r| crate::git::git(Path::new(&r.path), &["status", "--porcelain"]).is_ok_and(|o| o.ok && !o.stdout.trim().is_empty())).map(|r| r.name.clone()).collect()
    }

    pub(crate) fn emit_fanouts(&self, slug: &str) {
        if let Some(p) = self.projects.get(slug) {
            self.emit(UiEvent::Fanouts { slug: slug.to_owned(), groups: p.fanouts.clone(), dirty: self.dirty_repos(slug), running: self.workers_running() });
        }
    }

    // ---- starting ---------------------------------------------------------------------------

    /// Why a fan-out cannot start, in words (`None` = it can). `repo` is resolved on success.
    fn fanout_refusal(&self, slug: &str, prompt: &str, count: u8, repo: Option<&str>) -> Result<Repo, String> {
        let p = self.projects.get(slug).ok_or("This project is not available.")?;
        if !(FANOUT_MIN..=FANOUT_MAX).contains(&count) {
            return Err(format!("A fan-out runs {FANOUT_MIN} to {FANOUT_MAX} attempts; {count} was asked for."));
        }
        if prompt.trim().is_empty() {
            return Err("A fan-out needs a prompt.".into());
        }
        if let Some(g) = p.fanouts.iter().find(|g| g.is_active()) {
            return Err(format!("\"{}\" is still running as a fan-out in this project. Pick its winner or close it first.", clip(&g.title, 60)));
        }
        if p.meta.repos.is_empty() {
            return Err("A fan-out needs a repository, so each attempt gets its own worktree, and this project has none. Add one in Settings.".into());
        }
        let r = match repo.map(str::trim).filter(|r| !r.is_empty()) {
            Some(name) => p.meta.repo(name).cloned().ok_or_else(|| format!("`{name}` is not one of this project's repositories."))?,
            None if p.meta.repos.len() == 1 => p.meta.repos[0].clone(),
            None => return Err("This project has several repositories: choose the one the attempts work in.".into()),
        };
        if !r.use_worktree {
            return Err(format!("`{}` runs threads directly in the repository (worktrees are off), and each attempt needs a worktree of its own. Turn worktrees on for it in Settings.", r.name));
        }
        let day = self.now().div_euclid(86_400);
        let used = if p.meta.fuse_day == day { p.meta.fuse_count } else { 0 };
        if used + count as u32 > DAILY_THREAD_FUSE {
            return Err(format!("This project can start only {} more thread(s) today.", DAILY_THREAD_FUSE.saturating_sub(used)));
        }
        Ok(r)
    }

    /// Start `count` attempts at one prompt, each its own code thread and worktree, all from one
    /// pinned commit of the repository's base branch. `entry`: the suggestion card it came from.
    pub(crate) fn fan_out(&mut self, slug: &str, title: &str, prompt: &str, count: u8, repo: Option<&str>, entry: Option<u64>) {
        if !self.accepting(slug) {
            return;
        }
        let r = match self.fanout_refusal(slug, prompt, count, repo) {
            Ok(r) => r,
            Err(why) => {
                self.toast(format!("Not fanned out. {why}"));
                return;
            }
        };
        let repo_path = PathBuf::from(&r.path);
        let base = match Some(r.base.clone()).filter(|b| !b.is_empty()).map(Ok).unwrap_or_else(|| crate::git::current_branch(&repo_path)) {
            Ok(b) => b,
            Err(e) => {
                self.toast(format!("Not fanned out. {e}"));
                return;
            }
        };
        // The one checkpoint of the project's working state every attempt starts from: the base
        // branch's commit, now. Uncommitted changes in the main checkout are not part of it.
        let base_oid = match crate::git::resolve_oid(&repo_path, &base) {
            Ok(o) => o,
            Err(e) => {
                self.toast(format!("Not fanned out. {e}"));
                return;
            }
        };
        let now = self.now();
        let title = if title.trim().is_empty() { crate::fanout::title_from(prompt) } else { clip(title.trim(), 60) };
        let Some(p) = self.projects.get_mut(slug) else { return };
        let gid = format!("f-{:03}", p.fanouts.iter().filter_map(|g| g.id.strip_prefix("f-").and_then(|n| n.parse::<u32>().ok())).max().unwrap_or(0) + 1);
        // 1. Persist first: the group, before any member exists.
        p.fanouts.push(FanoutGroup { id: gid.clone(), title: title.clone(), prompt: prompt.trim().to_owned(), repo: r.name.clone(), base: base.clone(), base_oid: base_oid.clone(), count, members: Vec::new(), status: "active".into(), winner: None, created: now, updated: now, ended: None, notes: BTreeMap::new(), reopened: Vec::new() });
        if let Err(e) = self.store.save_fanouts(slug, &p.fanouts) {
            p.fanouts.retain(|g| g.id != gid);
            self.toast(format!("Not fanned out: the group could not be saved ({e})."));
            return;
        }
        // 2. The members, each pinned to the group's commit before anything prepares it.
        let mut members = Vec::new();
        for i in 1..=count {
            let Some(tid) = self.create_thread(slug, &format!("{title} ({i} of {count})"), prompt, Some(&r.name), Some(&base), Some("code"), None, None, None, "fanout", false) else { break };
            if let Some(t) = self.thread_mut(slug, &tid) {
                t.fanout = Some(gid.clone());
                t.base_oid = Some(base_oid.clone());
                t.base = Some(base.clone());
            }
            self.save_thread(slug, &tid);
            members.push(tid.clone());
            self.edit_group(slug, &gid, |g| g.members.push(tid));
        }
        if members.len() < count as usize {
            let n = members.len() as u8;
            self.edit_group(slug, &gid, |g| g.count = n);
        }
        let items: Vec<Suggestion> = members.iter().enumerate().map(|(i, tid)| Suggestion { title: format!("Attempt {}", i + 1), prompt: String::new(), started: Some(tid.clone()), ..Suggestion::default() }).collect();
        let g2 = gid.clone();
        self.conv_push(slug, "fanout_card", title.clone(), |e| {
            e.thread = Some(g2);
            e.items = items;
            e.status = "active".into();
        });
        if let Some(n) = entry {
            let g3 = gid.clone();
            self.conv_update(slug, n, |e| {
                if e.status == "open" {
                    e.status = "started".into();
                    if let Some(s) = e.items.first_mut() {
                        s.started = Some(g3);
                    }
                }
            });
        }
        self.emit_threads(slug);
        self.start_queued();
        self.emit_fanouts(slug);
    }

    // ---- compare ----------------------------------------------------------------------------

    /// Every candidate of a group with what it actually did, computed from git and its record.
    pub(crate) fn candidates(&mut self, slug: &str, gid: &str) -> Vec<Candidate> {
        let now = self.now();
        let Some(g) = self.group(slug, gid) else { return Vec::new() };
        let repo = self.projects.get(slug).and_then(|p| p.meta.repo(&g.repo)).cloned();
        let usage = self.store.usage(slug);
        let blocker = repo.as_ref().and_then(|r| crate::git::merge_blocker(Path::new(&r.path), &g.base));
        let mut out = Vec::new();
        for (i, tid) in g.members.iter().enumerate() {
            let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { continue };
            let live = self.projects.get(slug).and_then(|p| p.live.get(tid));
            let running = live.is_some_and(|l| l.in_turn && l.turn_started > 0).then(|| now - live.map_or(now, |l| l.turn_started)).unwrap_or(0).max(0);
            let wt = Path::new(&t.cwd);
            let on_disk = t.prepared && wt.join(".git").exists();
            let (diff, from_checkpoint, facts) = if on_disk {
                (crate::git::diff(wt, &g.base_oid).unwrap_or_default(), false, self.git_facts(slug, &t))
            } else {
                // No worktree (archived, or never started): the last checkpoint is the record.
                let snap = self.checkpoints(slug, tid).iter().rev().find_map(|c| c.oid.clone());
                let diff = match (&repo, &snap) {
                    (Some(r), Some(s)) => crate::git::diff_commits(Path::new(&r.path), &g.base_oid, s).unwrap_or_default(),
                    _ => String::new(),
                };
                (diff, snap.is_some(), t.git.clone())
            };
            let (additions, deletions, files) = crate::fanout::diff_stat(&diff);
            let file_lines = crate::fanout::diff_file_lines(&diff);
            let costs: Vec<f64> = usage.iter().filter(|r| r.thread.as_deref() == Some(tid.as_str())).filter_map(|r| r.cost_usd).collect();
            let winner = g.winner.as_deref() == Some(tid.as_str());
            let pick_block = if !g.is_active() {
                Some(if winner { "This attempt was picked and merged.".to_owned() } else { "This fan-out is over.".to_owned() })
            } else if t.archived {
                Some("Archived.".to_owned())
            } else if matches!(t.state, ThreadState::Working | ThreadState::Landing | ThreadState::Queued) {
                Some(crate::fanout::STILL_WORKING.to_owned())
            } else if facts.ahead == 0 {
                Some("It has no commits to merge.".to_owned())
            } else {
                None
            };
            let merge_note = if facts.dirty && !t.archived { Some("It has uncommitted changes, so the merge will refuse until it commits them.".to_owned()) } else { blocker.clone().map(|b| format!("{b} The merge will refuse until that changes.")) };
            // Unchecked blocking todos hold every merge of the project, a pick included (Q4).
            let merge_note = merge_note.or_else(|| self.todo_refusal(slug).map(|r| r.replacen("Merge refused: ", "A pick would be refused: ", 1)));
            out.push(Candidate {
                tid: tid.clone(),
                title: t.title.clone(),
                index: i + 1,
                state: t.state,
                reason: t.reason.clone(),
                additions,
                deletions,
                files,
                summary: t.last_report.clone(),
                elapsed_secs: t.work_secs + running,
                cost_usd: (!costs.is_empty()).then(|| costs.iter().sum()),
                branch: t.branch.clone().unwrap_or_default(),
                ahead: facts.ahead,
                dirty: facts.dirty,
                archived: t.archived,
                from_checkpoint,
                note: g.notes.get(tid).filter(|n| n.as_str() != PENDING).cloned().unwrap_or_default(),
                winner,
                pick_block,
                merge_note: if g.is_active() { merge_note } else { None },
                file_lines,
            });
        }
        out
    }

    /// A usage row was recorded for a thread: if it is a fan-out attempt, its compare card's
    /// cost has changed.
    pub(crate) fn fanout_usage_recorded(&mut self, slug: &str, tid: &str) {
        if let Some(g) = self.group_of(slug, tid) {
            self.emit_compare(slug, &g.id);
        }
    }

    pub(crate) fn emit_compare(&mut self, slug: &str, gid: &str) {
        let candidates = self.candidates(slug, gid);
        self.emit(UiEvent::Compare { slug: slug.to_owned(), group: gid.to_owned(), candidates });
    }

    /// A member's turn ended (or it was archived or reopened): refresh what the compare view shows,
    /// and archive a loser that was waiting for its turn to stop.
    pub(crate) fn fanout_member_changed(&mut self, slug: &str, tid: &str) {
        let Some(g) = self.group_of(slug, tid) else { return };
        let idle = self.projects.get(slug).and_then(|p| p.live.get(tid)).is_none_or(|l| !l.holds_slot());
        if idle && self.fanout_pending_archive(slug, tid) {
            let note = self.archive_candidate(slug, tid);
            self.edit_group(slug, &g.id, |g| {
                g.notes.insert(tid.to_owned(), note);
            });
            self.emit_fanouts(slug);
        }
        self.emit_compare(slug, &g.id);
    }

    // ---- picking a winner -------------------------------------------------------------------

    /// The user picked a winner: the existing guarded merge runs for it. The others are archived
    /// only once that merge reports `Merged` (`fanout_after_merge`).
    pub(crate) fn pick_winner(&mut self, slug: &str, gid: &str, tid: &str) {
        if !self.accepting(slug) {
            return;
        }
        let Some(g) = self.group(slug, gid) else {
            self.toast("That fan-out no longer exists.");
            return;
        };
        if !g.members.iter().any(|m| m == tid) {
            self.toast("That thread is not an attempt of this fan-out.");
            return;
        }
        if let Some(why) = self.candidates(slug, gid).into_iter().find(|c| c.tid == tid).and_then(|c| c.pick_block) {
            self.toast(format!("Not picked. {why} Nothing was archived."));
            return;
        }
        self.merge(slug, tid);
        // `merge` either started (the thread is landing) or said why it did not, in a toast.
        let started = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.state == ThreadState::Landing);
        if !started {
            self.toast("The winner was not merged, so nothing was archived. The fan-out is still open.");
        }
        self.emit_compare(slug, gid);
    }

    /// Why a merge of this thread must not run (`Hub::merge` asks first): an archived candidate.
    pub(crate) fn fanout_merge_refusal(&self, slug: &str, tid: &str) -> Option<String> {
        let t = self.projects.get(slug)?.threads.get(tid)?;
        t.archived.then(|| "This candidate is archived. Reopen it before merging.".to_owned())
    }

    /// A merge finished. A merged member of an active group is its winner: record the pick, then
    /// archive the others. Anything else leaves the group exactly as it was.
    pub(crate) fn fanout_after_merge(&mut self, slug: &str, tid: &str, merged: bool) {
        let Some(g) = self.group_of(slug, tid).filter(|g| g.is_active()) else { return };
        if merged {
            self.finish_pick(slug, &g.id, tid, false);
        } else {
            let title = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| t.title.clone()).unwrap_or_default();
            self.toast(format!("\"{title}\" was not merged, so nothing was archived. The fan-out is still open."));
            self.emit_compare(slug, &g.id);
        }
    }

    /// Record the winner (disk first), then archive every other attempt.
    fn finish_pick(&mut self, slug: &str, gid: &str, winner: &str, recovered: bool) {
        let now = self.now();
        let Some(g) = self.group(slug, gid) else { return };
        let losers: Vec<String> = g.members.iter().filter(|m| *m != winner).cloned().collect();
        // Working losers are stopped and archived when their turn ends.
        let busy: Vec<String> = losers.iter().filter(|m| self.projects.get(slug).and_then(|p| p.live.get(*m)).is_some_and(|l| l.holds_slot())).cloned().collect();
        let w = winner.to_owned();
        self.edit_group(slug, gid, |g| {
            g.status = "picked".into();
            g.winner = Some(w);
            g.ended = Some(now);
            for b in &busy {
                g.notes.insert(b.clone(), PENDING.into());
            }
        });
        if self.projects.get(slug).and_then(|p| p.threads.get(winner)).is_some_and(|t| t.state != ThreadState::Resolved) {
            self.set_state(slug, winner, &Ev::Landed);
        }
        for m in &losers {
            if busy.contains(m) {
                self.stop_thread(slug, m);
                continue;
            }
            if self.projects.get(slug).and_then(|p| p.threads.get(m)).is_some_and(|t| t.archived) {
                continue;
            }
            let note = self.archive_candidate(slug, m);
            self.edit_group(slug, gid, |g| {
                g.notes.insert(m.clone(), note);
            });
        }
        let index = g.members.iter().position(|m| m == winner).map_or(0, |i| i + 1);
        let base = g.base.clone();
        let cards: Vec<u64> = self.projects.get(slug).map(|p| p.conv.iter().filter(|e| e.kind == "fanout_card" && e.thread.as_deref() == Some(gid)).map(|e| e.n).collect()).unwrap_or_default();
        for c in cards {
            self.conv_update(slug, c, |e| e.status = "picked".into());
        }
        let how = if recovered { "It was found merged when Loom started again, so the pick was finished now." } else { "" };
        self.note(slug, format!("Picked attempt {index} of \"{}\": merged into {base} locally, nothing pushed. The other attempts were archived: worktrees removed, branches, transcripts and checkpoints kept. {how}", g.title).trim_end().to_owned());
        self.emit_threads(slug);
        self.emit_fanouts(slug);
        self.emit_compare(slug, gid);
        self.start_queued();
    }

    /// End a fan-out without a winner: the attempts stay ordinary threads (worktrees kept) and the
    /// ceiling is 2 again.
    pub(crate) fn close_fanout(&mut self, slug: &str, gid: &str) {
        let now = self.now();
        let Some(g) = self.group(slug, gid).filter(|g| g.is_active()) else { return };
        self.edit_group(slug, gid, |g| {
            g.status = "closed".into();
            g.ended = Some(now);
        });
        let cards: Vec<u64> = self.projects.get(slug).map(|p| p.conv.iter().filter(|e| e.kind == "fanout_card" && e.thread.as_deref() == Some(gid)).map(|e| e.n).collect()).unwrap_or_default();
        for c in cards {
            self.conv_update(slug, c, |e| e.status = "closed".into());
        }
        self.note(slug, format!("Closed the fan-out \"{}\" without a winner. Its attempts are ordinary threads now, with their worktrees.", g.title));
        self.emit_fanouts(slug);
        self.emit_compare(slug, gid);
    }

    // ---- archive and reopen -----------------------------------------------------------------

    /// Archive a loser: final checkpoint, verified equal to the worktree, then the worktree is
    /// removed. The branch, transcript, checkpoints and comments stay. Returns what happened.
    pub(crate) fn archive_candidate(&mut self, slug: &str, tid: &str) -> String {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return String::new() };
        if self.projects.get(slug).and_then(|p| p.live.get(tid)).is_some_and(|l| l.holds_slot()) {
            return PENDING.into();
        }
        // The idle process belongs to a thread that is being put away.
        self.close_session(slug, tid);
        // Messages that never left Loom are not sent now.
        let unsent: Vec<u64> = self.rt(slug, tid).map(|rt| rt.outbox.drain(..).chain(rt.held.drain(..)).map(|(n, _)| n).collect()).unwrap_or_default();
        for n in &unsent {
            self.tr_update(slug, tid, |i| i.n == *n, |i| i.status = "removed".into());
        }
        let repo = t.repo.as_deref().and_then(|r| self.projects.get(slug).and_then(|p| p.meta.repo(r))).cloned();
        let branch = t.branch.clone().unwrap_or_default();
        let wt = PathBuf::from(&t.cwd);
        let mut removed = false;
        let note = if !wt.join(".git").exists() {
            if t.prepared { "Its worktree was already gone.".to_owned() } else { "It never started, so there was no worktree to remove.".to_owned() }
        } else {
            let ignored = crate::git::ignored_files(&wt);
            match self.checkpoint(slug, tid, "archive", "Archived: another attempt was picked").and_then(|c| c.oid) {
                None => "The worktree was kept: its final checkpoint could not be taken.".to_owned(),
                Some(oid) => match self.snapshots(slug, &t).map_err(|e| anyhow::anyhow!(e)).and_then(|s| s.changed_since(&oid)) {
                    Err(e) => format!("The worktree was kept: it could not be compared with its final checkpoint ({}).", clip(&format!("{e:#}"), 160)),
                    Ok(changed) if !changed.is_empty() => format!("The worktree was kept: {} changed while it was being archived.", clip(&changed.join(", "), 120)),
                    Ok(_) => match repo.as_ref().map(|r| crate::git::worktree_remove_archived(Path::new(&r.path), &wt)) {
                        Some(Ok(())) => {
                            removed = true;
                            let kept = self.checkpoints(slug, tid).iter().filter(|c| c.oid.is_some()).count();
                            let mut s = format!("Worktree removed; branch {branch} and {kept} checkpoint{} kept.", if kept == 1 { "" } else { "s" });
                            if !ignored.is_empty() {
                                s.push_str(&format!(" Ignored files were not kept ({}).", clip(&ignored.join(", "), 120)));
                            }
                            s
                        }
                        Some(Err(e)) => format!("The worktree was kept: git could not remove it ({}).", clip(&format!("{e:#}"), 160)),
                        None => "The worktree was kept: its repository is no longer part of the project.".to_owned(),
                    },
                },
            }
        };
        if let Some(tm) = self.thread_mut(slug, tid) {
            tm.archived = true;
            if removed {
                tm.prepared = false;
            }
        }
        self.save_thread(slug, tid);
        self.set_state(slug, tid, &Ev::Resolve("Archived: another attempt was picked".into()));
        self.tr_push(slug, tid, "system", format!("Archived: another attempt of this fan-out was picked. {note} Reopen this thread to continue it."), |_| {});
        note
    }

    /// Reopen: an archived candidate gets its worktree back on its branch with the files of its
    /// last checkpoint (uncommitted and untracked ones included) and is an ordinary thread again.
    /// Any other thread is simply reopened.
    pub(crate) fn reopen_thread(&mut self, slug: &str, tid: &str) {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        if !t.archived {
            self.set_state(slug, tid, &Ev::Reopen);
            return;
        }
        let wt = PathBuf::from(&t.cwd);
        let snap = self.checkpoints(slug, tid).iter().rev().find_map(|c| c.oid.clone());
        let mut said = "It is an ordinary thread again.".to_owned();
        if !wt.exists() && snap.is_some() {
            let Some(repo) = t.repo.as_deref().and_then(|r| self.projects.get(slug).and_then(|p| p.meta.repo(r))).cloned() else {
                self.toast("Not reopened: its repository is no longer part of the project.");
                return;
            };
            let branch = t.branch.clone().unwrap_or_default();
            if let Err(e) = crate::git::worktree_add_existing(Path::new(&repo.path), &branch, &wt) {
                self.toast(format!("Not reopened: {}", clip(&format!("{e:#}"), 200)));
                return;
            }
            let oid = snap.unwrap();
            let s = Snapshots::for_worktree(&wt);
            match s.restore(&oid).and_then(|_| s.changed_since(&oid)) {
                Ok(changed) if changed.is_empty() => {
                    said = format!("Its worktree was recreated on {branch} with the files of its last checkpoint, uncommitted and untracked ones included. It is an ordinary thread again.");
                }
                Ok(changed) => said = format!("Its worktree was recreated on {branch}, but {} differ from its last checkpoint, which still holds them.", clip(&changed.join(", "), 120)),
                Err(e) => said = format!("Its worktree was recreated on {branch}, but the files could not be restored from its last checkpoint ({}); the checkpoint still holds them.", clip(&format!("{e:#}"), 160)),
            }
            let tree = s.tree_of(&oid).ok();
            if let Some(tm) = self.thread_mut(slug, tid) {
                tm.prepared = true;
                tm.checkpoint_tree = tree;
            }
        } else if wt.join(".git").exists() {
            said = "Its worktree had been kept. It is an ordinary thread again.".into();
        }
        if let Some(tm) = self.thread_mut(slug, tid) {
            tm.archived = false;
        }
        self.save_thread(slug, tid);
        self.set_state(slug, tid, &Ev::Reopen);
        self.tr_push(slug, tid, "system", format!("Reopened. {said}"), |_| {});
        let git = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned().map(|t| self.git_facts(slug, &t));
        if let (Some(git), Some(tm)) = (git, self.thread_mut(slug, tid)) {
            tm.git = git;
        }
        self.save_thread(slug, tid);
        if let Some(g) = self.group_of(slug, tid) {
            self.edit_group(slug, &g.id, |g| {
                g.notes.insert(tid.to_owned(), "Reopened as an ordinary thread.".into());
                if !g.reopened.iter().any(|r| r == tid) {
                    g.reopened.push(tid.to_owned());
                }
            });
            self.emit_fanouts(slug);
            self.emit_compare(slug, &g.id);
        }
        self.emit_threads(slug);
    }

    /// The Review page for an archived candidate: its diff from the last checkpoint against the
    /// pinned base; merging needs it reopened first. Diff comments work as for any thread.
    pub(crate) fn load_archived_review(&mut self, slug: &str, t: &ThreadMeta) {
        let repo = t.repo.as_deref().and_then(|r| self.projects.get(slug).and_then(|p| p.meta.repo(r))).cloned();
        let snap = self.checkpoints(slug, &t.id).iter().rev().find_map(|c| c.oid.clone());
        let diff = match (&repo, &t.base_oid, &snap) {
            (Some(r), Some(base), Some(s)) => crate::git::diff_commits(Path::new(&r.path), base, s).unwrap_or_else(|e| format!("Could not compute the diff: {e}")),
            _ => String::new(),
        };
        let merge_cmd = match (&repo, &t.base, &t.branch) {
            (Some(r), Some(base), Some(branch)) => crate::git::merge_command(Path::new(&r.path), base, branch),
            _ => String::new(),
        };
        let blocker = Some("This candidate is archived (its worktree was removed; this diff is its last checkpoint). Reopen it to merge it.".to_owned());
        self.emit(UiEvent::Review { slug: slug.to_owned(), tid: t.id.clone(), diff, blocker, merge_cmd });
        self.emit_comments(slug, &t.id);
    }

    // ---- recovery ---------------------------------------------------------------------------

    /// At launch: finish what a quit or crash cut short. A group whose winner is already on the
    /// base branch (merged, then Loom stopped before archiving) is picked now; a picked group's
    /// losers that are not archived yet are archived now. Nothing is merged or sent here.
    pub(crate) fn recover_fanouts(&mut self, slug: &str) {
        let groups = self.projects.get(slug).map(|p| p.fanouts.clone()).unwrap_or_default();
        for g in groups {
            let repo = self.projects.get(slug).and_then(|p| p.meta.repo(&g.repo)).cloned();
            match g.status.as_str() {
                "active" => {
                    let Some(r) = repo else { continue };
                    let rp = PathBuf::from(&r.path);
                    let landed = g.members.iter().find(|m| {
                        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(*m)).filter(|t| !t.archived) else { return false };
                        let Some(b) = &t.branch else { return false };
                        crate::git::resolve_oid(&rp, b).is_ok_and(|tip| tip != g.base_oid && crate::git::is_ancestor(&rp, &tip, &g.base))
                    });
                    if let Some(w) = landed.cloned() {
                        self.finish_pick(slug, &g.id, &w, true);
                    }
                }
                "picked" => {
                    for m in g.members.iter().filter(|m| Some(m.as_str()) != g.winner.as_deref() && !g.reopened.contains(m)) {
                        if self.projects.get(slug).and_then(|p| p.threads.get(m)).is_some_and(|t| !t.archived) {
                            let note = self.archive_candidate(slug, m);
                            self.edit_group(slug, &g.id, |g| {
                                g.notes.insert(m.clone(), note);
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // ---- the coordinator --------------------------------------------------------------------

    /// The coordinator proposed a fan-out: only ever a card the user starts.
    pub(crate) fn suggest_fanout(&mut self, slug: &str, title: &str, prompt: &str, repo: Option<&str>, count: Option<u8>) -> String {
        let count = count.unwrap_or(FANOUT_DEFAULT).clamp(FANOUT_MIN, FANOUT_MAX);
        if prompt.trim().is_empty() {
            return "a fan-out needs a prompt".into();
        }
        if let Some(name) = repo.map(str::trim).filter(|r| !r.is_empty()) {
            if self.projects.get(slug).is_none_or(|p| p.meta.repo(name).is_none()) {
                return format!("unknown repository `{name}`");
            }
        }
        let title = if title.trim().is_empty() { crate::fanout::title_from(prompt) } else { clip(title.trim(), 60) };
        let item = Suggestion { title: title.clone(), prompt: prompt.trim().to_owned(), repo: repo.map(str::to_owned).filter(|r| !r.trim().is_empty()), count: Some(count), ..Suggestion::default() };
        self.conv_push(slug, "fanout_suggestion", String::new(), |e| {
            e.items = vec![item];
            e.status = "open".into();
        });
        format!("suggested a fan-out of {count} for \"{title}\"")
    }
}

/// The note a loser carries while its turn is being stopped before it is archived.
const PENDING: &str = "pending";
