//! Pure-Rust Hub routing harvester: joins local thread telemetry on hourly `Hub::tick` and
//! every 5 closed threads, persisting `projects/<slug>/routing/{stats.json,catalog_seen.json,log.jsonl}`.

use super::{Hub, UiEvent};
use crate::model::{CardStatus, ConvBody, ProjectStatus, Settings, ThreadMeta, UsageRow};
use crate::routing::{
    self, HARVEST_CLOSED_THRESHOLD, HarvestTrigger, RoutingInspectorView, RoutingLogEntry,
    RoutingOp, ThreadInput, canonical_model_id, canonical_provider,
};
use std::collections::HashMap;

impl Hub {
    /// Sync live `self.probes` model catalogs into every loaded project's `routing/catalog_seen.json`.
    pub(crate) fn sync_routing_catalog(&mut self) {
        if self.probes.is_empty() {
            return;
        }
        let now = self.now();
        let slugs: Vec<String> = self
            .projects
            .iter()
            .filter(|(_, p)| p.meta.status == ProjectStatus::Active)
            .map(|(s, _)| s.clone())
            .collect();
        for slug in slugs {
            self.sync_project_routing_catalog(&slug, now);
        }
    }

    fn sync_project_routing_catalog(&self, slug: &str, now: i64) -> routing::CatalogSeen {
        let mut seen = self.store.routing_catalog_seen(slug);
        if self.probes.is_empty() {
            return seen;
        }
        let (changed, debuted) = seen.sync_probes(&self.probes, now);
        if changed {
            let _ = self.store.save_routing_catalog_seen(slug, &seen);
            for key in debuted {
                let _ = self.store.append_routing_log(
                    slug,
                    &RoutingLogEntry {
                        ts: now,
                        event: "catalog_model_debut".into(),
                        trigger: None,
                        partition: Some(key),
                        archetype: None,
                        thread: None,
                        detail: Some("14-day CatalogDebut exploration grace window started".into()),
                    },
                );
            }
        }
        seen
    }

    /// Track closed threads per project and trigger a pure-Rust harvest every 5 closed threads.
    pub(crate) fn on_thread_closed_for_routing(&mut self, slug: &str) {
        let should_harvest = {
            let Some(p) = self.projects.get_mut(slug) else { return };
            if p.meta.status != ProjectStatus::Active {
                return;
            }
            p.routing_closed_since_harvest = p.routing_closed_since_harvest.saturating_add(1);
            p.routing_closed_since_harvest >= HARVEST_CLOSED_THRESHOLD
        };
        if should_harvest {
            self.harvest_routing(slug, HarvestTrigger::ClosedBatch);
        }
    }

    /// React immediately when a project's effective thread model/provider changes in Settings.
    pub(crate) fn on_project_routing_changed(
        &mut self,
        slug: &str,
        prev: &Settings,
        next: &Settings,
    ) {
        let same_prov = canonical_provider(&prev.threads.provider) == canonical_provider(&next.threads.provider);
        let same_model = canonical_model_id(&prev.threads.model) == canonical_model_id(&next.threads.model);
        if !same_prov || !same_model {
            self.harvest_routing(slug, HarvestTrigger::ModelChanged);
        }
    }

    /// React when global default thread model/provider changes in Loom Settings.
    pub(crate) fn on_default_model_changed_for_routing(&mut self, slug: &str) {
        self.harvest_routing(slug, HarvestTrigger::ModelChanged);
    }

    /// Run the pure-Rust routing signal harvester for one project.
    ///
    /// Keeps `<routing_calibration>` byte-for-byte stable when no new threads were harvested and
    /// the active default model did not change (preserving Coordinator prompt caching).
    fn observe_unharvested_threads(
        &self,
        slug: &str,
        threads: &mut [ThreadMeta],
        stats: &mut routing::RoutingStats,
        catalog: &routing::CatalogSeen,
        now: i64,
        logs: &mut Vec<RoutingLogEntry>,
    ) -> u32 {
        threads.sort_by_key(|t| (t.updated, t.id.clone()));
        let mut usage_by_thread: HashMap<String, Vec<UsageRow>> = HashMap::new();
        for row in self.store.usage(slug) {
            if row.scope == "thread"
                && let Some(tid) = row.thread.clone()
            {
                usage_by_thread.entry(tid).or_default().push(row);
            }
        }
        for rows in usage_by_thread.values_mut() {
            rows.sort_by_key(|r| r.ts);
        }
        let mut harvested_now = 0u32;
        for t in threads.iter() {
            let rows = usage_by_thread.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
            if !routing::is_harvest_eligible(t, rows) || stats.harvested.contains_key(&t.id) {
                continue;
            }
            let advisor = self.store.advisor(slug, &t.id);
            let snippet = self.store.thread_prompt_snippet(slug, &t.id, 400);
            let input = ThreadInput { thread: t, usage_rows: rows, advisor: advisor.as_ref(), prompt_snippet: snippet.as_deref() };
            let (sig, mut t_logs) = stats.observe_thread(&input, catalog, now);
            if sig.is_some() {
                harvested_now += 1;
            }
            logs.append(&mut t_logs);
        }
        harvested_now
    }

