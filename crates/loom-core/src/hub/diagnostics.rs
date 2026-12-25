//! Hub handlers for post-failure "What was missing?" diagnostics, optional 1-shot AI diagnosis,
//! idempotent 1-click fixes, and atomic Undo snapshots (Option 1A from t-0418).

use super::{Hub, HubMsg, UiEvent};
use crate::coordinator::envelope::json_from_text;
use crate::diagnostics::{
    DIAGNOSTIC_SCHEMA, DIAGNOSTIC_SYSTEM, DiagnosticFix, DiagnosticInput, DiagnosticOp,
    DiagnosticTier, DiagnosticUndo, FixTarget, ThreadDiagnostic, append_instruction,
    append_setup_cmd, build_ai_prompt, diagnose_local, extract_failed_stderr,
    extract_pitfall_section, failure_signature, format_instruction_line, parse_ai_fixes,
    pitfalls_contains, remove_instruction_line, remove_pitfall_section, remove_setup_cmd,
};
use crate::memory::{MemoryKind, SectionMeta};
use crate::model::{FrictionEntry, StateKind};
use loom_engine::{Effort, Oneshot, TurnEnd};
use std::collections::BTreeMap;
use std::time::Instant;

impl Hub {
    /// Recompute local (< 5 ms) diagnostics for every Failed (non-auto-retry) and Stalled thread
    /// in `slug`, preserving active AI diagnoses for matching failure signatures, and emit
    /// `UiEvent::Diagnostics`.
    pub(crate) fn recompute_diagnostics(&mut self, slug: &str) {
        let Some(p) = self.projects.get(slug) else { return };
        let now = self.now();
        let meta = p.meta.clone();
        let instructions = self.store.instructions(slug);
        let principles = self.store.principles(slug);
        let friction = self.store.friction(slug);
        let mem = self.memory(slug);
        let memory_pitfalls = mem.read("pitfalls.md");
        let dismissed = p.dismissed_diagnostics.clone();
        let existing_ai = p.ai_diagnostics.clone();

        let mut results: BTreeMap<String, ThreadDiagnostic> = BTreeMap::new();
        for (tid, t) in &p.threads {
            if t.read_only() { continue; }
            let stall = p.stalls.current.get(tid);
            let is_failed = t.state.kind() == StateKind::Failed && t.state.retry().is_none();
            if !is_failed && stall.is_none() { continue; }
            let stall_cause = stall.map(|s| format!("{}. {}", s.headline(now), s.sentence()));
            let sig = failure_signature(t, stall);
            if dismissed.get(tid).is_some_and(|d| d == &sig) { continue; }
            if let Some(ai) = existing_ai.get(tid) && ai.failure_sig == sig {
                results.insert(tid.clone(), ai.clone());
                continue;
            }
            let setup_log = self.store.fs().read_to_string(&self.store.setup_log(slug, tid)).unwrap_or_default();
            let transcript = p.rt.get(tid).map(|rt| rt.items.clone()).unwrap_or_else(|| self.store.transcript(slug, tid));
            let failed_stderr = extract_failed_stderr(&transcript);
            let input = DiagnosticInput {
                project: &meta, thread: t, setup_log: &setup_log, failed_tool_stderr: &failed_stderr,
                stall, stall_cause: stall_cause.as_deref(), friction: &friction, instructions: &instructions,
                principles: &principles, memory_pitfalls: &memory_pitfalls,
            };
            let diag = diagnose_local(&input).unwrap_or_else(|| ThreadDiagnostic {
                tid: tid.clone(), tier: DiagnosticTier::Local, elapsed_ms: 0, fixes: Vec::new(),
                ai_pending: false, ai_error: None, failure_sig: sig,
            });
            results.insert(tid.clone(), diag);
        }
        if let Some(p) = self.projects.get_mut(slug) { p.diagnostics = results.clone(); }
        self.emit(UiEvent::Diagnostics { slug: slug.to_owned(), by_thread: results });
    }

    pub(crate) fn handle_diagnostic_op(&mut self, slug: &str, op: DiagnosticOp) {
        if !self.projects.contains_key(slug) { return; }
        match op {
            DiagnosticOp::Apply { tid, fix, resume, friction_entry } => {
                self.apply_diagnostic_fix(slug, tid, *fix, resume, friction_entry);
            }
            DiagnosticOp::Undo { tid, undo, restore_friction } => {
                self.undo_diagnostic_fix(slug, tid, *undo, restore_friction);
            }
            DiagnosticOp::Dismiss { tid, failure_sig } => {
                if let Some(p) = self.projects.get_mut(slug) {
                    p.dismissed_diagnostics.insert(tid.clone(), failure_sig);
                    p.ai_diagnostics.remove(&tid);
                }
                self.recompute_diagnostics(slug);
            }
            DiagnosticOp::RunAi { tid } => self.run_ai_diagnostic(slug, &tid),
        }
    }

    fn apply_diagnostic_fix(&mut self, slug: &str, tid: Option<String>, fix: DiagnosticFix, resume: bool, friction_entry: Option<FrictionEntry>) {
        let applied = match &fix.target {
            FixTarget::SetupCmd { repo, command } => self.apply_fix_setup_cmd(slug, repo, command),
            FixTarget::InstructionsAppend { rule } => self.apply_fix_instruction(slug, rule),
            FixTarget::MemoryPitfall { title, content, paths } => self.apply_fix_pitfall(slug, title, content, paths, tid.as_deref()),
            FixTarget::LinkPrinciple { repo, rel_path, title } => self.apply_fix_principle(slug, repo, rel_path, title),
        };
        let (undo, already_applied, toast_msg) = match applied {
            Ok(v) => v,
            Err(e) => {
                if friction_entry.is_some() { self.emit_friction(slug, self.store.friction(slug)); }
                self.toast(format!("Could not apply fix: {e}"));
                return;
            }
        };
        let mut restored_friction = None;
        if let Some(entry) = friction_entry && let Ok(active) = self.store.dismiss_friction(slug, &entry) {
            self.emit_friction(slug, active);
            restored_friction = Some(entry);
        }
        if let Some(ref tid) = tid && let Some(p) = self.projects.get_mut(slug) && let Some(ai) = p.ai_diagnostics.get_mut(tid) {
            ai.fixes.retain(|f| f.id != fix.id);
            if ai.fixes.is_empty() { p.ai_diagnostics.remove(tid); }
        }
        let resumed = if resume && let Some(ref tid) = tid { self.resume_or_nudge_after_fix(slug, tid) } else { false };
        let undo_payload = if already_applied { DiagnosticUndo::None } else { undo };
        self.recompute_diagnostics(slug);
        // Safeguard #12: on Apply only, keep any remaining fix visible; dismiss only once 0 fixes remain.
        if !resume && let Some(ref tid) = tid && let Some(p) = self.projects.get_mut(slug)
            && p.diagnostics.get(tid).is_some_and(|d| d.fixes.is_empty())
            && let Some(t) = p.threads.get(tid)
        {
            let sig = failure_signature(t, p.stalls.current.get(tid));
            p.dismissed_diagnostics.insert(tid.clone(), sig);
            self.recompute_diagnostics(slug);
        }
        self.emit(UiEvent::DiagnosticApplied {
            slug: slug.to_owned(), tid, fix_id: fix.id, toast: toast_msg,
            undo: undo_payload, restore_friction: restored_friction, already_applied, resumed,
        });
    }

