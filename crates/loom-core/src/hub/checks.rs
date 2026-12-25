//! Each thread's safeguards, including the ones the coordinator suggests and the ones made from
//! diff comments. The merge guard that reads a thread's safeguards lives in `maint.rs`'s `merge`,
//! so no caller can merge around it; Open PR (`pr.rs`) is ungated and includes the safeguards in
//! the PR description.
//!
//! Like every hub-owned file, `checks.json` is written here first, then the UI is told (disk
//! before memory before UI).

use super::*;
use crate::checks::{self, Check, CheckPatch};

impl Hub {
    /// A thread's merge checks.
    pub(crate) fn checks_of(&self, slug: &str, tid: &str) -> Vec<Check> {
        self.store.checks(slug, tid)
    }

    /// Send every thread's checks (a project opened).
    pub(crate) fn emit_all_checks(&self, slug: &str) {
        let Some(p) = self.projects.get(slug) else { return };
        let tids: Vec<&str> = p.threads.keys().map(String::as_str).collect();
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
        let loaded: Vec<(&str, Vec<Check>)> = if tids.len() < 16 || workers <= 1 {
            tids.into_iter().map(|tid| (tid, self.checks_of(slug, tid))).collect()
        } else {
            let chunk = tids.len().div_ceil(workers);
            let store = &self.store;
            std::thread::scope(|s| {
                let handles: Vec<_> = tids
                    .chunks(chunk)
                    .map(|slice| s.spawn(move || slice.iter().map(|&tid| (tid, store.checks(slug, tid))).collect::<Vec<_>>()))
                    .collect();
                handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
            })
        };
        for (tid, items) in loaded {
            if !items.is_empty() {
                self.emit(UiEvent::Checks { slug: slug.to_owned(), tid: tid.to_owned(), items });
            }
        }
    }

    pub(crate) fn emit_checks(&self, slug: &str, tid: &str) {
        self.emit(UiEvent::Checks { slug: slug.to_owned(), tid: tid.to_owned(), items: self.store.checks(slug, tid) });
    }

    fn save_checks(&self, slug: &str, tid: &str, all: &[Check]) -> bool {
        match self.store.save_checks(slug, tid, all) {
            Ok(()) => {
                self.emit(UiEvent::Checks { slug: slug.to_owned(), tid: tid.to_owned(), items: all.to_vec() });
                true
            }
            Err(e) => {
                self.toast(format!("Could not save the merge checks: {e}"));
                false
            }
        }
    }

    fn has_thread(&self, slug: &str, tid: &str) -> bool {
        self.projects.get(slug).is_some_and(|p| p.threads.contains_key(tid))
    }

    pub(crate) fn add_check(&mut self, slug: &str, tid: &str, text: &str) {
        if !self.has_thread(slug, tid) {
            return;
        }
        let Some(text) = checks::clean_text(text) else { return };
        let mut all = self.store.checks(slug, tid);
        let id = checks::next_id(&all);
        all.push(Check::new(id, text, checks::Origin::User, self.now()));
        self.save_checks(slug, tid, &all);
    }

    /// The thread's branch head now, which a verified safeguard is pinned to. `None` for a thread
    /// without a branch (a research thread, or one working in the repo itself).
    pub(crate) fn thread_head(&self, slug: &str, tid: &str) -> Option<String> {
        let t = self.projects.get(slug)?.threads.get(tid)?;
        t.branch()?;
        crate::git::resolve_head_oid(std::path::Path::new(&t.cwd)).ok()
    }