    fn pick_new_routing_proposal(
        &self,
        slug: &str,
        stats: &mut routing::RoutingStats,
        catalog: &routing::CatalogSeen,
        eff_threads: &crate::model::AgentChoice,
        trigger: HarvestTrigger,
        logs: &mut Vec<RoutingLogEntry>,
    ) -> Option<routing::RoutingProposalCandidate> {
        let now = self.now();
        let rules_md = self.store.routing_rules(slug);
        let cand = routing::next_routing_proposal(stats, catalog, &eff_threads.provider, &eff_threads.model, &rules_md, now)?;
        let already_open = self.projects.get(slug).is_some_and(|p| {
            p.conv.iter().any(|e| matches!(&e.body, ConvBody::RoutingProposal { rule_key, status: CardStatus::Open, .. } if *rule_key == cand.rule_key))
        });
        if already_open {
            return None;
        }
        stats.proposed_at.insert(cand.rule_key.clone(), now);
        logs.push(RoutingLogEntry {
            ts: now,
            event: "proposal_emitted".into(),
            trigger: Some(trigger),
            partition: stats.active_partition.clone(),
            archetype: None,
            thread: None,
            detail: Some(cand.rule_key.clone()),
        });
        Some(cand)
    }

    pub(crate) fn harvest_routing(&mut self, slug: &str, trigger: HarvestTrigger) {
        let now = self.now();
        let (eff_threads, mut threads): (_, Vec<ThreadMeta>) = {
            let Some(p) = self.projects.get(slug) else { return };
            if p.meta.status != ProjectStatus::Active {
                return;
            }
            (self.eff(&p.meta).threads, p.threads.values().cloned().collect())
        };
        let catalog = self.sync_project_routing_catalog(slug, now);
        let mut stats = self.store.routing_stats(slug);
        if stats.version == 0 {
            stats.version = 1;
        }
        let (partition_changed, mut logs) = stats.ensure_active_partition(&eff_threads.provider, &eff_threads.model, now);
        let harvested_now = if stats.paused {
            0
        } else {
            self.observe_unharvested_threads(slug, &mut threads, &mut stats, &catalog, now, &mut logs)
        };
        let should_persist = harvested_now > 0 || partition_changed || trigger == HarvestTrigger::Manual;
        if should_persist {
            stats.cached_brief = routing::format_calibration_brief(&stats, &eff_threads.provider, &eff_threads.model, now);
            stats.last_harvested = now;
            let emitted_proposal = self.pick_new_routing_proposal(slug, &mut stats, &catalog, &eff_threads, trigger, &mut logs);
            let _ = self.store.save_routing_stats(slug, &stats);
            logs.push(RoutingLogEntry {
                ts: now,
                event: "harvest".into(),
                trigger: Some(trigger),
                partition: stats.active_partition.clone(),
                archetype: None,
                thread: None,
                detail: Some(format!("harvested={harvested_now} partition_changed={partition_changed}")),
            });
            for entry in &logs {
                let _ = self.store.append_routing_log(slug, entry);
            }
            if let Some(p) = self.projects.get_mut(slug) {
                p.routing_calibration = stats.cached_brief.clone();
                p.routing_closed_since_harvest = 0;
            }
            if let Some(cand) = emitted_proposal {
                self.conv_push(slug, ConvBody::RoutingProposal {
                    rule_key: cand.rule_key,
                    category: cand.kind,
                    evidence: cand.evidence,
                    text: cand.summary,
                    rule_line: cand.rule_line,
                    status: CardStatus::Open,
                });
            }
            self.emit_routing(slug);
        } else if trigger == HarvestTrigger::ClosedBatch
            && let Some(p) = self.projects.get_mut(slug)
        {
            p.routing_closed_since_harvest = 0;
        }
    }

