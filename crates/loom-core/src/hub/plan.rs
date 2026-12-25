//! The coordinator's plan: stored by the hub, rewritten by `update_plan` (guarded by revision)
//! or mutated deterministically by user actions in the Plan sheet, and pushed to the UI.

use super::*;
use loom_engine::{Effort, EndReason, Oneshot};

const PLAN_GOAL_SYSTEM: &str = "You write a concise, clear 1-2 sentence project Goal for Loom's Plan sheet. Respond with JSON matching the schema: {\"goal\": \"...\"}. Keep it plain-language, free of commit hashes, thread IDs, or file paths.";

const PLAN_GOAL_SCHEMA: &str = r#"{"type":"object","properties":{"goal":{"type":"string"}},"required":["goal"],"additionalProperties":false}"#;

const PLAN_SCAN_SYSTEM: &str = "You scan recent project conversation for genuinely unacted-on ideas or deferred thoughts. Respond with JSON matching the schema: {\"items\": [{\"title\": \"...\", \"provenance\": \"...\"}]}. Return an empty array if nothing new was mentioned. NEVER include any topic that: (1) already has an active, queued, or completed thread (including research or prototype threads) listed under Existing threads; (2) is already in To do, Loose threads, or Done; or (3) was settled or marked Won't do in Decisions.";

const PLAN_SCAN_SCHEMA: &str = r#"{"type":"object","properties":{"items":{"type":"array","items":{"type":"object","properties":{"title":{"type":"string"},"provenance":{"type":"string"}},"required":["title"],"additionalProperties":false}}},"required":["items"],"additionalProperties":false}"#;

impl Hub {
    /// Replace the plan when `expected_revision` (if supplied) still matches the stored
    /// `PlanMeta.revision`. Identical text changes nothing, so "Updated 12 minutes ago" stays true.
    pub(crate) fn update_plan_guarded(&mut self, slug: &str, markdown: &str, expected_revision: Option<u64>) -> String {
        let text = crate::plan::normalize(markdown);
        if text.chars().count() > crate::plan::PLAN_LIMIT {
            self.note(slug, format!("The coordinator's plan is longer than {} characters, so it was not saved.", crate::words::number(crate::plan::PLAN_LIMIT)));
            return "too long".into();
        }
        let (old, meta) = self.store.plan(slug);
        if let Some(expected) = expected_revision
            && meta.revision != expected
        {
            self.note(slug, "Skipped stale coordinator plan update because the plan changed while the coordinator ran.");
            return "stale revision".into();
        }
        if old.trim() == text {
            return "unchanged".into();
        }
        let meta = crate::plan::PlanMeta { updated_at: self.now(), revision: meta.revision + 1 };
        if let Err(e) = self.store.save_plan(slug, &text, meta) {
            self.note(slug, format!("Could not save the plan: {e}"));
            return format!("error: {e}");
        }
        self.emit_plan(slug);
        let (done, total) = crate::plan::PlanDocument::parse(&text).progress();
        let said = if total > 0 { format!("Coordinator updated the plan: {done} of {total} done") } else { "Coordinator updated the plan".to_owned() };
        self.emit(UiEvent::CoordOutcome { slug: slug.to_owned(), text: said });
        format!("plan revision {}", meta.revision)
    }

    /// Persist a user-initiated deterministic mutation to `plan.md`, bumping `PlanMeta.revision`
    /// so any in-flight Coordinator `update_plan` cannot clobber it. Echoes `applied_op` on success
    /// so the UI binds Undo to the exact Hub-confirmed revision.
    fn save_user_plan(&mut self, slug: &str, updated: &str, op_id: Option<u64>) -> bool {
        let text = crate::plan::normalize(updated);
        if text.chars().count() > crate::plan::PLAN_LIMIT {
            self.toast(format!("Plan is longer than {} characters, so it was not saved.", crate::words::number(crate::plan::PLAN_LIMIT)));
            self.emit_plan(slug);
            return false;
        }
        let (_, meta) = self.store.plan(slug);
        let next = crate::plan::PlanMeta { updated_at: self.now(), revision: meta.revision + 1 };
        if let Err(e) = self.store.save_plan(slug, &text, next) {
            self.toast(format!("Could not save the plan: {e}"));
            self.emit_plan(slug);
            return false;
        }
        self.emit_plan_with_op(slug, op_id);
        true
    }

    pub(crate) fn handle_plan_op(&mut self, slug: &str, op_id: u64, op: crate::plan::PlanOp) {
        use crate::plan::PlanOp;
        let op_tag = (op_id > 0).then_some(op_id);
        match op {
            PlanOp::EditGoal(goal) => self.edit_plan_goal(slug, &goal, op_tag),
            PlanOp::RefreshGoal => self.refresh_plan_goal(slug),
            PlanOp::ToggleStep(step_id) => self.toggle_plan_step(slug, &step_id, op_tag),
            PlanOp::AddStep(text) => self.add_plan_step(slug, &text, op_tag),
            PlanOp::AddLooseThread { title, provenance } => self.add_loose_thread(slug, &title, provenance.as_deref(), op_tag),
            PlanOp::StartStep(step_id) => self.start_plan_step(slug, &step_id),
            PlanOp::PromoteLooseThread(step_id) => self.promote_loose_thread(slug, &step_id, op_tag),
            PlanOp::ResolveLooseThread { step_id, reason } => self.resolve_loose_thread(slug, &step_id, reason.as_deref(), op_tag),
            PlanOp::ScanLooseThreads => self.scan_loose_threads(slug),
            PlanOp::Restore { markdown, expected_revision } => self.restore_plan(slug, &markdown, expected_revision),
        }
    }