    /// Resolve the thread's live branch head and keep cached `t.git.head` in sync so UI, readiness,
    /// and `Hub::merge` agree. Saves and emits updated threads only when `t.git.head` changed, and
    /// carries forward Safeguards/Advisor across clean patch-id-preserving rebases.
    pub(crate) fn sync_thread_head(&mut self, slug: &str, tid: &str) -> Option<String> {
        let head = self.thread_head(slug, tid);
        if let Some(ref h) = head {
            let changed = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| t.git.head.as_deref() != Some(h.as_str()));
            if changed {
                let new_base = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| {
                    let old_base = t.base_oid()?;
                    let base_branch = t.base()?;
                    let eff = crate::git::effective_base(std::path::Path::new(&t.cwd), old_base, base_branch);
                    (eff != old_base).then_some(eff)
                });
                if let Some(t) = self.thread_mut(slug, tid) {
                    t.git.head = Some(h.clone());
                    if let (Some(oid), Workspace::Worktree { base_oid, .. }) = (new_base, &mut t.workspace) {
                        *base_oid = Some(oid);
                    }
                }
                self.carry_forward_on_clean_rebase(slug, tid);
                self.save_thread(slug, tid);
                self.emit_threads(slug);
            }
        }
        head
    }

    /// Carry forward already-`Verified` Safeguards and completed Advisor reviews when a thread's
    /// branch head moved via a clean rebase that preserved the git patch-id and made a disjoint,
    /// non-sensitive base move. Fails closed on any diff change, overlapping base file, sensitive
    /// manifest/harness change, or git error. Returns `(checks_carried, advisor_carried)`.
    pub(crate) fn carry_forward_on_clean_rebase(&mut self, slug: &str, tid: &str) -> (usize, bool) {
        let Some((worktree, new_head, new_base)) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).and_then(|t| {
            t.branch()?;
            Some((std::path::PathBuf::from(&t.cwd), t.git.head.clone()?, t.base_oid().map(str::to_owned)))
        }) else {
            return (0, false);
        };
        let mut checks = self.store.checks(slug, tid);
        let advisor = self.store.advisor(slug, tid);
        let need_checks = new_base.is_some()
            && checks.iter().any(|c| {
                c.status == checks::Status::Verified
                    && c.evidence.as_ref().is_some_and(|e| e.head.as_deref() != Some(new_head.as_str()) && e.patch_id.is_some() && e.base_oid.is_some())
            });
        let need_advisor = new_base.is_some()
            && advisor.as_ref().is_some_and(|r| r.status == crate::advisor::ReviewStatus::Done && r.head != new_head && r.patch_id.is_some() && r.base_oid.is_some());
        if !need_checks && !need_advisor && !checks.iter().any(|c| c.stale(Some(new_head.as_str()))) {
            return (0, false);
        }
        let mut checks_changed = false;
        let mut checks_carried = 0usize;
        let mut advisor_carried = false;
        if (need_checks || need_advisor)
            && let Some(ref nb) = new_base
            && let Some(new_patch_id) = crate::git::diff_patch_id(&worktree, nb, &new_head)
        {
            let mut base_cache: HashMap<String, bool> = HashMap::new();
            let mut base_safe = |old_base: &str| -> bool {
                *base_cache.entry(old_base.to_owned()).or_insert_with(|| crate::git::base_move_is_safe(&worktree, old_base, nb, &new_head))
            };
            if need_checks {
                checks_carried = checks::carry_forward(&mut checks, &new_head, nb, &new_patch_id, &mut base_safe);
                if checks_carried > 0 {
                    checks_changed = true;
                }
            }
            if need_advisor
                && let Some(mut rec) = advisor
                && rec.carry_forward(&new_head, nb, &new_patch_id, &mut base_safe)
                && self.store.save_advisor(slug, tid, &rec).is_ok()
            {
                advisor_carried = true;
                self.emit_advisor(slug, tid, rec);
            }
        }
        if checks::record_stale_reasons(&mut checks, &new_head, |_, ev| explain_first_changed_file(&worktree, ev.head.as_deref()?, &new_head)) > 0 {
            checks_changed = true;
        }
        if checks_changed {
            self.save_checks(slug, tid, &checks);
        }
        if checks_carried > 0 {
            self.record_pipeline(slug, PipelineEvent::new(tid, TurnPhase::Gate, "clean_rebase_carry_forward", 0, PipelineOutcome::Skipped).with_cost(Some(0.0)));
        }
        if advisor_carried {
            self.record_pipeline(slug, PipelineEvent::new(tid, TurnPhase::Advisor, "clean_rebase_carry_forward", 0, PipelineOutcome::Skipped).with_cost(Some(0.0)));
        }
        (checks_carried, advisor_carried)
    }

    pub(crate) fn head_sync_candidates(&self, slug: &str) -> Vec<(String, String, Option<String>)> {
        self.projects
            .get(slug)
            .map(|p| {
                p.threads
                    .values()
                    .filter(|t| t.branch().is_some())
                    .map(|t| (t.id.clone(), t.cwd.clone(), t.git.head.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn apply_synced_heads(&mut self, slug: &str, candidates: Vec<(String, String, Option<String>)>, resolved: Vec<anyhow::Result<String>>) -> Vec<String> {
        let mut dirty: Vec<ThreadMeta> = Vec::new();
        for ((tid, _, cached), live) in candidates.into_iter().zip(resolved) {
            if let Ok(live) = live
                && cached.as_deref() != Some(live.as_str())
                && let Some(t) = self.thread_mut(slug, &tid)
            {
                t.git.head = Some(live);
                dirty.push(t.clone());
            }
        }
        if dirty.is_empty() {
            return Vec::new();
        }
        let errs: Vec<(String, String)> = if dirty.len() == 1 {
            dirty
                .iter()
                .filter_map(|t| self.store.save_thread_cached_head(slug, t).err().map(|e| (t.id.clone(), e.to_string())))
                .collect()
        } else {
            let store = &self.store;
            std::thread::scope(|s| {
                let handles: Vec<_> = dirty
                    .iter()
                    .map(|t| s.spawn(move || store.save_thread_cached_head(slug, t).err().map(|e| (t.id.clone(), e.to_string()))))
                    .collect();
                handles.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
            })
        };
        for (tid, e) in errs {
            self.toast(format!("Could not save thread \"{}\": {e}", self.title_of(slug, &tid)));
        }
        dirty.into_iter().map(|t| t.id).collect()
    }

    /// The safeguards a turn's report changed or added, applied at its end. `runs` are the turn's
    /// shell commands, for matching evidence. Returns the notes for what Loom did not take and
    /// receipts for what changed; the list is saved (and shown) only when it changed.
    pub(crate) fn apply_safeguards(&mut self, slug: &str, tid: &str, turn: u32, head: Option<&str>, runs: &[String], items: &[checks::Reported]) -> checks::ApplyOutcome {
        if items.is_empty() || !self.has_thread(slug, tid) {
            return checks::ApplyOutcome::default();
        }
        let (base_oid, patch_id) = if checks::wants_verification(items)
            && let Some(h) = head
            && let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid))
            && let Some(b) = t.base_oid()
        {
            let pid = crate::git::diff_patch_id(std::path::Path::new(&t.cwd), b, h);
            (Some(b.to_owned()), pid)
        } else {
            (None, None)
        };
        let before = self.store.checks(slug, tid);
        let mut all = before.clone();
        let out = checks::apply_with_receipts(
            &mut all,
            items,
            &checks::Turn { turn, head, base_oid: base_oid.as_deref(), patch_id: patch_id.as_deref(), now: self.now(), runs },
        );
        if all != before {
            self.save_checks(slug, tid, &all);
        }
        out
    }

    /// Check a merge check off (or reopen it), or edit its text.
    /// The error says why the box goes back, beside the box (`write_key`), so no toast.
    pub(crate) fn update_check(&mut self, slug: &str, tid: &str, id: u64, patch: CheckPatch) -> Result<(), String> {
        let mut all = self.store.checks(slug, tid);
        let Some(t) = all.iter_mut().find(|t| t.id == id) else { return Err("That merge check is no longer there.".to_owned()) };
        if let Some(done) = patch.done {
            t.set_done(done);
            t.updated = self.now();
        }
        if let Some(text) = patch.text.as_deref().and_then(checks::clean_text) {
            t.text = text;
        }
        self.store.save_checks(slug, tid, &all).map_err(|e| format!("Could not save the merge check: {e}"))?;
        self.emit(UiEvent::Checks { slug: slug.to_owned(), tid: tid.to_owned(), items: all });
        Ok(())
    }

    fn update_dismissed_advisor_keys(&self, slug: &str, tid: &str, check: &Check, add: bool) {
        if check.origin != checks::Origin::Advisor { return; }
        let dir = self.store.thread_dir(slug, tid);
        let mut keys = crate::advisor::load_dismissed(&dir);
        let mut targets = vec![crate::advisor::finding_norm_key(&check.text)];
        if let Some(adv) = self.store.advisor(slug, tid) {
            for f in adv.findings.iter().filter(|f| f.check_id == Some(check.id)) {
                targets.push(crate::advisor::finding_norm_key(&f.title));
            }
        }
        if add {
            for k in targets { if !k.is_empty() && !keys.contains(&k) { keys.push(k); } }
        } else {
            keys.retain(|k| !targets.contains(k));
        }
        crate::advisor::save_dismissed(&dir, &keys);
    }

    pub(crate) fn delete_check(&mut self, slug: &str, tid: &str, id: u64) {
        let mut all = self.store.checks(slug, tid);
        if let Some(pos) = all.iter().position(|t| t.id == id) {
            let removed = all.remove(pos);
            self.update_dismissed_advisor_keys(slug, tid, &removed, true);
        }
        self.save_checks(slug, tid, &all);
    }

    /// Put a deleted check back where it was (Undo). Its id goes to a newer check that took it in
    /// the meantime, so the restored one takes the next free id. Idempotent: a check that is
    /// still there, or a comment that is already a check again, restores nothing (one check per
    /// comment, as `check_from_comment`).
    pub(crate) fn restore_check(&mut self, slug: &str, tid: &str, mut check: Check) {
        if !self.has_thread(slug, tid) { return; }
        let mut all = self.store.checks(slug, tid);
        if all.iter().any(|t| t.id == check.id && t.text == check.text) { return; }
        if let Some(src) = &check.source
            && all.iter().any(|t| t.source.as_ref().is_some_and(|s| s.thread == src.thread && s.comment == src.comment))
        {
            return;
        }
        if all.iter().any(|t| t.id == check.id) { check.id = checks::next_id(&all); }
        self.update_dismissed_advisor_keys(slug, tid, &check, false);
        let at = all.iter().position(|t| t.id > check.id).unwrap_or(all.len());
        all.insert(at, check);
        self.save_checks(slug, tid, &all);
    }

    /// "Add as merge check" on a diff comment: a check with the comment's text and a link to it.
    /// The comment stays on its thread, open, and can still be sent.
    pub(crate) fn check_from_comment(&mut self, slug: &str, tid: &str, comment: u64) {
        let Some(c) = self.comments(slug, tid).into_iter().find(|c| c.id == comment) else { return };
        let mut all = self.store.checks(slug, tid);
        if all.iter().any(|x| x.source.as_ref().is_some_and(|s| s.thread == tid && s.comment == comment)) {
            self.toast(format!("The comment on {} is already a merge check.", c.reference()));
            return;
        }
        let check = checks::from_comment(&c, tid, checks::next_id(&all), self.now());
        all.push(check);
        if self.save_checks(slug, tid, &all) {
            self.toast(format!("Added a merge check from the comment on {}.", c.reference()));
        }
    }

    /// Clean, deduplicate and append coordinator-authored Open safeguards to one thread.
    /// Returns the newly added `(id, text)` pairs (empty if nothing valid or new).
    fn add_coordinator_checks(&mut self, slug: &str, tid: &str, texts: &[String]) -> Vec<(u64, String)> {
        if !self.has_thread(slug, tid) {
            return Vec::new();
        }
        let norm = |t: &str| -> String { t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() };
        let mut all = self.store.checks(slug, tid);
        let now = self.now();
        let mut added = Vec::new();
        for raw in texts {
            if added.len() >= 12 {
                break;
            }
            let Some(text) = checks::clean_text(raw) else { continue };
            let key = norm(&text);
            if all.iter().any(|c| norm(&c.text) == key) {
                continue;
            }
            let id = checks::next_id(&all);
            all.push(Check::new(id, text.clone(), checks::Origin::Coordinator, now));
            added.push((id, text));
        }
        if added.is_empty() || !self.save_checks(slug, tid, &all) {
            return Vec::new();
        }
        added
    }

    /// The coordinator's `add_safeguards` (and legacy `suggest_checks` alias): adds safeguards
    /// directly to one thread and pushes a receipt with Undo.
    pub(crate) fn add_safeguards(&mut self, slug: &str, thread: &str, items: &[crate::coordinator::envelope::AddedSafeguard]) -> String {
        if !self.has_thread(slug, thread) {
            return format!("no thread {thread}");
        }
        let texts: Vec<String> = items.iter().map(|i| i.text.clone()).collect();
        let added = self.add_coordinator_checks(slug, thread, &texts);
        if added.is_empty() {
            return "no new safeguards".into();
        }
        let n = added.len();
        let summary = added.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("; ");
        let receipt_items: Vec<Suggestion> = added
            .into_iter()
            .map(|(id, title)| Suggestion { title, kind: Some("safeguard".into()), started: Some(id.to_string()), ..Suggestion::default() })
            .collect();
        self.conv_push(slug, ConvBody::SafeguardsReceipt(SuggestionCard { text: summary, thread: Some(thread.to_owned()), items: receipt_items, status: CardStatus::Applied }));
        format!("{n} safeguard(s) added to {thread}")
    }

    /// A new thread's `done_when` criteria, added directly as Open coordinator safeguards at
    /// thread start (no suggestion card).
    pub(crate) fn add_done_when(&mut self, slug: &str, tid: &str, done_when: &[String]) {
        self.add_coordinator_checks(slug, tid, done_when);
    }

    /// Undo a coordinator `safeguards_receipt`: remove the safeguards it added (idempotent) and
    /// mark the receipt undone. Matches `(id, Origin::Coordinator, text)` so an unrelated safeguard
    /// that later reused a deleted numeric id is never removed.
    pub(crate) fn undo_safeguards(&mut self, slug: &str, entry: u64) {
        let receipt = self.projects.get(slug).and_then(|p| p.conv.iter().find(|e| e.n == entry)).and_then(|e| {
            if let ConvBody::SafeguardsReceipt(SuggestionCard { items, thread, status, .. }) = &e.body
                && *status != CardStatus::Undone
            {
                Some((items.clone(), thread.clone()))
            } else {
                None
            }
        });
        let Some((items, Some(tid))) = receipt else { return };
        let targets: Vec<(u64, &str)> = items
            .iter()
            .filter_map(|it| it.started.as_deref().and_then(|s| s.parse::<u64>().ok()).map(|id| (id, it.title.as_str())))
            .collect();
        if self.has_thread(slug, &tid) && !targets.is_empty() {
            let mut all = self.store.checks(slug, &tid);
            let before = all.len();
            all.retain(|c| !(c.origin == checks::Origin::Coordinator && targets.iter().any(|&(id, title)| c.id == id && c.text == title)));
            if all.len() != before && !self.save_checks(slug, &tid, &all) {
                return;
            }
        }
        self.set_card(slug, entry, CardStatus::Undone);
    }

    /// The merge guard: the refusal naming every unsettled safeguard at this thread's branch head,
    /// or `None` when every safeguard is settled. Syncs `t.git.head` if the branch moved externally.
    pub(crate) fn check_refusal(&mut self, slug: &str, tid: &str) -> Option<String> {
        let list = self.store.checks_for_gate(slug, tid);
        if list.is_empty() {
            return None;
        }
        let head = self.sync_thread_head(slug, tid);
        checks::refusal(&list, head.as_deref())
    }

    /// Safeguards and current branch head for candidate `<threads>` rows (avoids scanning every
    /// historical resolved thread's `checks.json` and git HEAD on every Coordinator turn).
    pub(crate) fn safeguards_by_thread(&self, slug: &str) -> std::collections::BTreeMap<String, (Vec<Check>, Option<String>)> {
        let Some(p) = self.projects.get(slug) else { return Default::default() };
        let all: Vec<ThreadMeta> = p.threads.values().cloned().collect();
        let wanted = crate::coordinator::prompt::candidate_thread_ids(&all);
        let mut with_checks: Vec<(&ThreadMeta, Vec<Check>)> = Vec::new();
        for tid in &wanted {
            let Some(t) = p.threads.get(tid) else { continue };
            let list = self.checks_of(slug, tid);
            if !list.is_empty() { with_checks.push((t, list)); }
        }
        let live_paths: Vec<(usize, std::path::PathBuf)> = with_checks.iter().enumerate()
            .filter(|(_, (t, _))| t.branch().is_some() && t.state.kind() != StateKind::Resolved)
            .map(|(i, (t, _))| (i, std::path::PathBuf::from(&t.cwd)))
            .collect();
        let path_refs: Vec<&std::path::Path> = live_paths.iter().map(|(_, pb)| pb.as_path()).collect();
        let resolved: HashMap<usize, Option<String>> = live_paths.iter().map(|(i, _)| *i)
            .zip(crate::git::resolve_heads(&path_refs).into_iter().map(Result::ok))
            .collect();
        with_checks.into_iter().enumerate().map(|(i, (t, list))| {
            let head = resolved.get(&i).cloned().flatten().or_else(|| t.git.head.clone());
            (t.id.clone(), (list, head))
        }).collect()
    }
}

/// Explain the first changed file between `prev_head` and `new_head` for a safeguard that went
/// `Stale` when the branch moved.
fn explain_first_changed_file(worktree: &std::path::Path, prev_head: &str, new_head: &str) -> Option<String> {
    if prev_head.is_empty() || new_head.is_empty() || prev_head == new_head {
        return None;
    }
    let short_from: String = prev_head.chars().take(7).collect();
    let short_to: String = new_head.chars().take(7).collect();
    let moved = || format!("branch moved {short_from} -> {short_to}");
    let out = crate::git::git(worktree, &["diff", "--name-status", "-z", prev_head, new_head]).ok()?;
    if !out.ok {
        return Some(moved());
    }
    let mut parts = out.stdout.split('\0').filter(|s| !s.is_empty());
    let mut diffs: Vec<(String, &'static str)> = Vec::new();
    while let Some(status) = parts.next() {
        let code = status.as_bytes().first().copied().unwrap_or(b'M');
        if matches!(code, b'R' | b'C') {
            let _old = parts.next();
            let Some(new_path) = parts.next() else { break };
            diffs.push((new_path.to_owned(), "changed file"));
        } else {
            let Some(path) = parts.next() else { break };
            let verb = match code {
                b'A' => "added file",
                b'D' => "removed file",
                _ => "changed file",
            };
            diffs.push((path.to_owned(), verb));
        }
    }
    diffs.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    if let Some((path, verb)) = diffs.first() {
        let extra = diffs.len().saturating_sub(1);
        return Some(if extra == 0 {
            format!("{verb}: {path}")
        } else {
            format!("{verb}: {path} (+{extra} more)")
        });
    }
    Some(moved())
}