    /// Apply or dismiss a `ConvBody::RoutingProposal` card (invoked via `Command::ApplyProposal`).
    pub(crate) fn apply_routing_proposal(&mut self, slug: &str, entry: u64, apply: bool) {
        let open = self
            .projects
            .get(slug)
            .and_then(|p| p.conv.iter().find(|e| e.n == entry))
            .and_then(|e| {
                if let ConvBody::RoutingProposal { rule_key, rule_line, status: CardStatus::Open, .. } = &e.body {
                    Some((rule_key.clone(), rule_line.clone()))
                } else {
                    None
                }
            });
        let Some((rule_key, rule_line)) = open else { return };
        let now = self.now();
        if apply {
            match self.store.append_routing_rule(slug, &rule_line, now) {
                Ok(rules) => {
                    if let Some(p) = self.projects.get_mut(slug) {
                        p.routing_rules = rules;
                    }
                    let _ = self.store.append_routing_log(
                        slug,
                        &RoutingLogEntry {
                            ts: now,
                            event: "proposal_applied".into(),
                            trigger: None,
                            partition: None,
                            archetype: None,
                            thread: None,
                            detail: Some(rule_key),
                        },
                    );
                }
                Err(e) => {
                    self.toast(format!("Could not save routing/rules.md: {e}"));
                    return;
                }
            }
            self.set_card(slug, entry, CardStatus::Applied);
        } else {
            let mut stats = self.store.routing_stats(slug);
            stats.dismiss_proposal(&rule_key, now);
            let _ = self.store.save_routing_stats(slug, &stats);
            let _ = self.store.append_routing_log(
                slug,
                &RoutingLogEntry {
                    ts: now,
                    event: "proposal_dismissed".into(),
                    trigger: None,
                    partition: None,
                    archetype: None,
                    thread: None,
                    detail: Some(format!("{rule_key} (30d cooldown)")),
                },
            );
            self.set_card(slug, entry, CardStatus::Dismissed);
        }
        self.emit_routing(slug);
    }

    fn undo_routing_rules(&mut self, slug: &str, now: i64) {
        match self.store.undo_routing_rules(slug) {
            Ok(Some(_)) => {
                let restored = self.store.routing_rules(slug);
                let mut undone_entries: Vec<(u64, String)> = Vec::new();
                if let Some(p) = self.projects.get_mut(slug) {
                    p.routing_rules = restored.clone();
                    for e in &p.conv {
                        if let ConvBody::RoutingProposal { rule_key, rule_line, status: CardStatus::Applied, .. } = &e.body
                            && !restored.lines().any(|l| l.trim() == rule_line.trim())
                        {
                            undone_entries.push((e.n, rule_key.clone()));
                        }
                    }
                }
                if !undone_entries.is_empty() {
                    let mut stats = self.store.routing_stats(slug);
                    for (entry_n, rkey) in &undone_entries {
                        self.set_card(slug, *entry_n, CardStatus::Undone);
                        stats.dismiss_proposal(rkey, now);
                    }
                    let _ = self.store.save_routing_stats(slug, &stats);
                }
                let _ = self.store.append_routing_log(slug, &RoutingLogEntry { ts: now, event: "rules_undone".into(), trigger: None, partition: None, archetype: None, thread: None, detail: None });
                self.emit_routing(slug);
                self.toast("Restored routing/rules.md");
            }
            Ok(None) => self.toast("Nothing to undo"),
            Err(e) => self.toast(format!("Undo failed: {e}")),
        }
    }

    fn undo_routing_proposal(&mut self, slug: &str, entry: u64, now: i64) {
        let applied = self.projects.get(slug).and_then(|p| p.conv.iter().find(|e| e.n == entry)).and_then(|e| {
            if let ConvBody::RoutingProposal { rule_key, rule_line, status: CardStatus::Applied, .. } = &e.body {
                Some((rule_key.clone(), rule_line.clone()))
            } else {
                None
            }
        });
        let Some((rule_key, rule_line)) = applied else { return };
        let current = self.store.routing_rules(slug);
        let next = routing::remove_rule_markdown(&current, &rule_line);
        if next == current {
            self.toast("Rule line was already edited or removed in routing/rules.md");
            return;
        }
        if let Err(e) = self.store.save_routing_rules(slug, &next, now) {
            self.toast(format!("Could not update routing/rules.md: {e}"));
            return;
        }
        if let Some(p) = self.projects.get_mut(slug) {
            p.routing_rules = next;
        }
        self.set_card(slug, entry, CardStatus::Undone);
        let mut stats = self.store.routing_stats(slug);
        stats.dismiss_proposal(&rule_key, now);
        let _ = self.store.save_routing_stats(slug, &stats);
        let _ = self.store.append_routing_log(slug, &RoutingLogEntry { ts: now, event: "proposal_undone".into(), trigger: None, partition: None, archetype: None, thread: None, detail: Some(rule_key) });
        self.emit_routing(slug);
        self.toast("Removed rule from routing/rules.md");
    }