    fn apply_fix_setup_cmd(&mut self, slug: &str, repo: &str, command: &str) -> anyhow::Result<(DiagnosticUndo, bool, String)> {
        let Some(p) = self.projects.get_mut(slug) else {
            anyhow::bail!("project not found");
        };
        let r = p
            .meta
            .repos
            .iter_mut()
            .find(|r| r.name == repo)
            .ok_or_else(|| anyhow::anyhow!("repository `{repo}` not found"))?;
        let prev_setup = r.setup_cmd.clone();
        let (next, changed) = append_setup_cmd(&prev_setup, command);
        if changed {
            r.setup_cmd = next;
            let meta = p.meta.clone();
            self.store.save_project(&meta)?;
            self.emit(UiEvent::Project(meta));
        }
        let msg = if changed {
            format!("Added \"{command}\" to {repo} setup_cmd")
        } else {
            format!("\"{command}\" is already in {repo} setup_cmd")
        };
        Ok((DiagnosticUndo::SetupCmd { repo: repo.to_owned(), added_command: command.trim().to_owned(), prev_setup }, !changed, msg))
    }

    fn apply_fix_instruction(&mut self, slug: &str, rule: &str) -> anyhow::Result<(DiagnosticUndo, bool, String)> {
        let prev = self.store.instructions(slug);
        let (next, changed) = append_instruction(&prev, rule)?;
        if changed {
            self.store.save_instructions(slug, &next)?;
            self.emit(UiEvent::Instructions { slug: slug.to_owned(), text: next });
        }
        let msg = if changed {
            "Added rule to Project Instructions".to_owned()
        } else {
            "Rule is already in Project Instructions".to_owned()
        };
        Ok((DiagnosticUndo::Instructions { added_line: format_instruction_line(rule) }, !changed, msg))
    }

    fn apply_fix_pitfall(
        &mut self,
        slug: &str,
        title: &str,
        content: &str,
        paths: &[String],
        source_tid: Option<&str>,
    ) -> anyhow::Result<(DiagnosticUndo, bool, String)> {
        let pitfalls_path = self.store.memory_dir(slug).join("pitfalls.md");
        let prev_pitfalls = self.store.fs().read_to_string(&pitfalls_path).ok();
        let created_file = prev_pitfalls.is_none();
        let existing = prev_pitfalls.as_deref().unwrap_or("");
        let already = pitfalls_contains(existing, title);
        let mut added_section = String::new();
        if !already {
            let mem = self.memory(slug);
            mem.remember_with_meta(
                "pitfalls.md",
                title,
                content,
                MemoryKind::Pitfall,
                SectionMeta { paths, source: source_tid, ..Default::default() },
                self.now(),
            )?;
            added_section = extract_pitfall_section(&mem.read("pitfalls.md"), title).unwrap_or_default();
            self.emit_memory(slug);
        }
        let msg = if already {
            format!("Pitfall \"{title}\" is already in memory/pitfalls.md")
        } else {
            "Saved pitfall to memory/pitfalls.md".to_owned()
        };
        Ok((DiagnosticUndo::MemoryPitfall { title: title.to_owned(), added_section, created_file }, already, msg))
    }

    fn apply_fix_principle(&mut self, slug: &str, repo: &str, rel_path: &str, title: &str) -> anyhow::Result<(DiagnosticUndo, bool, String)> {
        let clean_rel = crate::principles::safe_rel_path(rel_path)?;
        let cur = self.store.principles(slug);
        if let Some(existing) = cur.entries.into_iter().find(|e| {
            matches!(&e.source, crate::principles::PrincipleSource::RepoFile { repo: r, rel_path: rp } if r == repo && rp.eq_ignore_ascii_case(&clean_rel))
        }) {
            return Ok((
                DiagnosticUndo::Principles { expected: Box::new(existing) },
                true,
                format!("{repo}/{clean_rel} is already linked in Lasting principles"),
            ));
        }
        let (linked_title, already) = self.link_repo_principle(slug, repo, &clean_rel, Some(title))?;
        let reg = self.store.principles(slug);
        let expected = reg
            .entries
            .into_iter()
            .find(|e| matches!(&e.source, crate::principles::PrincipleSource::RepoFile { repo: r, rel_path: rp } if r == repo && rp.eq_ignore_ascii_case(&clean_rel)))
            .ok_or_else(|| anyhow::anyhow!("linked principle entry not found after save"))?;
        self.emit_principles(slug);
        let msg = if already {
            format!("{repo}/{clean_rel} is already linked in Lasting principles")
        } else {
            format!("Linked {repo}/{clean_rel} ({linked_title}) to Lasting principles")
        };
        Ok((DiagnosticUndo::Principles { expected: Box::new(expected) }, already, msg))
    }

    fn undo_target(&mut self, slug: &str, undo: DiagnosticUndo) -> anyhow::Result<bool> {
        match undo {
            DiagnosticUndo::None => Ok(false),
            DiagnosticUndo::SetupCmd { repo, added_command, prev_setup } => {
                let Some(p) = self.projects.get_mut(slug) else { anyhow::bail!("project not found") };
                let r = p.meta.repos.iter_mut().find(|r| r.name == repo).ok_or_else(|| anyhow::anyhow!("repository `{repo}` not found"))?;
                let next = remove_setup_cmd(&r.setup_cmd, &added_command, &prev_setup).ok_or_else(|| anyhow::anyhow!("setup_cmd changed since Apply"))?;
                r.setup_cmd = next;
                let meta = p.meta.clone();
                self.store.save_project(&meta)?;
                self.emit(UiEvent::Project(meta));
                Ok(true)
            }
            DiagnosticUndo::Instructions { added_line } => {
                let cur = self.store.instructions(slug);
                let next = remove_instruction_line(&cur, &added_line).ok_or_else(|| anyhow::anyhow!("Project Instructions changed since Apply"))?;
                self.store.save_instructions(slug, &next)?;
                self.emit(UiEvent::Instructions { slug: slug.to_owned(), text: next });
                Ok(true)
            }
            DiagnosticUndo::MemoryPitfall { title, added_section, created_file } => {
                let mem = self.memory(slug);
                let cur = mem.read("pitfalls.md");
                let (next, has_remaining) = remove_pitfall_section(&cur, &title, &added_section)
                    .ok_or_else(|| anyhow::anyhow!("pitfalls.md changed since Apply"))?;
                if !has_remaining && created_file {
                    mem.delete_file("pitfalls.md", self.now())?;
                } else {
                    mem.write_file("pitfalls.md", &next, self.now())?;
                }
                self.emit_memory(slug);
                Ok(true)
            }
            DiagnosticUndo::Principles { expected } => {
                let mut reg = self.store.principles(slug);
                let Some(pos) = reg.entries.iter().position(|e| e.id == expected.id) else {
                    anyhow::bail!("Lasting principles changed since Apply");
                };
                anyhow::ensure!(reg.entries[pos] == *expected, "Lasting principles changed since Apply");
                reg.entries.remove(pos);
                self.store.save_principles(slug, &reg)?;
                self.emit_principles(slug);
                Ok(true)
            }
        }
    }