    pub(crate) fn edit_plan_goal(&mut self, slug: &str, goal: &str, op_id: Option<u64>) {
        let (old, _) = self.store.plan(slug);
        if let Some(updated) = crate::plan::set_goal(&old, goal) {
            self.save_user_plan(slug, &updated, op_id);
        } else {
            self.emit_plan(slug);
        }
    }

    pub(crate) fn toggle_plan_step(&mut self, slug: &str, step_id: &str, op_id: Option<u64>) {
        let (old, _) = self.store.plan(slug);
        if let Some(updated) = crate::plan::toggle_step(&old, step_id) {
            self.save_user_plan(slug, &updated, op_id);
        } else {
            self.emit_plan(slug);
        }
    }

    pub(crate) fn add_plan_step(&mut self, slug: &str, text: &str, op_id: Option<u64>) {
        let (old, _) = self.store.plan(slug);
        if let Some(updated) = crate::plan::add_step(&old, text) {
            self.save_user_plan(slug, &updated, op_id);
        } else {
            self.emit_plan(slug);
        }
    }

    pub(crate) fn add_loose_thread(&mut self, slug: &str, title: &str, provenance: Option<&str>, op_id: Option<u64>) {
        let (old, _) = self.store.plan(slug);
        if let Some(updated) = crate::plan::add_loose_thread(&old, title, provenance) {
            if self.save_user_plan(slug, &updated, op_id) {
                let rev = self.store.plan(slug).1.revision;
                let label = format!("Parked \"{}\" in Plan", clip(title.trim(), 40));
                self.emit(UiEvent::PlanUndo { slug: slug.to_owned(), label, prev: old, revision: rev });
            }
        } else {
            self.emit_plan(slug);
        }
    }

    pub(crate) fn start_plan_step(&mut self, slug: &str, step_id: &str) {
        let (old, old_meta) = self.store.plan(slug);
        let doc = crate::plan::PlanDocument::parse(&old);
        let Some(step) = doc.steps().find(|s| s.id == step_id && !s.done) else {
            self.emit_plan(slug);
            return;
        };
        // Poka-yoke: never spawn a thread for any step that already names an `@thread` (live or
        // missing/deleted), otherwise `link_step_thread` cannot relink it and repeated presses
        // would spawn unlimited duplicate threads.
        if let Some(existing_tid) = &step.thread {
            let msg = if self.projects.get(slug).is_some_and(|p| p.threads.contains_key(existing_tid)) {
                "This step already has a thread."
            } else {
                "This step already references a thread; remove or discuss it before starting a new one."
            };
            self.toast(msg);
            self.emit_plan(slug);
            return;
        }
        // Pre-flight check: verify linking will succeed within `PLAN_LIMIT` before calling
        // `create_thread`, so a near-limit plan can never spawn an unlinked, repeatable thread.
        let next_tid_probe = self.projects.get(slug).map(|p| format!("t-{:04}", p.meta.next_thread)).unwrap_or_else(|| "t-0001".to_owned());
        if crate::plan::link_step_thread(&old, step_id, &next_tid_probe).is_none() {
            self.toast("Could not start step: plan is too close to the character limit to link a thread.");
            self.emit_plan(slug);
            return;
        }
        let repo = self.projects.get(slug).and_then(|p| p.meta.repos.first().map(|r| r.name.clone()));
        let raw_title = step.shown_text().trim();
        let title = if raw_title.chars().count() > 64 {
            let cut: String = raw_title.chars().take(63).collect();
            format!("{}…", cut.trim_end())
        } else {
            raw_title.to_owned()
        };
        let prompt = format!("Work on this project plan step:\n\n{raw_title}");
        let mut nt = NewThread::new(&title, &prompt, ThreadOrigin::User);
        nt.repo = repo.as_deref();
        if let Some(tid) = self.create_thread(slug, nt) {
            let (current, cur_meta) = self.store.plan(slug);
            let saved = crate::plan::link_step_thread(&current, step_id, &tid).is_some_and(|updated| self.save_user_plan(slug, &updated, None));
            if !saved {
                // Roll back the unstarted queued thread so a failed plan save never leaves an
                // unlinked thread running or lets repeated Start presses spawn duplicates.
                if let Some(p) = self.projects.get_mut(slug) {
                    p.threads.remove(&tid);
                    p.rt.remove(&tid);
                    p.live.remove(&tid);
                }
                let _ = std::fs::remove_dir_all(self.store.thread_dir(slug, &tid));
                let cur_rev = self.store.plan(slug).1.revision;
                if cur_rev != old_meta.revision {
                    let _ = self.store.save_plan(slug, &old, crate::plan::PlanMeta { updated_at: self.now(), revision: cur_rev + 1 });
                    self.emit_plan(slug);
                }
                self.emit_threads(slug);
                return;
            }
            if cur_meta.revision != old_meta.revision && let Some(prev) = crate::plan::link_step_thread(&old, step_id, &tid) {
                let revision = self.store.plan(slug).1.revision;
                let label = format!("Pruned loose thread covered by \"{}\"", clip(&title, 44));
                self.emit(UiEvent::PlanUndo { slug: slug.to_owned(), label, prev, revision });
            }
            self.start_queued();
            self.toast(format!("Started thread for \"{}\"", clip(&title, 44)));
        }
    }