    /// Handle Settings > Routing Inspector operations (`Pause`, `ResetModel`, `SaveRules`, `UndoRules`).
    pub(crate) fn handle_routing_op(&mut self, slug: &str, op: RoutingOp, key: Option<String>) {
        let now = self.now();
        let Some(eff_threads) = self.projects.get(slug).map(|p| self.eff(&p.meta).threads) else { return };
        match op {
            RoutingOp::SetPaused(paused) => {
                let mut stats = self.store.routing_stats(slug);
                stats.paused = paused;
                stats.cached_brief = routing::format_calibration_brief(&stats, &eff_threads.provider, &eff_threads.model, now);
                let _ = self.store.save_routing_stats(slug, &stats);
                let event = if paused { "calibration_paused" } else { "calibration_resumed" };
                let _ = self.store.append_routing_log(slug, &RoutingLogEntry { ts: now, event: event.into(), trigger: None, partition: stats.active_partition.clone(), archetype: None, thread: None, detail: None });
                if let Some(p) = self.projects.get_mut(slug) {
                    p.routing_calibration = stats.cached_brief.clone();
                }
                self.emit_routing(slug);
            }
            RoutingOp::ResetModel { provider, model } => {
                let mut stats = self.store.routing_stats(slug);
                stats.reset_model(&provider, &model, now);
                stats.cached_brief = routing::format_calibration_brief(&stats, &eff_threads.provider, &eff_threads.model, now);
                let _ = self.store.save_routing_stats(slug, &stats);
                let pkey = routing::partition_key(&canonical_provider(&provider), &canonical_model_id(&model));
                let _ = self.store.append_routing_log(slug, &RoutingLogEntry { ts: now, event: "model_reset".into(), trigger: None, partition: Some(pkey), archetype: None, thread: None, detail: None });
                if let Some(p) = self.projects.get_mut(slug) {
                    p.routing_calibration = stats.cached_brief.clone();
                }
                self.emit_routing(slug);
                self.toast(format!("Reset routing stats for {}", canonical_model_id(&model)));
            }
            RoutingOp::SaveRules(text) => {
                let r = self.store.save_routing_rules(slug, &text, now).map_err(|e| format!("Could not save routing/rules.md: {e}"));
                if r.is_ok() {
                    if let Some(p) = self.projects.get_mut(slug) {
                        p.routing_rules = text;
                    }
                    let _ = self.store.append_routing_log(slug, &RoutingLogEntry { ts: now, event: "rules_saved".into(), trigger: None, partition: None, archetype: None, thread: None, detail: None });
                    self.emit_routing(slug);
                } else if let Err(e) = &r {
                    self.toast(e.clone());
                }
                self.report_write(key, r);
            }
            RoutingOp::UndoRules => self.undo_routing_rules(slug, now),
            RoutingOp::UndoProposal { entry } => self.undo_routing_proposal(slug, entry, now),
            RoutingOp::ClearModelBackoff { model } => {
                if self.clear_model_backoff(&model) {
                    self.toast(format!("Cleared model pause for {}", canonical_model_id(&model)));
                }
                self.start_queued();
            }
        }
    }

    /// Emit the current live Settings > Routing Inspector view to the UI.
    pub(crate) fn emit_routing(&self, slug: &str) {
        let Some(p) = self.projects.get(slug) else { return };
        let eff = self.eff(&p.meta).threads;
        let now = self.now();
        let stats = self.store.routing_stats(slug);
        let brief = if stats.paused {
            String::new()
        } else if !stats.cached_brief.is_empty() {
            stats.cached_brief.clone()
        } else {
            routing::format_calibration_brief(&stats, &eff.provider, &eff.model, now)
        };
        let view = RoutingInspectorView {
            paused: stats.paused,
            calibration_brief: brief,
            models: stats.model_summaries(&eff.provider, &eff.model, now),
            rules: self.store.routing_rules(slug),
            rules_history: self.store.routing_rules_history_len(slug),
        };
        self.emit(UiEvent::Routing { slug: slug.to_owned(), view });
    }
}

#[cfg(test)]
mod tests {
    use crate::clock::Clock;
    use crate::hub::threads::NewThread;
    use crate::hub::{Hub, HubOptions, ProjectEdit, channel_sink};
    use crate::model::{AgentChoice, InitialRoute, RoutedBy, ThreadOrigin, UsageRow};
    use crate::routing::{self, HARVEST_INTERVAL_SECS, PartitionStatus};
    use crate::thread_fsm::Ev;
    use std::sync::Arc;
    use std::time::Duration;