    fn undo_diagnostic_fix(&mut self, slug: &str, tid: Option<String>, undo: DiagnosticUndo, restore_friction: Option<FrictionEntry>) {
        let mut reverted = false;
        match self.undo_target(slug, undo) {
            Ok(did) => reverted = did,
            Err(e) => self.toast(format!("Could not undo fix: {e}")),
        }
        let restored = restore_friction.is_some();
        if let Some(entry) = restore_friction {
            self.restore_friction(slug, &[entry]);
        }
        // Safeguard #12: clear any dismissal created by Apply so the undone diagnostic reappears.
        if reverted
            && let Some(ref tid) = tid
            && let Some(p) = self.projects.get_mut(slug)
        {
            p.dismissed_diagnostics.remove(tid);
        }
        self.recompute_diagnostics(slug);
        if reverted {
            self.toast("Undid fix");
        } else if restored {
            self.toast("Restored tooling note");
        }
    }

    /// Resume a failed/stopped/model-paused thread, or execute the matching stall nudge
    /// (`StopTurn` / `RestartAgent`) before resuming on a stalled `Working` thread (Safeguard #11).
    /// Returns `true` only when an actual resume or stall recovery nudge ran.
    fn resume_or_nudge_after_fix(&mut self, slug: &str, tid: &str) -> bool {
        let stall = self.projects.get(slug).and_then(|p| p.stalls.current.get(tid).cloned());
        if let Some(st) = stall {
            match st.nudge() {
                Some(crate::stall::Nudge::StopTurn) => {
                    if let Some(p) = self.projects.get_mut(slug) {
                        let ev = p.stalls.remove(slug, tid);
                        self.emit(ev);
                    }
                    if self.stop_thread(slug, tid).is_err() {
                        self.set_state(slug, tid, &crate::thread_fsm::Ev::TurnInterrupted);
                    }
                    if self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| matches!(t.state, crate::model::ThreadState::Stopped { .. })) {
                        self.resume_thread(slug, tid);
                    }
                    return true;
                }
                Some(nudge @ (crate::stall::Nudge::RestartAgent | crate::stall::Nudge::RetryTurn)) => {
                    let why = if nudge == crate::stall::Nudge::RetryTurn {
                        "The model stopped responding"
                    } else {
                        "The worker process stopped responding"
                    };
                    if let Some(p) = self.projects.get_mut(slug) {
                        let ev = p.stalls.remove(slug, tid);
                        self.emit(ev);
                    }
                    self.close_session(slug, tid);
                    self.set_state(slug, tid, &crate::thread_fsm::Ev::Lost(why.into()));
                    self.resume_thread(slug, tid);
                    return true;
                }
                None => return false,
            }
        }
        let now = self.now();
        let can_resume = self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_some_and(|t| {
            matches!(t.state, crate::model::ThreadState::Failed { .. } | crate::model::ThreadState::Stopped { .. })
                || (matches!(t.state, crate::model::ThreadState::Queued { .. }) && self.model_backoff.active_pause(&t.model, now).is_some())
        });
        if !can_resume {
            return false;
        }
        self.resume_thread(slug, tid);
        true
    }

    fn build_ai_spec(&self, slug: &str, tid: &str, prompt: String, model: String) -> Oneshot {
        let dir = self.store.project_dir(slug).join("coordinator");
        let _ = self.store.fs().create_dir_all(&dir);
        let sys_file = dir.join("diagnostic-system.md");
        let _ = self.store.write_atomic(&sys_file, DIAGNOSTIC_SYSTEM.as_bytes());
        Oneshot {
            cwd: dir, prompt, system_prompt_file: Some(sys_file), json_schema: Some(DIAGNOSTIC_SCHEMA.to_owned()),
            model, effort: Some(Effort::Low), tools: Vec::new(), max_tool_turns: None,
            env: vec![("LOOM_ROLE".into(), "diagnostic".into()), ("LOOM_PROJECT".into(), slug.to_owned()), ("LOOM_THREAD".into(), tid.to_owned())],
            max_budget_usd: self.cfg.max_budget_usd, timeout_secs: self.cfg.coordinator_timeout_secs,
        }
    }

    fn run_ai_diagnostic(&mut self, slug: &str, tid: &str) {
        let Some((meta, t, stall, stall_cause, transcript, choice)) = self.projects.get(slug).and_then(|p| {
            let t = p.threads.get(tid)?.clone();
            let now = self.now();
            let stall = p.stalls.current.get(tid).cloned();
            let stall_cause = stall.as_ref().map(|s| format!("{}. {}", s.headline(now), s.sentence()));
            let transcript = p.rt.get(tid).map(|rt| rt.items.clone()).unwrap_or_else(|| self.store.transcript(slug, tid));
            let choice = p.meta.effective(&self.cfg.project_defaults()).coordinator;
            Some((p.meta.clone(), t, stall, stall_cause, transcript, choice))
        }) else { return };
        let provider = match self.provider_for(&choice.provider) {
            Ok(p) => p,
            Err(why) => { self.toast(format!("AI diagnosis unavailable: {why}")); return; }
        };
        let sig = failure_signature(&t, stall.as_ref());
        let setup_log = self.store.fs().read_to_string(&self.store.setup_log(slug, tid)).unwrap_or_default();
        let failed_stderr = extract_failed_stderr(&transcript);
        let (friction, instructions, principles, memory_pitfalls) = (
            self.store.friction(slug), self.store.instructions(slug), self.store.principles(slug), self.memory(slug).read("pitfalls.md"),
        );
        let input = DiagnosticInput {
            project: &meta, thread: &t, setup_log: &setup_log, failed_tool_stderr: &failed_stderr,
            stall: stall.as_ref(), stall_cause: stall_cause.as_deref(), friction: &friction, instructions: &instructions,
            principles: &principles, memory_pitfalls: &memory_pitfalls,
        };
        let spec = self.build_ai_spec(slug, tid, build_ai_prompt(&input), choice.model);
        let Some(p) = self.projects.get_mut(slug) else { return };
        let seq = {
            let entry = p.diagnostic_ai_seq.entry(tid.to_owned()).or_insert(0);
            *entry = entry.wrapping_add(1);
            *entry
        };
        p.dismissed_diagnostics.remove(tid);
        let existing_fixes = p.diagnostics.get(tid).map(|d| d.fixes.clone()).unwrap_or_default();
        p.ai_diagnostics.insert(tid.to_owned(), ThreadDiagnostic {
            tid: tid.to_owned(), tier: DiagnosticTier::Local, elapsed_ms: 0, fixes: existing_fixes,
            ai_pending: true, ai_error: None, failure_sig: sig.clone(),
        });
        self.recompute_diagnostics(slug);
        let (tx, s, th) = (self.tx.clone(), slug.to_owned(), tid.to_owned());
        let (tx_err, s_err, th_err, sig_err) = (tx.clone(), s.clone(), th.clone(), sig.clone());
        let started = Instant::now();
        if let Err(e) = std::thread::Builder::new().name(format!("loom-diag-{slug}-{tid}")).spawn(move || {
            let result = provider.oneshot(&spec, &mut |_| {}, &mut |_| {}).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::DiagnosticAiDone { slug: s, tid: th, seq, failure_sig: sig, elapsed_ms: started.elapsed().as_millis() as u64, result });
        }) {
            let _ = tx_err.send(HubMsg::DiagnosticAiDone { slug: s_err, tid: th_err, seq, failure_sig: sig_err, elapsed_ms: 0, result: Err(format!("Failed to spawn diagnostic thread: {e}")) });
        }
    }

    pub(crate) fn on_diagnostic_ai_done(
        &mut self,
        slug: &str,
        tid: &str,
        seq: u64,
        failure_sig: String,
        elapsed_ms: u64,
        result: Result<TurnEnd, String>,
    ) {
        let Some(p) = self.projects.get(slug) else { return };
        if p.diagnostic_ai_seq.get(tid).copied() != Some(seq) {
            return;
        }
        let meta = p.meta.clone();
        let thread = p.threads.get(tid).cloned();
        let principles = self.store.principles(slug);
        let parsed = result.and_then(|end| {
            let val = end
                .structured
                .or_else(|| json_from_text(&end.final_text))
                .ok_or_else(|| "AI diagnosis returned invalid JSON".to_owned())?;
            Ok(parse_ai_fixes(&val, &meta, thread.as_ref(), &principles))
        });

        let Some(p) = self.projects.get_mut(slug) else { return };
        let prev_fixes = p.ai_diagnostics.get(tid).map(|d| d.fixes.clone()).unwrap_or_default();
        match parsed {
            Ok(fixes) if !fixes.is_empty() => {
                p.ai_diagnostics.insert(tid.to_owned(), ThreadDiagnostic {
                    tid: tid.to_owned(), tier: DiagnosticTier::Ai, elapsed_ms, fixes,
                    ai_pending: false, ai_error: None, failure_sig,
                });
            }
            Ok(_) if !prev_fixes.is_empty() => {
                p.ai_diagnostics.insert(tid.to_owned(), ThreadDiagnostic {
                    tid: tid.to_owned(), tier: DiagnosticTier::Local, elapsed_ms, fixes: prev_fixes,
                    ai_pending: false, ai_error: None, failure_sig,
                });
            }
            Ok(_) => {
                p.ai_diagnostics.insert(tid.to_owned(), ThreadDiagnostic {
                    tid: tid.to_owned(), tier: DiagnosticTier::Ai, elapsed_ms, fixes: Vec::new(),
                    ai_pending: false, ai_error: Some("No actionable project fix found for this failure.".to_owned()), failure_sig,
                });
            }
            Err(err) => {
                p.ai_diagnostics.insert(tid.to_owned(), ThreadDiagnostic {
                    tid: tid.to_owned(), tier: DiagnosticTier::Local, elapsed_ms, fixes: prev_fixes,
                    ai_pending: false, ai_error: Some(err), failure_sig,
                });
            }
        }
        self.recompute_diagnostics(slug);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::HubOptions;
    use crate::model::{Project, Repo, ThreadMeta, ThreadState, Workspace};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    fn test_hub(tag: &str) -> (Hub, Arc<Mutex<Vec<UiEvent>>>, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("loom-diag-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo_dir = dir.join("repo-storefront");
        std::fs::create_dir_all(&repo_dir).unwrap();
        std::fs::write(
            repo_dir.join("DESIGN.md"),
            "# Design System\n\n**The Five Inks Rule.** Only five state inks exist.\n- Mix 2 28 pt state_tile anchors.\n",
        )
        .unwrap();
        std::fs::write(repo_dir.join("package.json"), "{}").unwrap();
        std::fs::write(repo_dir.join("package-lock.json"), "{}").unwrap();

        let events = Arc::new(Mutex::new(Vec::<UiEvent>::new()));
        let sink = events.clone();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut opts = HubOptions::new(&dir, Box::new(move |e| sink.lock().unwrap().push(e)));
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        let mut hub = Hub::new(opts, tx);

        let p = Project {
            id: "p1".into(),
            slug: "demo".into(),
            name: "Demo".into(),
            repos: vec![Repo {
                name: "storefront".into(),
                path: repo_dir.to_string_lossy().into_owned(),
                base: "main".into(),
                use_worktree: true,
                setup_cmd: String::new(),
                teardown_cmd: String::new(),
            }],
            ..Default::default()
        };
        hub.store.save_project(&p).unwrap();
        hub.load_project("demo");
        (hub, events, dir, repo_dir)
    }

    fn last_applied(events: &Arc<Mutex<Vec<UiEvent>>>) -> (DiagnosticUndo, Option<FrictionEntry>, bool) {
        let guard = events.lock().unwrap();
        for ev in guard.iter().rev() {
            if let UiEvent::DiagnosticApplied { undo, restore_friction, already_applied, .. } = ev {
                return (undo.clone(), restore_friction.clone(), *already_applied);
            }
        }
        panic!("expected UiEvent::DiagnosticApplied");
    }

    fn mk_fix(id: &str, target: FixTarget) -> DiagnosticFix {
        DiagnosticFix {
            id: id.into(), headline: id.into(), explanation: id.into(), target_badge: id.into(),
            patch_location: id.into(), patch_preview: id.into(), apply_resume_label: id.into(), rail_hint: id.into(), target,
        }
    }

    fn verify_idempotent_and_undo(hub: &mut Hub, events: &Arc<Mutex<Vec<UiEvent>>>, fix: DiagnosticFix, friction: Option<FrictionEntry>, check_applied: impl Fn(&Hub), check_undone: impl Fn(&Hub)) {
        hub.handle_diagnostic_op("demo", DiagnosticOp::Apply { tid: None, fix: Box::new(fix.clone()), resume: false, friction_entry: friction });
        let (undo, rf, already1) = last_applied(events);
        assert!(!already1);
        check_applied(hub);
        hub.handle_diagnostic_op("demo", DiagnosticOp::Apply { tid: None, fix: Box::new(fix), resume: false, friction_entry: None });
        assert!(last_applied(events).2);
        check_applied(hub);
        hub.handle_diagnostic_op("demo", DiagnosticOp::Undo { tid: None, undo: Box::new(undo), restore_friction: rf });
        check_undone(hub);
    }

    #[test]
    fn hub_diagnostic_fixes_are_idempotent_and_atomically_reversible_via_undo() {
        let (mut hub, events, dir, _repo) = test_hub("idempotent-undo");
        let note = FrictionEntry { ts: 100, thread: "t-0001".into(), turn: 1, what: "vitest: command not found".into(), evidence: "node_modules missing".into() };
        hub.store.append_friction("demo", std::slice::from_ref(&note)).unwrap();
        let note_check = note.clone();
        verify_idempotent_and_undo(
            &mut hub, &events, mk_fix("setup", FixTarget::SetupCmd { repo: "storefront".into(), command: "npm ci".into() }), Some(note),
            |h| { assert_eq!(h.store.load_project("demo").unwrap().repos[0].setup_cmd, "npm ci"); assert!(h.store.friction("demo").is_empty()); },
            |h| { assert_eq!(h.store.load_project("demo").unwrap().repos[0].setup_cmd, ""); assert_eq!(h.store.friction("demo"), vec![note_check.clone()]); },
        );
        hub.store.save_instructions("demo", "Keep commits small.\n").unwrap();
        verify_idempotent_and_undo(
            &mut hub, &events, mk_fix("instr", FixTarget::InstructionsAppend { rule: "Do not run cargo fmt".into() }), None,
            |h| assert!(h.store.instructions("demo").contains("Do not run cargo fmt")),
            |h| assert_eq!(h.store.instructions("demo"), "Keep commits small.\n"),
        );
        let pitfalls_path = hub.store.memory_dir("demo").join("pitfalls.md");
        verify_idempotent_and_undo(
            &mut hub, &events, mk_fix("pitfall", FixTarget::MemoryPitfall { title: "Isolate CARGO_TARGET_DIR per worktree".into(), content: "Set CARGO_TARGET_DIR.".into(), paths: vec!["crates/**".into()] }), None,
            |_| assert!(std::fs::read_to_string(&pitfalls_path).unwrap().contains("Isolate CARGO_TARGET_DIR per worktree")),
            |_| assert!(!pitfalls_path.exists(), "undo must remove newly-created pitfalls.md"),
        );
        verify_idempotent_and_undo(
            &mut hub, &events, mk_fix("principle", FixTarget::LinkPrinciple { repo: "storefront".into(), rel_path: "DESIGN.md".into(), title: "Design Rules".into() }), None,
            |h| assert_eq!(h.store.principles("demo").entries.len(), 1),
            |h| assert!(h.store.principles("demo").entries.is_empty()),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_diagnostic_recomputes_on_failed_thread_and_respects_dismiss() {
        let (mut hub, _events, dir, _repo) = test_hub("recompute-dismiss");
        let slug = "demo";
        let tid = "t-0001";
        let t = ThreadMeta {
            id: tid.into(),
            title: "Setup worktree".into(),
            state: ThreadState::Failed {
                why: format!("{} vitest: command not found", crate::model::SETUP_FAILED),
                retry: None,
            },
            prepared: false,
            workspace: Workspace::Worktree { repo: "storefront".into(), branch: "b".into(), base: "main".into(), base_oid: None },
            ..Default::default()
        };
        hub.projects.get_mut(slug).unwrap().threads.insert(tid.into(), t);
        let setup_log = hub.store.setup_log(slug, tid);
        std::fs::create_dir_all(setup_log.parent().unwrap()).unwrap();
        std::fs::write(&setup_log, "sh: vitest: command not found\n").unwrap();

        hub.recompute_diagnostics(slug);
        let diag = hub.projects.get(slug).unwrap().diagnostics.get(tid).cloned().expect("expected diagnostic");
        assert_eq!(diag.fixes.len(), 1);

        hub.handle_diagnostic_op(slug, DiagnosticOp::Dismiss { tid: tid.into(), failure_sig: diag.failure_sig });
        assert!(!hub.projects.get(slug).unwrap().diagnostics.contains_key(tid));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_diagnostic_undo_preserves_unrelated_writes_after_apply() {
        let (mut hub, events, dir, _repo) = test_hub("surgical-undo");
        let slug = "demo";

        // 1. SetupCmd: Apply `npm ci`, then unrelated edit appends `cargo check`, then Undo removes ONLY `npm ci`.
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(mk_fix("setup", FixTarget::SetupCmd { repo: "storefront".into(), command: "npm ci".into() })), resume: false, friction_entry: None });
        let (undo_s, _, _) = last_applied(&events);
        {
            let p = hub.projects.get_mut(slug).unwrap();
            p.meta.repos[0].setup_cmd = "npm ci && cargo check".into();
            hub.store.save_project(&p.meta).unwrap();
        }
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo_s.clone()), restore_friction: None });
        assert_eq!(hub.store.load_project(slug).unwrap().repos[0].setup_cmd, "cargo check");
        // Second undo when already gone refuses without clobbering `cargo check`.
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo_s), restore_friction: None });
        assert_eq!(hub.store.load_project(slug).unwrap().repos[0].setup_cmd, "cargo check");

        // 2. Instructions: Apply rule A, unrelated write appends rule B, Undo removes ONLY rule A.
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(mk_fix("i", FixTarget::InstructionsAppend { rule: "Rule A".into() })), resume: false, friction_entry: None });
        let (undo_i, _, _) = last_applied(&events);
        let cur_i = hub.store.instructions(slug);
        hub.store.save_instructions(slug, &format!("{cur_i}- Rule B\n")).unwrap();
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo_i), restore_friction: None });
        let after_i = hub.store.instructions(slug);
        assert!(!after_i.contains("Rule A") && after_i.contains("Rule B"), "after_i={after_i:?}");

        // 3. MemoryPitfall: Apply pitfall A (creating pitfalls.md), thread writes pitfall B + decisions.md C, Undo keeps B & C!
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(mk_fix("p", FixTarget::MemoryPitfall { title: "Pitfall A".into(), content: "Body A".into(), paths: vec![] })), resume: false, friction_entry: None });
        let (undo_m, _, _) = last_applied(&events);
        let mem = hub.memory(slug);
        mem.remember_with_meta("pitfalls.md", "Pitfall B", "Body B", MemoryKind::Pitfall, SectionMeta::default(), 200).unwrap();
        mem.remember_with_meta("decisions.md", "Decision C", "Body C", MemoryKind::Decision, SectionMeta::default(), 201).unwrap();
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo_m), restore_friction: None });
        let pit_after = mem.read("pitfalls.md");
        let idx_after = mem.index();
        assert!(!pit_after.contains("Pitfall A") && pit_after.contains("Pitfall B"), "pit_after={pit_after:?}");
        assert!(idx_after.contains("Pitfall B") && idx_after.contains("Decision C"), "idx_after={idx_after:?}");

        // 4. Principles: Apply DESIGN.md link, user adds product.md, Undo removes ONLY DESIGN.md.
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(mk_fix("pr", FixTarget::LinkPrinciple { repo: "storefront".into(), rel_path: "DESIGN.md".into(), title: "Design Rules".into() })), resume: false, friction_entry: None });
        let (undo_p, _, _) = last_applied(&events);
        hub.handle_principles_op(slug, crate::principles::PrinciplesOp::SaveProjectDoc { file: "product.md".into(), title: "Product".into(), content: "- Keep calm\n".into(), always_inject: true });
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo_p), restore_friction: None });
        let entries = hub.store.principles(slug).entries;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "Product");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_diagnostic_already_applied_preserves_friction_undo_and_failure_reemits_friction() {
        let (mut hub, events, dir, _repo) = test_hub("friction-undo-reemit");
        let slug = "demo";
        let note = FrictionEntry { ts: 10, thread: "t-0001".into(), turn: 1, what: "vitest missing".into(), evidence: "node_modules".into() };
        hub.store.append_friction(slug, std::slice::from_ref(&note)).unwrap();
        // Pre-apply npm ci so the 1-click apply hits `already_applied == true`.
        {
            let p = hub.projects.get_mut(slug).unwrap();
            p.meta.repos[0].setup_cmd = "npm ci".into();
            hub.store.save_project(&p.meta).unwrap();
        }
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(mk_fix("s", FixTarget::SetupCmd { repo: "storefront".into(), command: "npm ci".into() })), resume: false, friction_entry: Some(note.clone()) });
        let (undo, rf, already) = last_applied(&events);
        assert!(already && undo == DiagnosticUndo::None && rf.as_ref() == Some(&note));
        assert!(hub.store.friction(slug).is_empty());
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo), restore_friction: rf });
        assert_eq!(hub.store.friction(slug), vec![note.clone()]);
        assert_eq!(hub.store.load_project(slug).unwrap().repos[0].setup_cmd, "npm ci");

        // Failure case: instructions.md at INSTRUCTIONS_LIMIT -> apply fails and re-emits Friction with `note`.
        hub.store.save_instructions(slug, &"x".repeat(crate::model::INSTRUCTIONS_LIMIT)).unwrap();
        let before_len = events.lock().unwrap().len();
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(mk_fix("i", FixTarget::InstructionsAppend { rule: "Too long rule".into() })), resume: false, friction_entry: Some(note.clone()) });
        let saw_reemit = events.lock().unwrap()[before_len..].iter().any(|e| matches!(e, UiEvent::Friction { entries, .. } if entries == std::slice::from_ref(&note)));
        assert!(saw_reemit, "failed apply must re-emit UiEvent::Friction so optimistic UI removal rolls back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_diagnostic_per_thread_ai_seq_and_zero_fix_preservation() {
        let (mut hub, _events, dir, _repo) = test_hub("per-thread-ai");
        let slug = "demo";
        for (tid, title) in [("t-0001", "First"), ("t-0002", "Second")] {
            let t = ThreadMeta {
                id: tid.into(), title: title.into(), state: ThreadState::Failed { why: "boom".into(), retry: None },
                prepared: true, workspace: Workspace::Worktree { repo: "storefront".into(), branch: "b".into(), base: "main".into(), base_oid: None },
                ..Default::default()
            };
            hub.projects.get_mut(slug).unwrap().threads.insert(tid.into(), t);
        }
        {
            let p = hub.projects.get_mut(slug).unwrap();
            p.diagnostic_ai_seq.insert("t-0001".into(), 1);
            p.diagnostic_ai_seq.insert("t-0002".into(), 1);
            p.ai_diagnostics.insert("t-0001".into(), ThreadDiagnostic { tid: "t-0001".into(), tier: DiagnosticTier::Local, elapsed_ms: 0, fixes: vec![mk_fix("loc", FixTarget::InstructionsAppend { rule: "Local rule".into() })], ai_pending: true, ai_error: None, failure_sig: "Failed|boom|".into() });
            p.ai_diagnostics.insert("t-0002".into(), ThreadDiagnostic { tid: "t-0002".into(), tier: DiagnosticTier::Local, elapsed_ms: 0, fixes: vec![], ai_pending: true, ai_error: None, failure_sig: "Failed|boom|".into() });
        }
        let empty_end = TurnEnd { reason: loom_engine::EndReason::Completed, final_text: r#"{"fixes":[]}"#.into(), structured: None, usage: Default::default(), exit_code: Some(0) };
        hub.on_diagnostic_ai_done(slug, "t-0002", 1, "Failed|boom|".into(), 50, Ok(empty_end.clone()));
        hub.on_diagnostic_ai_done(slug, "t-0001", 1, "Failed|boom|".into(), 70, Ok(empty_end));
        let p = hub.projects.get(slug).unwrap();
        let d1 = p.diagnostics.get("t-0001").expect("t-0001 preserved");
        let d2 = p.diagnostics.get("t-0002").expect("t-0002 error shown");
        assert!(!d1.ai_pending && d1.fixes.len() == 1, "t-0001 must not stay pending and must preserve local fix");
        assert!(!d2.ai_pending && d2.ai_error.is_some(), "t-0002 empty AI result must show clear status instead of vanishing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_diagnostic_compound_setup_cmd_is_idempotent_and_undoable() {
        let (mut hub, events, dir, _repo) = test_hub("compound-setup");
        let fix = mk_fix("monorepo", FixTarget::SetupCmd { repo: "storefront".into(), command: "cd web && npm ci".into() });
        verify_idempotent_and_undo(
            &mut hub, &events, fix, None,
            |h| assert_eq!(h.store.load_project("demo").unwrap().repos[0].setup_cmd, "cd web && npm ci"),
            |h| assert_eq!(h.store.load_project("demo").unwrap().repos[0].setup_cmd, ""),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_diagnostic_stall_signature_is_stable_across_clock_advance_and_nudges_stalled_working_thread() {
        let dir = std::env::temp_dir().join(format!("loom-diag-stall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(Mutex::new(Vec::<UiEvent>::new()));
        let sink = events.clone();
        let clock = Arc::new(crate::clock::ManualClock::new(2_500));
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut opts = HubOptions::new(&dir, Box::new(move |e| sink.lock().unwrap().push(e)));
        opts.providers = Some(Vec::new());
        opts.clock = Some(clock.clone());
        opts.exclusive = false;
        let mut hub = Hub::new(opts, tx);
        hub.store.save_project(&Project { id: "p1".into(), slug: "demo".into(), name: "Demo".into(), ..Default::default() }).unwrap();
        hub.load_project("demo");

        let mk_working = |tid: &str| ThreadMeta { id: tid.into(), title: tid.into(), state: ThreadState::Working, prepared: true, ..Default::default() };
        let st1 = crate::stall::Stall { tid: "t-0001".into(), kind: crate::stall::StallKind::NoProgress, since: 1_000 };
        let st2 = crate::stall::Stall { tid: "t-0002".into(), kind: crate::stall::StallKind::PlannedWaitOverran { job: "build".into(), until: 2_000 }, since: 2_000 };
        {
            let p = hub.projects.get_mut("demo").unwrap();
            p.threads.insert("t-0001".into(), mk_working("t-0001"));
            p.threads.insert("t-0002".into(), mk_working("t-0002"));
            p.stalls.current.insert("t-0001".into(), st1.clone());
            p.stalls.current.insert("t-0002".into(), st2.clone());
            let sig1 = failure_signature(p.threads.get("t-0001").unwrap(), Some(&st1));
            let sig2 = failure_signature(p.threads.get("t-0002").unwrap(), Some(&st2));
            p.ai_diagnostics.insert("t-0001".into(), ThreadDiagnostic { tid: "t-0001".into(), tier: DiagnosticTier::Ai, elapsed_ms: 42, fixes: vec![mk_fix("ai", FixTarget::InstructionsAppend { rule: "Use --yes".into() })], ai_pending: false, ai_error: None, failure_sig: sig1 });
            p.dismissed_diagnostics.insert("t-0002".into(), sig2);
        }

        // Advance clock by 10 minutes: stall headline age changes ("25m" -> "35m"), but signature MUST stay stable (Safeguard #10).
        clock.advance(std::time::Duration::from_secs(600));
        hub.recompute_diagnostics("demo");
        {
            let p = hub.projects.get("demo").unwrap();
            assert_eq!(p.diagnostics.get("t-0001").map(|d| d.tier), Some(DiagnosticTier::Ai), "AI diagnosis must survive clock advance");
            assert!(!p.diagnostics.contains_key("t-0002"), "dismissed stalled thread must stay dismissed after clock advance");
        }

        // Safeguard #11: Apply & Resume on stalled Working thread (`StopTurn`) clears stall, nudges, and reports `resumed == true`.
        let fix = mk_fix("i", FixTarget::InstructionsAppend { rule: "Use --yes".into() });
        hub.handle_diagnostic_op("demo", DiagnosticOp::Apply { tid: Some("t-0001".into()), fix: Box::new(fix.clone()), resume: true, friction_entry: None });
        let resumed1 = events.lock().unwrap().iter().rev().find_map(|e| if let UiEvent::DiagnosticApplied { tid, resumed, .. } = e && tid.as_deref() == Some("t-0001") { Some(*resumed) } else { None });
        assert_eq!(resumed1, Some(true));
        assert!(!hub.projects.get("demo").unwrap().stalls.current.contains_key("t-0001"), "stall cleared on Apply & Resume");
        assert_ne!(hub.projects.get("demo").unwrap().threads.get("t-0001").unwrap().state.kind(), StateKind::Working);

        // PlannedWaitOverran (`nudge == None`) does NOT falsely claim `resumed == true`.
        hub.handle_diagnostic_op("demo", DiagnosticOp::Apply { tid: Some("t-0002".into()), fix: Box::new(fix), resume: true, friction_entry: None });
        let resumed2 = events.lock().unwrap().iter().rev().find_map(|e| if let UiEvent::DiagnosticApplied { tid, resumed, .. } = e && tid.as_deref() == Some("t-0002") { Some(*resumed) } else { None });
        assert_eq!(resumed2, Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_diagnostic_secondary_apply_keeps_primary_and_undo_clears_dismissal() {
        let (mut hub, events, dir, _repo) = test_hub("secondary-undo-dismiss");
        let slug = "demo";
        let tid = "t-0001";
        let t = ThreadMeta {
            id: tid.into(),
            title: "Build worktree".into(),
            state: ThreadState::Failed {
                why: format!("{} vitest: command not found; Blocking waiting for file lock CARGO_TARGET_DIR", crate::model::SETUP_FAILED),
                retry: None,
            },
            prepared: false,
            workspace: Workspace::Worktree { repo: "storefront".into(), branch: "b".into(), base: "main".into(), base_oid: None },
            ..Default::default()
        };
        hub.projects.get_mut(slug).unwrap().threads.insert(tid.into(), t);
        hub.recompute_diagnostics(slug);
        let initial = hub.projects.get(slug).unwrap().diagnostics.get(tid).cloned().expect("expected 2 fixes");
        assert_eq!(initial.fixes.len(), 2, "expected primary + secondary fix");
        let (primary, secondary) = (initial.fixes[0].clone(), initial.fixes[1].clone());

        // Apply secondary fix (`resume: false`, `tid: Some`) -> primary MUST stay visible!
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: Some(tid.into()), fix: Box::new(secondary), resume: false, friction_entry: None });
        let after_sec = hub.projects.get(slug).unwrap().diagnostics.get(tid).cloned().expect("primary must stay visible");
        assert_eq!(after_sec.fixes.len(), 1);
        assert_eq!(after_sec.fixes[0].id, primary.id);

        // Apply remaining primary fix (`resume: false`, `tid: Some`) -> card dismisses (0 fixes left).
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: Some(tid.into()), fix: Box::new(primary.clone()), resume: false, friction_entry: None });
        let (undo_primary, _, _) = last_applied(&events);
        assert!(!hub.projects.get(slug).unwrap().diagnostics.contains_key(tid), "0 remaining fixes dismisses card");

        // Undo primary with `tid: Some` -> clears dismissal and brings primary fix back!
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: Some(tid.into()), undo: Box::new(undo_primary), restore_friction: None });
        let restored = hub.projects.get(slug).unwrap().diagnostics.get(tid).cloned().expect("undo must clear dismissal and restore diagnostic");
        assert!(restored.fixes.iter().any(|f| f.id == primary.id));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_diagnostic_undo_refuses_when_added_entry_was_edited_after_apply() {
        let (mut hub, events, dir, _repo) = test_hub("undo-refuses-edited");
        let slug = "demo";

        // 1. Edit the added instruction line after Apply -> Undo must refuse and keep the edited line.
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(mk_fix("i", FixTarget::InstructionsAppend { rule: "Original rule".into() })), resume: false, friction_entry: None });
        let (undo_i, _, _) = last_applied(&events);
        hub.store.save_instructions(slug, "- Original rule (edited by user)\n").unwrap();
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo_i), restore_friction: None });
        assert_eq!(hub.store.instructions(slug), "- Original rule (edited by user)\n");

        // 2. Edit the added pitfall section body after Apply -> Undo must refuse and keep the edited section.
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(mk_fix("p", FixTarget::MemoryPitfall { title: "Edited pitfall".into(), content: "Original body".into(), paths: vec![] })), resume: false, friction_entry: None });
        let (undo_p, _, _) = last_applied(&events);
        let mem = hub.memory(slug);
        let cur = mem.read("pitfalls.md");
        mem.write_file("pitfalls.md", &cur.replace("Original body", "User refined body"), 300).unwrap();
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo_p), restore_friction: None });
        assert!(mem.read("pitfalls.md").contains("User refined body"), "Undo must refuse when added pitfall body changed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_diagnostic_pitfall_undo_preserves_non_h2_content_added_after_apply() {
        let (mut hub, events, dir, _repo) = test_hub("pitfall-non-h2");
        let slug = "demo";
        let pitfalls_path = hub.store.memory_dir(slug).join("pitfalls.md");
        assert!(!pitfalls_path.exists());

        // Apply creates pitfalls.md (`created_file = true`).
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply {
            tid: None,
            fix: Box::new(mk_fix("p1", FixTarget::MemoryPitfall { title: "Sandbox EPERM".into(), content: "Stay inside worktree.".into(), paths: vec![] })),
            resume: false,
            friction_entry: None,
        });
        let (undo_p, _, _) = last_applied(&events);
        let mem = hub.memory(slug);
        let after_apply = mem.read("pitfalls.md");
        // User adds preamble prose AND a trailing `# General notes` block outside any `## ` section.
        let edited = format!(
            "{}\n\n# General notes\nCheck setup.log before retrying.\n",
            after_apply.replacen("# Pitfalls\n", "# Pitfalls\n\nTeam preamble note outside any h2 section.\n", 1).trim_end()
        );
        mem.write_file("pitfalls.md", &edited, 400).unwrap();

        // Undo must remove ONLY `## Sandbox EPERM`, NOT delete pitfalls.md, and preserve all added non-h2 text (Safeguard #17).
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo_p), restore_friction: None });
        assert!(pitfalls_path.exists(), "pitfalls.md must not be deleted when non-h2 content was added");
        let after_undo = mem.read("pitfalls.md");
        assert!(!after_undo.contains("Sandbox EPERM"), "added pitfall must be removed: {after_undo:?}");
        assert!(after_undo.contains("Team preamble note outside any h2 section."), "preamble must survive: {after_undo:?}");
        assert!(after_undo.contains("# General notes\nCheck setup.log before retrying."), "trailing H1 note must survive: {after_undo:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_diagnostic_principle_undo_refuses_when_entry_changed_or_relinked() {
        let (mut hub, events, dir, _repo) = test_hub("principle-undo-guard");
        let slug = "demo";
        let link_fix = || mk_fix("pr", FixTarget::LinkPrinciple { repo: "storefront".into(), rel_path: "DESIGN.md".into(), title: "Design Rules".into() });

        // 1. Toggle `always_inject` after Apply -> Undo must refuse and preserve entry (Safeguard #19).
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(link_fix()), resume: false, friction_entry: None });
        let (undo1, _, _) = last_applied(&events);
        let id = hub.store.principles(slug).entries[0].id.clone();
        hub.handle_principles_op(slug, crate::principles::PrinciplesOp::SetAlwaysInject { id: id.clone(), always_inject: false });
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo1), restore_friction: None });
        let entries = hub.store.principles(slug).entries;
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].always_inject, "Undo must refuse after always_inject changed");

        // Reset for case 2: Edit digest after Apply -> Undo must refuse.
        hub.handle_principles_op(slug, crate::principles::PrinciplesOp::Remove { id });
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(link_fix()), resume: false, friction_entry: None });
        let (undo2, _, _) = last_applied(&events);
        let id2 = hub.store.principles(slug).entries[0].id.clone();
        hub.handle_principles_op(slug, crate::principles::PrinciplesOp::UpdateDigest { id: id2.clone(), title: Some("Custom Design".into()), digest: "Custom rules".into(), custom: true });
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo2), restore_friction: None });
        let entries = hub.store.principles(slug).entries;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "Custom Design");

        // Reset for case 3: Remove then re-link same file (even within the same second!) -> Undo must refuse.
        hub.handle_principles_op(slug, crate::principles::PrinciplesOp::Remove { id: id2 });
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(link_fix()), resume: false, friction_entry: None });
        let (undo3, _, _) = last_applied(&events);
        let id3 = hub.store.principles(slug).entries[0].id.clone();
        hub.handle_principles_op(slug, crate::principles::PrinciplesOp::Remove { id: id3 });
        hub.handle_principles_op(slug, crate::principles::PrinciplesOp::LinkRepoFile { repo: "storefront".into(), rel_path: "DESIGN.md".into(), title: Some("Design Rules".into()) });
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo3), restore_friction: None });
        assert_eq!(hub.store.principles(slug).entries.len(), 1, "Undo must refuse after remove + relink");

        // Reset for case 4: Re-link in place via LinkRepoFile -> Undo must refuse.
        let id4 = hub.store.principles(slug).entries[0].id.clone();
        hub.handle_principles_op(slug, crate::principles::PrinciplesOp::Remove { id: id4 });
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply { tid: None, fix: Box::new(link_fix()), resume: false, friction_entry: None });
        let (undo4, _, _) = last_applied(&events);
        hub.handle_principles_op(slug, crate::principles::PrinciplesOp::LinkRepoFile { repo: "storefront".into(), rel_path: "DESIGN.md".into(), title: None });
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo4), restore_friction: None });
        assert_eq!(hub.store.principles(slug).entries.len(), 1, "Undo must refuse after in-place relink");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hub_diagnostic_setup_cmd_undo_refuses_when_wrapped_after_apply() {
        let (mut hub, events, dir, _repo) = test_hub("setup-wrapped-undo");
        let slug = "demo";
        hub.handle_diagnostic_op(slug, DiagnosticOp::Apply {
            tid: None,
            fix: Box::new(mk_fix("setup", FixTarget::SetupCmd { repo: "storefront".into(), command: "npm ci".into() })),
            resume: false,
            friction_entry: None,
        });
        let (undo, _, _) = last_applied(&events);
        // User wraps `npm ci` into `cd web && npm ci` after Apply -> Undo MUST refuse (Safeguard #20).
        {
            let p = hub.projects.get_mut(slug).unwrap();
            p.meta.repos[0].setup_cmd = "cd web && npm ci".into();
            hub.store.save_project(&p.meta).unwrap();
        }
        hub.handle_diagnostic_op(slug, DiagnosticOp::Undo { tid: None, undo: Box::new(undo), restore_friction: None });
        assert_eq!(
            hub.store.load_project(slug).unwrap().repos[0].setup_cmd,
            "cd web && npm ci",
            "Undo must refuse and never leave dangling `cd web` when command was wrapped"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