    pub(crate) fn promote_loose_thread(&mut self, slug: &str, step_id: &str, op_id: Option<u64>) {
        let (old, _) = self.store.plan(slug);
        if let Some(updated) = crate::plan::promote_loose_thread(&old, step_id) {
            self.save_user_plan(slug, &updated, op_id);
        } else {
            self.emit_plan(slug);
        }
    }

    pub(crate) fn resolve_loose_thread(&mut self, slug: &str, step_id: &str, reason: Option<&str>, op_id: Option<u64>) {
        let (old, _) = self.store.plan(slug);
        if let Some(updated) = crate::plan::resolve_loose_thread(&old, step_id, reason) {
            self.save_user_plan(slug, &updated, op_id);
        } else {
            self.emit_plan(slug);
        }
    }

    pub(crate) fn restore_plan(&mut self, slug: &str, markdown: &str, expected_revision: u64) {
        let (_, meta) = self.store.plan(slug);
        if meta.revision != expected_revision {
            self.toast("Could not undo: the plan changed since that edit.");
            self.emit_plan(slug);
            return;
        }
        self.save_user_plan(slug, markdown, None);
    }

    /// Ask the project's coordinator provider for an updated Goal proposal without touching
    /// `plan.md`. The UI renders an inline Accept/Discard preview before saving.
    pub(crate) fn refresh_plan_goal(&mut self, slug: &str) {
        let Some(choice) = self.eff_of(slug).map(|e| e.coordinator) else { return };
        let provider = match self.provider_for(&choice.provider) {
            Ok(p) => p,
            Err(why) => {
                self.emit(UiEvent::PlanGoalProposal { slug: slug.to_owned(), proposal: None, pending: false });
                self.toast(format!("Could not refresh Goal: {why}"));
                return;
            }
        };
        let (plan_text, _) = self.store.plan(slug);
        let project_goal = self.projects.get(slug).map(|p| p.meta.goal.clone()).unwrap_or_default();
        let recent_threads: Vec<String> = self
            .projects
            .get(slug)
            .map(|p| {
                let mut ts: Vec<&ThreadMeta> = p.threads.values().collect();
                ts.sort_by_key(|t| std::cmp::Reverse(t.updated));
                ts.into_iter().take(8).map(|t| format!("- {} ({:?})", t.title, t.display_state())).collect()
            })
            .unwrap_or_default();
        let prompt = format!(
            "Project goal: {project_goal}\n\nCurrent plan:\n{plan_text}\n\nRecent threads:\n{}\n\nPropose a fresh 1-2 sentence ## Goal reflecting the project's current direction.",
            recent_threads.join("\n")
        );
        let dir = self.store.project_dir(slug).join("coordinator");
        let _ = self.store.fs().create_dir_all(&dir);
        let sys_file = dir.join("plan-goal-system.md");
        let _ = self.store.write_atomic(&sys_file, PLAN_GOAL_SYSTEM.as_bytes());
        let spec = Oneshot {
            cwd: dir,
            prompt,
            system_prompt_file: Some(sys_file),
            json_schema: Some(PLAN_GOAL_SCHEMA.to_owned()),
            model: choice.model,
            effort: Some(Effort::Low),
            tools: Vec::new(),
            max_tool_turns: None,
            env: vec![("LOOM_ROLE".into(), "plan_goal".into()), ("LOOM_PROJECT".into(), slug.to_owned())],
            max_budget_usd: self.cfg.max_budget_usd,
            timeout_secs: self.cfg.coordinator_timeout_secs,
        };
        self.emit(UiEvent::PlanGoalProposal { slug: slug.to_owned(), proposal: None, pending: true });
        let tx = self.tx.clone();
        let s = slug.to_owned();
        let (tx_err, s_err) = (tx.clone(), s.clone());
        if let Err(e) = std::thread::Builder::new().name(format!("loom-plan-goal-{slug}")).spawn(move || {
            let result = provider.oneshot(&spec, &mut |_| {}, &mut |_| {}).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::PlanGoalRefreshed { slug: s, result });
        }) {
            let _ = tx_err.send(HubMsg::PlanGoalRefreshed { slug: s_err, result: Err(format!("Failed to spawn plan goal thread: {e}")) });
        }
    }

    pub(crate) fn on_plan_goal_refreshed(&mut self, slug: &str, result: Result<TurnEnd, String>) {
        let proposed = match result {
            Ok(end) if matches!(end.reason, EndReason::Completed) => {
                let parsed = end
                    .structured
                    .as_ref()
                    .and_then(|v| v.get("goal").and_then(serde_json::Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        let t = end.final_text.trim();
                        serde_json::from_str::<serde_json::Value>(t)
                            .ok()
                            .and_then(|v| v.get("goal").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned))
                    });
                if parsed.is_none() {
                    self.toast("Goal refresh returned an unexpected response.");
                }
                parsed
            }
            Ok(end) => {
                self.toast(format!("Goal refresh did not complete ({:?}).", end.reason));
                None
            }
            Err(e) => {
                self.toast(format!("Goal refresh failed: {}", clip(&e, 120)));
                None
            }
        };
        self.emit(UiEvent::PlanGoalProposal { slug: slug.to_owned(), proposal: proposed, pending: false });
    }

    /// Scan recent Coordinator conversation for unacted-on ideas and surface them under
    /// `## Loose threads`.
    pub(crate) fn scan_loose_threads(&mut self, slug: &str) {
        let Some(choice) = self.eff_of(slug).map(|e| e.coordinator) else { return };
        let provider = match self.provider_for(&choice.provider) {
            Ok(p) => p,
            Err(why) => {
                self.emit(UiEvent::PlanScanState { slug: slug.to_owned(), pending: false });
                self.toast(format!("Could not scan chat: {why}"));
                return;
            }
        };
        let (plan_text, _) = self.store.plan(slug);
        let (chat_lines, thread_lines) = self
            .projects
            .get(slug)
            .map(|p| {
                let chat: Vec<String> = p.conv.iter().rev().filter_map(|e| if let ConvBody::User { text, .. } = &e.body { Some(format!("User: {}", clip(text.trim(), 240))) } else { None }).take(20).collect::<Vec<_>>().into_iter().rev().collect();
                (chat, format_threads_for_scan(p.threads.values()))
            })
            .unwrap_or_default();
        if chat_lines.is_empty() {
            self.emit(UiEvent::PlanScanState { slug: slug.to_owned(), pending: false });
            self.toast("No recent chat messages to scan.");
            return;
        }
        let plan_block = if plan_text.trim().is_empty() { "(empty)" } else { plan_text.trim() };
        let threads_block = if thread_lines.is_empty() { "(none)".to_owned() } else { thread_lines.join("\n") };
        let prompt = format!(
            "Current plan (To do, Loose threads, Done, Decisions — do NOT repeat any of these):\n{plan_block}\n\nExisting threads (active, queued, and completed — NEVER resurface topics covered by these threads):\n{threads_block}\n\nRecent user messages:\n{}\n\nList only genuinely unacted-on ideas not covered by any existing thread, plan step, Done item, or Decision.",
            chat_lines.join("\n")
        );
        let dir = self.store.project_dir(slug).join("coordinator");
        let _ = self.store.fs().create_dir_all(&dir);
        let sys_file = dir.join("plan-scan-system.md");
        let _ = self.store.write_atomic(&sys_file, PLAN_SCAN_SYSTEM.as_bytes());
        let spec = Oneshot {
            cwd: dir,
            prompt,
            system_prompt_file: Some(sys_file),
            json_schema: Some(PLAN_SCAN_SCHEMA.to_owned()),
            model: choice.model,
            effort: Some(Effort::Low),
            tools: Vec::new(),
            max_tool_turns: None,
            env: vec![("LOOM_ROLE".into(), "plan_scan".into()), ("LOOM_PROJECT".into(), slug.to_owned())],
            max_budget_usd: self.cfg.max_budget_usd,
            timeout_secs: self.cfg.coordinator_timeout_secs,
        };
        self.emit(UiEvent::PlanScanState { slug: slug.to_owned(), pending: true });
        let tx = self.tx.clone();
        let s = slug.to_owned();
        let (tx_err, s_err) = (tx.clone(), s.clone());
        if let Err(e) = std::thread::Builder::new().name(format!("loom-plan-scan-{slug}")).spawn(move || {
            let result = provider.oneshot(&spec, &mut |_| {}, &mut |_| {}).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::PlanLooseScanned { slug: s, result });
        }) {
            let _ = tx_err.send(HubMsg::PlanLooseScanned { slug: s_err, result: Err(format!("Failed to spawn plan scan thread: {e}")) });
        }
    }

    pub(crate) fn on_plan_loose_scanned(&mut self, slug: &str, result: Result<TurnEnd, String>) {
        self.emit(UiEvent::PlanScanState { slug: slug.to_owned(), pending: false });
        let raw_val = match result {
            Ok(end) if matches!(end.reason, EndReason::Completed) => end.structured.or_else(|| serde_json::from_str::<serde_json::Value>(end.final_text.trim()).ok()),
            Ok(end) => {
                self.toast(format!("Chat scan did not complete ({:?}).", end.reason));
                return;
            }
            Err(e) => {
                self.toast(format!("Chat scan failed: {}", clip(&e, 120)));
                return;
            }
        };
        let thread_pairs: Vec<(String, String)> = self.projects.get(slug).map(|p| p.threads.values().map(|t| (t.id.clone(), t.title.clone())).collect()).unwrap_or_default();
        let thread_refs: Vec<(&str, &str)> = thread_pairs.iter().map(|(id, title)| (id.as_str(), title.as_str())).collect();
        let orig_plan = self.store.plan(slug).0;
        let (pruned_plan, pruned) = crate::plan::prune_loose_threads(&orig_plan, &thread_refs, true);
        let mut current = pruned_plan.unwrap_or_else(|| orig_plan.clone());
        let mut added = 0usize;
        for item in raw_val.as_ref().and_then(|v| v.get("items").and_then(serde_json::Value::as_array)).into_iter().flatten() {
            let Some(title) = item.get("title").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue };
            let prov = item.get("provenance").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            if !crate::plan::is_loose_thread_already_tracked(&current, title, prov, &thread_refs)
                && let Some(next) = crate::plan::add_loose_thread(&current, title, prov)
            {
                current = next;
                added += 1;
            }
        }
        if added > 0 || pruned > 0 {
            if self.save_user_plan(slug, &current, None) {
                let msg = match (added, pruned) {
                    (a, p) if a > 0 && p > 0 => format!("Recalled {} and pruned {} already tracked.", crate::words::plural(a, "loose thread"), p),
                    (a, _) if a > 0 => format!("Recalled {} from chat.", crate::words::plural(a, "loose thread")),
                    (_, p) => format!("Pruned {} already tracked.", crate::words::plural(p, "loose thread")),
                };
                self.toast(msg.clone());
                if pruned > 0 {
                    let rev = self.store.plan(slug).1.revision;
                    self.emit(UiEvent::PlanUndo { slug: slug.to_owned(), label: msg, prev: orig_plan, revision: rev });
                }
            }
        } else {
            self.toast("No new loose threads found in recent chat.");
        }
    }

    /// Two-phase Loom Constellation synthesis:
    /// - Phase 1 (<10 ms local): extract ranked [`crate::ideas::ProjectSignal`]s from Memory hubs,
    ///   pitfalls, decisions & rejected alternatives, `friction.jsonl`, `pipeline.jsonl`, and last
    ///   15 landed threads, emitting immediately so the left column renders at 0 ms. Brand-new
    ///   0-thread projects with no local context return ColdStart starter sparks at 0 tokens.
    /// - Phase 2 (background): run one tool-free `Effort::Medium` Oneshot across the 4 Creative
    ///   Lenses and emit validated lineage strands.
    fn emit_ideas_err(&self, slug: &str, mode: crate::ideas::SynthMode, signals: Vec<crate::ideas::ProjectSignal>, error: String) {
        self.emit(UiEvent::ProactiveIdeas { slug: slug.to_owned(), mode, pending: false, signals, ideas: None, starters: Vec::new(), error: Some(error) });
    }

    pub(crate) fn proactive_ideas(&mut self, slug: &str, mode: crate::ideas::SynthMode) {
        let Some(p) = self.projects.get(slug) else { return };
        if p.meta.status != ProjectStatus::Active {
            self.emit_ideas_err(slug, mode, Vec::new(), "Project is paused.".into());
            return;
        }
        if p.proactive_ideas_pending && matches!(mode, crate::ideas::SynthMode::Default) {
            return;
        }
        let (has_threads, has_chat, proj_name, proj_goal, has_repos) = (
            !p.threads.is_empty(),
            p.conv.iter().any(|e| matches!(&e.body, ConvBody::User { .. } | ConvBody::Coordinator { .. })),
            p.meta.name.clone(),
            p.meta.goal.clone(),
            !p.meta.repos.is_empty(),
        );
        let Some(eff) = self.eff_of(slug) else { return };
        let mem = eff.memory_enabled.then(|| self.memory(slug));
        let signals = self.projects.get(slug).map(|p| crate::ideas::extract_project_signals(mem.as_ref(), &self.store.friction(slug), &self.store.pipeline(slug), p.threads.values())).unwrap_or_default();
        let (plan_text, _) = self.store.plan(slug);
        if !has_threads && signals.is_empty() && plan_text.trim().is_empty() && !has_chat && matches!(mode, crate::ideas::SynthMode::Default) {
            let starters = crate::ideas::starter_sparks(&proj_name, &proj_goal, has_repos);
            self.emit(UiEvent::ProactiveIdeas { slug: slug.to_owned(), mode, pending: false, signals, ideas: Some(Vec::new()), starters, error: None });
            return;
        }
        let choice = eff.coordinator;
        let provider = match self.provider_for(&choice.provider) {
            Ok(p) => p,
            Err(why) => { self.emit_ideas_err(slug, mode, signals, why); return; }
        };
        self.spawn_constellation_oneshot(slug, provider, choice.model, eff.memory_enabled, mode, signals, &plan_text);
    }

    #[expect(clippy::too_many_arguments, reason = "spawns the background Effort::Medium Constellation oneshot")]
    fn spawn_constellation_oneshot(&mut self, slug: &str, provider: Arc<dyn Provider>, model: String, memory_enabled: bool, mode: crate::ideas::SynthMode, signals: Vec<crate::ideas::ProjectSignal>, plan_text: &str) {
        let prompt = self.build_constellation_digest(slug, memory_enabled, &signals, plan_text, &mode);
        let dir = self.store.project_dir(slug).join("coordinator");
        let _ = self.store.fs().create_dir_all(&dir);
        let sys_file = dir.join("proactive-ideas-system.md");
        let _ = self.store.write_atomic(&sys_file, crate::ideas::CONSTELLATION_SYSTEM.as_bytes());
        let spec = Oneshot {
            cwd: dir, prompt, system_prompt_file: Some(sys_file), json_schema: Some(crate::ideas::CONSTELLATION_SCHEMA.to_owned()),
            model, effort: Some(Effort::Medium), tools: Vec::new(), max_tool_turns: None,
            env: vec![("LOOM_ROLE".into(), "proactive_ideas".into()), ("LOOM_PROJECT".into(), slug.to_owned())],
            max_budget_usd: self.cfg.max_budget_usd, timeout_secs: self.cfg.coordinator_timeout_secs,
        };
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.proactive_ideas_pending = true;
        p.proactive_ideas_gen = p.proactive_ideas_gen.wrapping_add(1);
        let seq = p.proactive_ideas_gen;
        self.emit(UiEvent::ProactiveIdeas { slug: slug.to_owned(), mode: mode.clone(), pending: true, signals: signals.clone(), ideas: None, starters: Vec::new(), error: None });
        let (tx, s) = (self.tx.clone(), slug.to_owned());
        let (tx_err, s_err, mode_err, sigs_err) = (tx.clone(), s.clone(), mode.clone(), signals.clone());
        if let Err(e) = std::thread::Builder::new().name(format!("loom-proactive-ideas-{slug}")).spawn(move || {
            let result = provider.oneshot(&spec, &mut |_| {}, &mut |_| {}).map_err(|e| format!("{e:#}"));
            let _ = tx.send(HubMsg::ProactiveIdeasDone { slug: s, seq, mode, signals, result });
        }) {
            let _ = tx_err.send(HubMsg::ProactiveIdeasDone { slug: s_err, seq, mode: mode_err, signals: sigs_err, result: Err(format!("Failed to spawn proactive ideas thread: {e}")) });
        }
    }

    /// Persist or undo a dismissed Ideas title in `projects/<slug>/ideas_dismissed.json` (capped at 50)
    /// and record (or revert) the matching `Dismissed` telemetry event in `ideas_outcomes.jsonl`.
    pub(crate) fn dismiss_idea(&mut self, slug: &str, title: &str, undo: bool) {
        let clean = title.trim();
        if !self.projects.contains_key(slug) || clean.is_empty() { return; }
        let mut list = self.store.ideas_dismissed(slug);
        list.retain(|t| !t.eq_ignore_ascii_case(clean));
        if !undo { list.insert(0, clean.to_owned()); list.truncate(50); }
        let _ = self.store.save_ideas_dismissed(slug, &list);
        if undo {
            let _ = self.store.undo_last_dismissed_idea_outcome(slug, clean);
        } else if let Some(lineage) = self.lookup_idea_lineage(slug, clean) {
            let ev = crate::ideas::IdeaOutcomeEvent {
                ts: self.now(),
                event: crate::ideas::IdeaOutcomeKind::Dismissed,
                lens: lineage.lens,
                signal_kinds: lineage.signal_kinds,
                thread: None,
                title: Some(clean.to_owned()),
            };
            let _ = self.store.append_ideas_outcomes(slug, &[ev]);
        }
    }

    fn record_ideas_shown(&mut self, slug: &str, ideas: &[ProactiveIdea], signals: &[crate::ideas::ProjectSignal]) {
        if ideas.is_empty() { return; }
        let now = self.now();
        let mut events = Vec::with_capacity(ideas.len());
        let mut lineages = Vec::with_capacity(ideas.len());
        for idea in ideas {
            let signal_kinds = crate::ideas::signal_kinds_for_idea(idea, signals);
            let lineage = crate::ideas::IdeaLineage { lens: idea.lens, signal_kinds: signal_kinds.clone(), landed_recorded: false };
            lineages.push((idea.title.trim().to_ascii_lowercase(), lineage));
            events.push(crate::ideas::IdeaOutcomeEvent {
                ts: now,
                event: crate::ideas::IdeaOutcomeKind::Shown,
                lens: idea.lens,
                signal_kinds,
                thread: None,
                title: Some(idea.title.trim().to_owned()),
            });
        }
        if let Some(p) = self.projects.get_mut(slug) {
            for (key, lin) in lineages {
                if !key.is_empty() {
                    p.shown_idea_lineage.insert(key, lin);
                }
            }
        }
        let _ = self.store.append_ideas_outcomes(slug, &events);
    }

    pub(crate) fn lookup_idea_lineage(&self, slug: &str, title: &str) -> Option<crate::ideas::IdeaLineage> {
        let key = title.trim().to_ascii_lowercase();
        if key.is_empty() { return None; }
        if let Some(lin) = self.projects.get(slug).and_then(|p| p.shown_idea_lineage.get(&key)) {
            return Some(lin.clone());
        }
        self.store.ideas_outcomes(slug).into_iter().rev().find_map(|e| {
            (e.event == crate::ideas::IdeaOutcomeKind::Shown
                && e.title.as_deref().is_some_and(|t| t.trim().eq_ignore_ascii_case(&key)))
            .then_some(crate::ideas::IdeaLineage { lens: e.lens, signal_kinds: e.signal_kinds, landed_recorded: false })
        })
    }

    pub(crate) fn take_shown_idea_lineage(&mut self, slug: &str, title: &str) -> Option<crate::ideas::IdeaLineage> {
        let key = title.trim().to_ascii_lowercase();
        if key.is_empty() { return None; }
        if let Some(lin) = self.projects.get_mut(slug).and_then(|p| p.shown_idea_lineage.remove(&key)) {
            return Some(lin);
        }
        self.store.ideas_outcomes(slug).into_iter().rev().find_map(|e| {
            (e.event == crate::ideas::IdeaOutcomeKind::Shown
                && e.title.as_deref().is_some_and(|t| t.trim().eq_ignore_ascii_case(&key)))
            .then_some(crate::ideas::IdeaLineage { lens: e.lens, signal_kinds: e.signal_kinds, landed_recorded: false })
        })
    }

    pub(crate) fn record_idea_launched(&self, slug: &str, tid: &str, title: &str, lineage: &crate::ideas::IdeaLineage) {
        let ev = crate::ideas::IdeaOutcomeEvent {
            ts: self.now(),
            event: crate::ideas::IdeaOutcomeKind::Launched,
            lens: lineage.lens,
            signal_kinds: lineage.signal_kinds.clone(),
            thread: Some(tid.to_owned()),
            title: Some(title.trim().to_owned()),
        };
        let _ = self.store.append_ideas_outcomes(slug, &[ev]);
    }

    /// Record a one-time `Landed` Idea outcome when a thread spawned from a Constellation Idea merges.
    pub(crate) fn record_idea_landed(&mut self, slug: &str, tid: &str) {
        let payload = {
            let Some(t) = self.thread_mut(slug, tid) else { return };
            let Some(lin) = t.idea_lineage.as_mut() else { return };
            if lin.landed_recorded { return; }
            lin.landed_recorded = true;
            (lin.lens, lin.signal_kinds.clone(), t.title.clone())
        };
        self.save_thread(slug, tid);
        let ev = crate::ideas::IdeaOutcomeEvent {
            ts: self.now(),
            event: crate::ideas::IdeaOutcomeKind::Landed,
            lens: payload.0,
            signal_kinds: payload.1,
            thread: Some(tid.to_owned()),
            title: Some(payload.2),
        };
        let _ = self.store.append_ideas_outcomes(slug, &[ev]);
    }

    fn build_constellation_digest(
        &self,
        slug: &str,
        memory_enabled: bool,
        signals: &[crate::ideas::ProjectSignal],
        plan_text: &str,
        mode: &crate::ideas::SynthMode,
    ) -> String {
        let memory_brief = if memory_enabled { self.memory(slug).brief_index(&[], crate::ideas::IDEAS_MEMORY_BUDGET) } else { String::new() };
        let doc = crate::plan::PlanDocument::parse(plan_text);
        let (plan_done, _) = crate::ideas::plan_done_and_decision_entries(&doc);
        let dismissed = self.store.ideas_dismissed(slug);
        let outcomes = self.store.ideas_outcomes(slug);
        let outcome_weights = crate::ideas::format_outcome_weights(&outcomes).unwrap_or_default();
        let (threads_block, chat_block) = self
            .projects
            .get(slug)
            .map(|p| {
                let threads = crate::ideas::format_threads_for_ideas(p.threads.values(), &plan_done);
                let chat: Vec<String> = p
                    .conv
                    .iter()
                    .rev()
                    .filter_map(|e| match &e.body {
                        ConvBody::User { text, .. } => Some(format!("User: {}", clip(text.trim(), 200))),
                        ConvBody::Coordinator { text, .. } if !text.trim().is_empty() => Some(format!("Coordinator: {}", clip(text.trim(), 200))),
                        ConvBody::Coordinator { .. } | ConvBody::System { .. } | ConvBody::ThreadCard { .. } | ConvBody::Suggestions(_)
                        | ConvBody::SafeguardsReceipt(_) | ConvBody::CheckSuggestions(_) | ConvBody::Proposal { .. } | ConvBody::RoutingProposal { .. }
                        | ConvBody::RouteChoice { .. } | ConvBody::DecisionReceipt { .. } | ConvBody::Outcome(_) | ConvBody::RemoteOp { .. } | ConvBody::ProjectQuery { .. }
                        | ConvBody::Local { .. } | ConvBody::Unknown(_) => None,
                    })
                    .take(12)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                let chat_s = if chat.is_empty() { "(none)".to_owned() } else { chat.join("\n") };
                (threads, chat_s)
            })
            .unwrap_or_else(|| ("(none)".to_owned(), "(none)".to_owned()));
        crate::ideas::build_synthesis_digest(&crate::ideas::DigestInput {
            slug,
            signals,
            memory_brief: &memory_brief,
            plan_text,
            dismissed: &dismissed,
            outcome_weights: &outcome_weights,
            threads_block: &threads_block,
            chat_block: &chat_block,
            mode,
        })
    }

    pub(crate) fn on_proactive_ideas_done(&mut self, slug: &str, seq: u64, mode: crate::ideas::SynthMode, signals: Vec<crate::ideas::ProjectSignal>, result: Result<TurnEnd, String>) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        if p.proactive_ideas_gen != seq { return; }
        p.proactive_ideas_pending = false;
        let raw = match result {
            Ok(end) if matches!(end.reason, EndReason::Completed) => end.structured.or_else(|| serde_json::from_str::<serde_json::Value>(end.final_text.trim()).ok()),
            Ok(end) => { self.emit_ideas_err(slug, mode, signals, format!("Ideas request did not complete ({:?}).", end.reason)); return; }
            Err(e) => { self.emit_ideas_err(slug, mode, signals, clip(&e, 140)); return; }
        };
        let Some(parsed) = raw.as_ref().and_then(|v| crate::ideas::parse_ideas(v, &mode)) else {
            self.emit_ideas_err(slug, mode, signals, "Ideas request returned an unexpected response.".into());
            return;
        };
        let dismissed = self.store.ideas_dismissed(slug);
        let (active_titles, has_threads, proj_name, proj_goal, has_repos) = self.projects.get(slug).map(|p| {
            let active: Vec<String> = p.threads.values().filter(|t| !matches!(t.display_state(), DisplayState::Done)).map(|t| t.title.clone()).collect();
            (active, !p.threads.is_empty(), p.meta.name.clone(), p.meta.goal.clone(), !p.meta.repos.is_empty())
        }).unwrap_or_default();
        let active_refs: Vec<&str> = active_titles.iter().map(String::as_str).collect();
        let max_items = match &mode {
            crate::ideas::SynthMode::WeaveCrossover(_) | crate::ideas::SynthMode::RemixIdea(_) => 1,
            crate::ideas::SynthMode::Default | crate::ideas::SynthMode::Steered(_) => crate::ideas::MAX_IDEAS,
        };
        let ideas = crate::ideas::filter_duplicate_ideas(parsed, &active_refs, &dismissed, &signals, &mode, max_items);
        self.record_ideas_shown(slug, &ideas, &signals);
        let starters = if ideas.is_empty() && !has_threads && matches!(mode, crate::ideas::SynthMode::Default) { crate::ideas::starter_sparks(&proj_name, &proj_goal, has_repos) } else { Vec::new() };
        self.emit(UiEvent::ProactiveIdeas { slug: slug.to_owned(), mode, pending: false, signals, ideas: Some(ideas), starters, error: None });
    }

    /// Deterministically prune any `## Loose threads` item that matches a newly started thread,
    /// surfacing a toast and Plan Undo so accidental pruning is visible and reversible.
    pub(crate) fn prune_loose_threads_for_thread(&mut self, slug: &str, tid: &str, title: &str) {
        let (old, meta) = self.store.plan(slug);
        let (Some(updated), removed) = crate::plan::prune_loose_threads(&old, &[(tid, title)], false) else { return };
        let next_meta = crate::plan::PlanMeta { updated_at: self.now(), revision: meta.revision + 1 };
        if self.store.save_plan(slug, &updated, next_meta).is_ok() {
            self.emit_plan(slug);
            let label = format!("Pruned {} covered by \"{}\"", crate::words::plural(removed, "loose thread"), clip(title, 44));
            self.toast(format!("{label}."));
            self.emit(UiEvent::PlanUndo { slug: slug.to_owned(), label, prev: old, revision: next_meta.revision });
        }
    }

    pub(crate) fn emit_plan(&self, slug: &str) {
        self.emit_plan_with_op(slug, None);
    }

    fn emit_plan_with_op(&self, slug: &str, applied_op: Option<u64>) {
        let (text, meta) = self.store.plan(slug);
        self.emit(UiEvent::Plan { slug: slug.to_owned(), text, meta, applied_op });
    }

    /// Deterministically check off any open `plan.md` step tied to a landed thread so the
    /// coordinator's plan never stays stale after merges.
    pub(crate) fn prune_plan_for_thread(&mut self, slug: &str, tid: &str) {
        let (old, meta) = self.store.plan(slug);
        let Some(updated) = crate::plan::mark_thread_done(&old, tid) else { return };
        let next_meta = crate::plan::PlanMeta { updated_at: self.now(), revision: meta.revision + 1 };
        if self.store.save_plan(slug, &updated, next_meta).is_ok() {
            // Automatic landing check-off must not cause an in-flight Coordinator `update_plan`
            // to be rejected as stale; advance its baseline and re-prune `tid` if it writes.
            if let Some(run) = self.projects.get_mut(slug).and_then(|p| p.coord.as_mut())
                && run.plan_revision == meta.revision
            {
                run.plan_revision = next_meta.revision;
                if !run.pruned_tids.iter().any(|t| t == tid) {
                    run.pruned_tids.push(tid.to_owned());
                }
            }
            self.emit_plan(slug);
        }
    }

    /// Record a confirmed thread landing: prune its open item from `plan.md`, leave a quiet
    /// coordinator note, and notify sibling Auto-pilot threads that their base branch moved.
    pub(crate) fn on_thread_landed(&mut self, slug: &str, tid: &str, note: String) {
        self.rebased_threads.remove(&(slug.to_owned(), tid.to_owned()));
        let landed_repo_base = self
            .projects
            .get(slug)
            .and_then(|p| p.threads.get(tid))
            .and_then(|t| Some((t.repo()?.to_owned(), t.base()?.to_owned())));
        self.prune_plan_for_thread(slug, tid);
        self.record_idea_landed(slug, tid);
        if let Some(p) = self.projects.get_mut(slug) {
            crate::checkin::push_quiet_note(&mut p.checkin.quiet, tid.to_owned(), note);
        }
        self.save_checkin(slug);
        if let Some((repo, base)) = landed_repo_base {
            self.on_base_moved_for_siblings(slug, &repo, &base, Some(tid));
        }
    }
}

const PLAN_SCAN_MAX_THREADS: usize = 60;

fn format_thread_line(t: &ThreadMeta) -> String {
    let (kind, state) = (if t.kind() == ThreadKind::Code { "Code" } else { "Research" }, t.display_state().label());
    let summary = t.last_report.split_whitespace().collect::<Vec<_>>().join(" ");
    if summary.is_empty() { format!("- @{} [{kind}, {state}] {}", t.id, t.title) } else { format!("- @{} [{kind}, {state}] {} — {}", t.id, t.title, clip(&summary, 140)) }
}

fn format_threads_for_scan<'a>(threads: impl Iterator<Item = &'a ThreadMeta>) -> Vec<String> {
    let (mut active, mut done): (Vec<&ThreadMeta>, Vec<&ThreadMeta>) = threads.partition(|t| !matches!(t.display_state(), DisplayState::Done));
    active.sort_by_key(|t| std::cmp::Reverse(t.updated));
    done.sort_by_key(|t| std::cmp::Reverse(t.updated));
    active.into_iter().chain(done).take(PLAN_SCAN_MAX_THREADS).map(format_thread_line).collect()
}