    fn test_hub(start_ts: i64) -> (Hub, Arc<crate::clock::ManualClock>, std::path::PathBuf) {
        let dir = crate::store::temp_home("hub-routing");
        let clock = Arc::new(crate::clock::ManualClock::new(start_ts));
        let (tx, _rx) = std::sync::mpsc::channel();
        let (sink, _ui_rx) = channel_sink();
        let mut opts = HubOptions::new(dir.clone(), sink);
        opts.clock = Some(clock.clone());
        opts.providers = Some(vec![Arc::new(loom_engine::pi::Pi::at("/test/pi"))]);
        opts.exclusive = false;
        let mut hub = Hub::new(opts, tx);
        hub.create_project("Demo".into(), "Test routing".into(), vec![], vec![], false);
        hub.probes = vec![loom_engine::Probe {
            provider: "pi".into(),
            path: Some(std::path::PathBuf::from("/test/pi")),
            models: vec!["google/gemini-4-argon".into(), "anthropic/claude-opus-5-5".into()],
            ..loom_engine::Probe::default()
        }];
        hub.sync_routing_catalog();
        hub.update_project(
            "demo",
            ProjectEdit::Threads(AgentChoice {
                provider: "pi".into(),
                model: "google/gemini-4-argon".into(),
                effort: "medium".into(),
            }),
        )
        .unwrap();
        // Reset stats/log from initial project model setup so test starts clean on gemini-4-argon.
        let _ = std::fs::remove_dir_all(hub.store.routing_dir("demo"));
        hub.projects.get_mut("demo").unwrap().routing_calibration.clear();
        hub.sync_routing_catalog();
        (hub, clock, dir)
    }

    fn append_thread_usage(hub: &mut Hub, clock: &Arc<crate::clock::ManualClock>, tid: &str, model: &str, effort: &str, routed_by: RoutedBy) {
        let row = UsageRow {
            ts: clock.now_unix(),
            scope: "thread".into(),
            thread: Some(tid.to_owned()),
            provider: "pi".into(),
            model: model.to_owned(),
            input: 150,
            output: 75,
            cache_read: 0,
            cache_write: 0,
            cost_usd: Some(0.15),
            effort: Some(effort.to_owned()),
            duration_ms: Some(25_000),
            routed_by: Some(routed_by),
            context_tokens: None,
            context_window: None,
            phase: None,
        };
        hub.store.append_usage("demo", &row).unwrap();
    }

    fn close_audit_thread(hub: &mut Hub, clock: &Arc<crate::clock::ManualClock>, title: &str) {
        let tid = hub.create_thread("demo", NewThread { effort: Some("medium"), ..NewThread::new(title, "go", ThreadOrigin::Coordinator) }).unwrap();
        append_thread_usage(hub, clock, &tid, "google/gemini-4-argon", "medium", RoutedBy::Coordinator);
        hub.thread_mut("demo", &tid).unwrap().turns = 1;
        hub.set_state("demo", &tid, &Ev::Resolve("done".into()));
    }

    fn seed_effort_bump_threads(hub: &mut Hub, clock: &Arc<crate::clock::ManualClock>, count: usize) {
        for i in 0..count {
            let tid = hub
                .create_thread("demo", NewThread { effort: Some("medium"), ..NewThread::new(&format!("Refactor hub concurrency {i}"), "go", ThreadOrigin::Coordinator) })
                .unwrap();
            hub.thread_mut("demo", &tid).unwrap().workspace = crate::model::Workspace::Worktree {
                repo: "loom".into(),
                branch: format!("loom/loom/{tid}"),
                base: "main".into(),
                base_oid: None,
            };
            let init_model = hub.projects["demo"].threads[&tid].model.clone();
            hub.set_thread_model("demo", &tid, init_model.clone(), "high".into());
            append_thread_usage(hub, clock, &tid, &init_model, "high", RoutedBy::User);
            hub.thread_mut("demo", &tid).unwrap().turns = 2;
            hub.set_state("demo", &tid, &Ev::Resolve("done".into()));
            clock.advance(Duration::from_secs(60));
        }
    }

    #[test]
    fn closes_trigger_harvest_every_5_threads_and_hourly_tick_persists_stats_and_log() {
        let start = 1_700_000_000;
        let (mut hub, clock, dir) = test_hub(start);
        hub.last_routing_sweep = start;

        for i in 0..4 {
            close_audit_thread(&mut hub, &clock, &format!("Audit {i}"));
        }
        assert!(!hub.store.routing_stats_path("demo").exists(), "should not harvest before 5 closed threads");

        close_audit_thread(&mut hub, &clock, "Audit 4");
        assert!(hub.store.routing_stats_path("demo").exists() && hub.store.routing_log_path("demo").exists());
        assert_eq!(hub.store.routing_stats("demo").harvested.len(), 5);
        assert_eq!(hub.projects["demo"].routing_closed_since_harvest, 0);
        let brief_after_5 = hub.projects["demo"].routing_calibration.clone();
        assert!(brief_after_5.contains("<routing_calibration"), "{brief_after_5}");

        clock.advance(Duration::from_secs(HARVEST_INTERVAL_SECS as u64 + 10));
        hub.tick();
        assert_eq!(hub.projects["demo"].routing_calibration, brief_after_5);

        close_audit_thread(&mut hub, &clock, "Audit 5");
        assert_eq!(hub.store.routing_stats("demo").harvested.len(), 5, "1 new thread waits for hourly tick or 5th close");

        clock.advance(Duration::from_secs(HARVEST_INTERVAL_SECS as u64 + 10));
        hub.tick();
        assert_eq!(hub.store.routing_stats("demo").harvested.len(), 6, "hourly Hub::tick must harvest pending closed thread");
        assert_eq!(hub.store.routing_stats("demo").partitions["pi/gemini-4-argon"].status, PartitionStatus::Calibrated);

        hub.update_project("demo", ProjectEdit::Threads(AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "medium".into() })).unwrap();
        let stats2 = hub.store.routing_stats("demo");
        assert_eq!(stats2.partitions["pi/gemini-4-argon"].status, PartitionStatus::Archived);
        assert_eq!((stats2.partitions["pi/claude-opus-5-5"].status, stats2.partitions["pi/claude-opus-5-5"].total_samples()), (PartitionStatus::WarmingUp, 0));
        assert!(hub.projects["demo"].routing_calibration.contains("status=\"warming_up\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pre_turn_1_switch_preserves_initial_route_on_thread_meta() {
        let (mut hub, _clock, dir) = test_hub(1_700_000_000);
        let tid = hub
            .create_thread("demo", NewThread { effort: Some("medium"), ..NewThread::new("Hub task", "go", ThreadOrigin::Coordinator) })
            .unwrap();
        let init_model = hub.projects["demo"].threads[&tid].model.clone();
        assert_eq!(
            hub.projects["demo"].threads[&tid].initial_route,
            Some(InitialRoute { provider: "pi".into(), model: init_model.clone(), effort: "medium".into(), routed_by: RoutedBy::Coordinator })
        );
        hub.set_thread_model("demo", &tid, init_model.clone(), "high".into());
        let t = &hub.projects["demo"].threads[&tid];
        assert_eq!((t.effort.as_str(), t.routed_by), ("high", RoutedBy::User));
        assert_eq!(t.initial_route.as_ref().map(|ir| (ir.effort.as_str(), ir.routed_by)), Some(("medium", RoutedBy::Coordinator)));
        let _ = routing::canonical_model_id(&init_model);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effort_bias_proposal_apply_and_history_batch_undo() {
        let start = 1_700_000_000;
        let (mut hub, clock, dir) = test_hub(start);
        hub.last_routing_sweep = start;
        seed_effort_bump_threads(&mut hub, &clock, 8);

        hub.harvest_routing("demo", routing::HarvestTrigger::Manual);
        let (entry_n, rule_line) = hub.projects["demo"]
            .conv
            .iter()
            .find_map(|e| {
                if let crate::model::ConvBody::RoutingProposal { category, rule_line, status: crate::model::CardStatus::Open, .. } = &e.body {
                    assert_eq!(category, "Effort calibration");
                    Some((e.n, rule_line.clone()))
                } else {
                    None
                }
            })
            .expect("N >= 8 strong effort bias must emit an open RoutingProposal card");
        assert!(rule_line.contains("multi-file-core") && rule_line.contains("high"), "{rule_line}");

        hub.apply_proposal("demo", entry_n, true);
        let rules = hub.store.routing_rules("demo");
        assert!(rules.contains(&rule_line) && hub.projects["demo"].routing_rules == rules);
        assert_eq!(hub.store.routing_rules_history_len("demo"), 1);
        assert_eq!(hub.projects["demo"].conv.iter().find(|e| e.n == entry_n).and_then(|e| e.body.card_status()), Some(crate::model::CardStatus::Applied));

        hub.handle_routing_op("demo", routing::RoutingOp::UndoRules, None);
        assert!(hub.store.routing_rules("demo").is_empty() && hub.projects["demo"].routing_rules.is_empty());
        assert_eq!(hub.store.routing_rules_history_len("demo"), 0);
        assert_eq!(hub.projects["demo"].conv.iter().find(|e| e.n == entry_n).and_then(|e| e.body.card_status()), Some(crate::model::CardStatus::Undone));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_adoption_proposal_dismiss_enforces_30_day_cooldown() {
        let start = 1_700_000_000;
        let (mut hub, clock, dir) = test_hub(start);
        hub.last_routing_sweep = start;
        hub.probes[0].models.push("anthropic/claude-sonnet-5-6".into());
        hub.sync_routing_catalog();

        for i in 0..3 {
            let tid = hub
                .create_thread("demo", NewThread { effort: Some("medium"), kind: Some(crate::model::ThreadKind::Research), ..NewThread::new(&format!("Research design {i}"), "go", ThreadOrigin::Coordinator) })
                .unwrap();
            hub.set_thread_model("demo", &tid, "anthropic/claude-sonnet-5-6".into(), "medium".into());
            append_thread_usage(&mut hub, &clock, &tid, "anthropic/claude-sonnet-5-6", "medium", RoutedBy::User);
            hub.thread_mut("demo", &tid).unwrap().turns = 1;
            hub.set_state("demo", &tid, &Ev::Resolve("done".into()));
            clock.advance(Duration::from_secs(60));
        }

        hub.harvest_routing("demo", routing::HarvestTrigger::Manual);
        let (entry_n, rule_key) = hub.projects["demo"]
            .conv
            .iter()
            .find_map(|e| {
                if let crate::model::ConvBody::RoutingProposal { rule_key, category, status: crate::model::CardStatus::Open, .. } = &e.body {
                    assert_eq!(category, "Model adoption");
                    Some((e.n, rule_key.clone()))
                } else {
                    None
                }
            })
            .expect(">= 3 clean switches must emit a Model adoption RoutingProposal card");

        hub.apply_proposal("demo", entry_n, false);
        assert!(hub.store.routing_rules("demo").is_empty());
        assert_eq!(hub.projects["demo"].conv.iter().find(|e| e.n == entry_n).and_then(|e| e.body.card_status()), Some(crate::model::CardStatus::Dismissed));
        assert!(hub.store.routing_stats("demo").is_proposal_dismissed(&rule_key, clock.now_unix()));

        clock.advance(Duration::from_secs(15 * 86_400));
        hub.harvest_routing("demo", routing::HarvestTrigger::Manual);
        let open_count = hub.projects["demo"].conv.iter().filter(|e| matches!(e.body, crate::model::ConvBody::RoutingProposal { status: crate::model::CardStatus::Open, .. })).count();
        assert_eq!(open_count, 0, "dismissed rule must stay suppressed during 30-day cooldown");

        clock.advance(Duration::from_secs(16 * 86_400));
        assert!(!hub.store.routing_stats("demo").is_proposal_dismissed(&rule_key, clock.now_unix()), "cooldown must expire after 30 days");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn routing_inspector_pause_reset_model_and_rules_edit_undo() {
        let start = 1_700_000_000;
        let (mut hub, clock, dir) = test_hub(start);
        hub.last_routing_sweep = start;

        for i in 0..5 {
            close_audit_thread(&mut hub, &clock, &format!("Task {i}"));
        }
        let tid_alt = hub
            .create_thread("demo", NewThread { effort: Some("medium"), kind: Some(crate::model::ThreadKind::Research), ..NewThread::new("Research alt", "go", ThreadOrigin::Coordinator) })
            .unwrap();
        hub.set_thread_model("demo", &tid_alt, "anthropic/claude-opus-5-5".into(), "medium".into());
        append_thread_usage(&mut hub, &clock, &tid_alt, "anthropic/claude-opus-5-5", "medium", RoutedBy::User);
        hub.thread_mut("demo", &tid_alt).unwrap().turns = 1;
        hub.set_state("demo", &tid_alt, &Ev::Resolve("done".into()));
        hub.harvest_routing("demo", routing::HarvestTrigger::Manual);
        assert!(!hub.projects["demo"].routing_calibration.is_empty());

        hub.handle_routing_op("demo", routing::RoutingOp::SaveRules("# Rules\n- Rule A\n".into()), None);
        hub.handle_routing_op("demo", routing::RoutingOp::SaveRules("# Rules\n- Rule A\n- Rule B\n".into()), None);
        assert_eq!(hub.store.routing_rules_history_len("demo"), 2);
        hub.handle_routing_op("demo", routing::RoutingOp::UndoRules, None);
        assert_eq!(hub.store.routing_rules("demo"), "# Rules\n- Rule A\n");

        hub.handle_routing_op("demo", routing::RoutingOp::SetPaused(true), None);
        assert!(hub.store.routing_stats("demo").paused && hub.projects["demo"].routing_calibration.is_empty());
        hub.handle_routing_op("demo", routing::RoutingOp::SetPaused(false), None);
        assert!(!hub.store.routing_stats("demo").paused && !hub.projects["demo"].routing_calibration.is_empty());

        hub.handle_routing_op("demo", routing::RoutingOp::ResetModel { provider: "pi".into(), model: "claude-opus-5-5".into() }, None);
        let after = hub.store.routing_stats("demo");
        assert!(!after.partitions.contains_key("pi/claude-opus-5-5"));
        assert_eq!(after.partitions["pi/gemini-4-argon"].total_samples(), 5);
        assert_eq!(hub.store.routing_rules("demo"), "# Rules\n- Rule A\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn applied_proposal_card_undo_preserves_subsequent_rules_edits() {
        let start = 1_700_000_000;
        let (mut hub, clock, dir) = test_hub(start);
        hub.last_routing_sweep = start;
        seed_effort_bump_threads(&mut hub, &clock, 8);

        hub.harvest_routing("demo", routing::HarvestTrigger::Manual);
        let (entry_a, rule_a) = hub.projects["demo"]
            .conv
            .iter()
            .find_map(|e| {
                if let crate::model::ConvBody::RoutingProposal { rule_line, status: crate::model::CardStatus::Open, .. } = &e.body {
                    Some((e.n, rule_line.clone()))
                } else {
                    None
                }
            })
            .expect("proposal A emitted");

        hub.apply_proposal("demo", entry_a, true);
        let manual_rule = "- Keep docs threads at low effort.";
        let edited = format!("{}{manual_rule}\n", hub.store.routing_rules("demo"));
        hub.handle_routing_op("demo", routing::RoutingOp::SaveRules(edited), None);

        hub.handle_routing_op("demo", routing::RoutingOp::UndoProposal { entry: entry_a }, None);
        let after = hub.store.routing_rules("demo");
        assert!(!after.contains(&rule_a) && after.contains(manual_rule), "{after}");
        assert_eq!(hub.projects["demo"].conv.iter().find(|e| e.n == entry_a).and_then(|e| e.body.card_status()), Some(crate::model::CardStatus::Undone));

        hub.harvest_routing("demo", routing::HarvestTrigger::Manual);
        let open_after_undo = hub.projects["demo"].conv.iter().filter(|e| matches!(e.body, crate::model::ConvBody::RoutingProposal { status: crate::model::CardStatus::Open, .. })).count();
        assert_eq!(open_after_undo, 0, "undone proposal must not immediately re-fire on next harvest");

        hub.conv_push("demo", crate::model::ConvBody::RoutingProposal {
            rule_key: "effort:pi/gemini-4-argon:ui-frontend".into(),
            category: "Effort calibration".into(),
            evidence: "8 threads".into(),
            text: "Test edited line".into(),
            rule_line: "- For ui-frontend threads on gemini-4-argon, start at high effort.".into(),
            status: crate::model::CardStatus::Applied,
        });
        let edited_entry = hub.projects["demo"].conv.last().unwrap().n;
        hub.handle_routing_op("demo", routing::RoutingOp::UndoProposal { entry: edited_entry }, None);
        assert_eq!(hub.projects["demo"].conv.iter().find(|e| e.n == edited_entry).and_then(|e| e.body.card_status()), Some(crate::model::CardStatus::Applied));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_cataloged_model_does_not_trigger_model_adoption_proposal() {
        let start = 1_700_000_000;
        let (mut hub, clock, dir) = test_hub(start);
        hub.last_routing_sweep = start;

        // claude-opus-5-5 is a baseline (long-cataloged) model from initial sync_probes, NOT a debut.
        for i in 0..3 {
            let tid = hub
                .create_thread(
                    "demo",
                    NewThread {
                        effort: Some("medium"),
                        kind: Some(crate::model::ThreadKind::Research),
                        ..NewThread::new(&format!("Research baseline {i}"), "go", ThreadOrigin::Coordinator)
                    },
                )
                .unwrap();
            hub.set_thread_model("demo", &tid, "anthropic/claude-opus-5-5".into(), "medium".into());
            hub.store
                .append_usage(
                    "demo",
                    &UsageRow {
                        ts: clock.now_unix(),
                        scope: "thread".into(),
                        thread: Some(tid.clone()),
                        provider: "pi".into(),
                        model: "anthropic/claude-opus-5-5".into(),
                        input: 150,
                        output: 90,
                        cache_read: 0,
                        cache_write: 0,
                        cost_usd: Some(0.15),
                        effort: Some("medium".into()),
                        duration_ms: Some(25_000),
                        routed_by: Some(RoutedBy::User),
                        context_tokens: None,
                        context_window: None,
                        phase: None,
                    },
                )
                .unwrap();
            hub.thread_mut("demo", &tid).unwrap().turns = 1;
            hub.set_state("demo", &tid, &Ev::Resolve("done".into()));
            clock.advance(Duration::from_secs(60));
        }

        hub.harvest_routing("demo", routing::HarvestTrigger::Manual);
        let emitted = hub.projects["demo"]
            .conv
            .iter()
            .any(|e| matches!(e.body, crate::model::ConvBody::RoutingProposal { .. }));
        assert!(!emitted, "long-cataloged model must NOT trigger a Model adoption proposal");

        // An empty catalog must also never treat any model as newly available.
        let stats = hub.store.routing_stats("demo");
        let empty_cat = routing::CatalogSeen::default();
        assert!(
            routing::next_routing_proposal(&stats, &empty_cat, "pi", "gemini-4-argon", "", clock.now_unix()).is_none(),
            "empty catalog must not trigger a Model adoption proposal"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
