//! The coordinator's living plan: `update_plan` stores it, the UI hears of it, and the next turn
//! reads it back.

mod common;
use common::*;
use loom_core::hub::UiEvent;
use serde_json::json;

const PLAN: &str = "*Last updated: today*\n\n## Goal\n\nShip checkout.\n\n## To do\n\n- [ ] Fix the flaky total test — @t-0001\n- [ ] Later: shorter replies\n";

fn plan_events(h: &H) -> Vec<(String, i64, u64)> {
    h.events.iter().filter_map(|e| if let UiEvent::Plan { text, meta, .. } = e { Some((text.clone(), meta.updated_at, meta.revision)) } else { None }).collect()
}

#[test]
fn the_coordinator_keeps_the_plan_and_reads_it_back() {
    let rules = json!([
        coord("plan it", "Planned.", json!([{"type": "update_plan", "markdown": PLAN}])),
        coord("again", "Same plan.", json!([{"type": "update_plan", "markdown": PLAN}])),
        coord("tick it", "Done.", json!([{"type": "update_plan", "markdown": PLAN.replace("- [ ] Fix", "- [x] Fix")}])),
        coord("status", "Here is where it stands.", json!([])),
    ]);
    let mut h = H::new("plan", rules);
    // Opening the project sends the (empty) plan.
    h.wait("the empty plan", 10.0, |h| plan_events(h).iter().any(|(t, at, r)| t.is_empty() && *at == 0 && *r == 0));

    h.send("plan it");
    h.wait("stored", 15.0, |h| h.store.plan("demo").1.revision == 1);
    let (text, meta) = h.store.plan("demo");
    assert!(!text.contains("Last updated"), "the hub's stamp replaces the coordinator's: {text}");
    assert!(text.starts_with("## Goal") && text.contains("@t-0001"));
    assert!(meta.updated_at > 0);
    h.wait("the UI heard", 5.0, |h| plan_events(h).iter().any(|(t, _, r)| *r == 1 && t == &text));

    // The same plan again changes nothing: the time stays honest.
    h.advance(600);
    h.send("again");
    h.settle();
    assert_eq!(h.store.plan("demo").1, meta, "an identical plan is not a new revision");

    h.send("tick it");
    h.wait("revision 2", 15.0, |h| h.store.plan("demo").1.revision == 2);
    assert!(h.store.plan("demo").0.contains("- [x] Fix the flaky total test"));

    // The next turn carries the plan, with its age.
    h.send("status");
    h.settle();
    let last = h.coordinator_prompts().last().cloned().unwrap();
    assert!(last.contains("<plan_updated ago=\"just now\"/>") && last.contains("- [x] Fix the flaky total test — @t-0001"), "{last}");
    let first = h.coordinator_prompts().first().cloned().unwrap();
    assert!(first.contains("<plan empty=\"true\"/>"), "the first turn says there is no plan yet");
}

#[test]
fn a_plan_over_the_limit_is_refused_in_words() {
    let long = format!("## To do\n\n{}", "- [ ] step\n".repeat(loom_core::plan::PLAN_LIMIT / 10));
    let mut h = H::new("plan-long", json!([coord("plan it", "Planned.", json!([{"type": "update_plan", "markdown": long}]))]));
    h.send("plan it");
    h.settle();
    assert_eq!(h.store.plan("demo").1.revision, 0);
    assert!(h.conv().iter().any(|e| e.kind() == "system" && e.text().contains("plan is longer than 16,000 characters")), "{}", h.dump());
}

#[cfg(test)]
fn assert_plan_start_step_and_loose_guards(h: &mut H, before_toggle: String) {
    use loom_core::hub::Command;
    use loom_core::plan::PlanOp;
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::StartStep("Ship checkout".into()) });
    h.wait("linked thread", 10.0, |h| h.store.plan("demo").0.contains("- [ ] Ship checkout — @t-"));
    let thread_count = h.threads().len();
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::StartStep("Ship checkout — @t-0001".into()) });
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::AddStep("Orphaned task — @t-9999".into()) });
    h.wait("orphaned added", 5.0, |h| h.store.plan("demo").0.contains("Orphaned task — @t-9999"));
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::StartStep("Orphaned task — @t-9999".into()) });
    h.settle();
    assert_eq!(h.threads().len(), thread_count);

    let filler_len = loom_core::plan::PLAN_LIMIT - "## To do\n\n- [ ] Tiny step\n\n## Notes\n\n".len() - 4;
    let near_limit = format!("## To do\n\n- [ ] Tiny step\n\n## Notes\n\n{}", "a".repeat(filler_len));
    let cur_rev = h.store.plan("demo").1.revision;
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::Restore { markdown: near_limit, expected_revision: cur_rev } });
    h.wait("near-limit plan stored", 5.0, |h| h.store.plan("demo").0.contains("Tiny step"));
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::StartStep("Tiny step".into()) });
    h.settle();
    assert_eq!(h.threads().len(), thread_count);

    let rev_near = h.store.plan("demo").1.revision;
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::Restore { markdown: before_toggle, expected_revision: rev_near } });
    h.wait("restored for loose tests", 5.0, |h| h.store.plan("demo").0.contains("Cache receipts"));

    let plan_meta_path = h.store.project_dir("demo").join("plan.json");
    let saved_meta_bytes = std::fs::read(&plan_meta_path).expect("read plan.json");
    std::fs::remove_file(&plan_meta_path).expect("remove plan.json");
    std::fs::create_dir_all(&plan_meta_path).expect("replace plan.json with dir");
    let events_before = h.events.len();
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::StartStep("Keep this user step".into()) });
    h.wait("save failure toast", 5.0, |h| h.events[events_before..].iter().any(|e| matches!(e, UiEvent::Toast(t) if t.contains("Could not save the plan"))));
    h.settle();
    assert_eq!(h.threads().len(), thread_count);
    assert!(!h.events[events_before..].iter().any(|e| matches!(e, UiEvent::Toast(t) if t.starts_with("Started thread"))));
    std::fs::remove_dir_all(&plan_meta_path).expect("remove blocking dir");
    std::fs::write(&plan_meta_path, saved_meta_bytes).expect("restore plan.json");

    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::PromoteLooseThread("Cache receipts".into()) });
    h.wait("promoted", 5.0, |h| !h.store.plan("demo").0.contains("from chat 2d ago") && h.store.plan("demo").0.contains("- [ ] Cache receipts"));
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::ResolveLooseThread { step_id: "Chime on land".into(), reason: None } });
    h.wait("resolved", 5.0, |h| h.store.plan("demo").0.contains("- Won't do: Chime on land."));
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::ScanLooseThreads });
    h.wait("scanned", 15.0, |h| h.store.plan("demo").0.contains("Keyboard shortcut for Plan | from chat 1d ago"));
}

#[test]
fn user_plan_edits_bump_revision_guard_stale_updates_and_support_refresh_and_scan() {
    use loom_core::hub::Command;
    use loom_core::plan::PlanOp;
    let seed_plan = "## Goal\n\nOld goal.\n\n## To do\n\n- [ ] Ship checkout\n\n## Loose threads\n\n- [ ] Cache receipts | from chat 2d ago\n- [ ] Chime on land | deferred 5d ago\n\n## Done\n\n- [x] Prior win\n";
    let rules = json!([
        quiet_reports(),
        coord("seed", "Seeded.", json!([{"type": "update_plan", "markdown": seed_plan}])),
        {"when": {"role": "coordinator", "contains": "slow rewrite"}, "delay_ms": 500, "envelope": {"say": "Updated.", "actions": [{"type": "update_plan", "markdown": "## Goal\n\nClobbered by stale coordinator.\n"}]}},
        {"when": {"role": "plan_goal"}, "envelope": {"goal": "Fresh proposed goal from coordinator."}},
        {"when": {"role": "plan_scan"}, "envelope": {"items": [{"title": "Keyboard shortcut for Plan", "provenance": "from chat 1d ago"}]}},
        {"when": {"role": "thread"}, "script": [{"report": {"status": "done", "summary": "Done"}}]},
    ]);
    let mut h = H::new("plan-interactive", rules);
    h.send("seed");
    h.wait("seeded rev 1", 15.0, |h| h.store.plan("demo").1.revision == 1);

    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::RefreshGoal });
    h.wait("goal proposal received", 15.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::PlanGoalProposal { proposal: Some(p), pending: false, .. } if p == "Fresh proposed goal from coordinator.")));
    assert!(h.store.plan("demo").0.contains("Old goal."));

    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 41, op: PlanOp::EditGoal("User-edited goal.".into()) });
    h.wait("rev 2 echoed with op_id 41", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Plan { meta, applied_op: Some(41), .. } if meta.revision == 2)));
    assert!(h.store.plan("demo").0.contains("User-edited goal."));

    let plan_ev_before = h.events.iter().filter(|e| matches!(e, UiEvent::Plan { .. })).count();
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 42, op: PlanOp::ToggleStep("Nonexistent step".into()) });
    h.wait("no-op re-emitted plan", 5.0, |h| h.events.iter().filter(|e| matches!(e, UiEvent::Plan { .. })).count() > plan_ev_before);
    assert!(!h.events.iter().any(|e| matches!(e, UiEvent::Plan { applied_op: Some(42), .. })));

    let slow_mark = h.events.len();
    h.send("slow rewrite");
    h.wait("slow rewrite started", 10.0, |h| h.events[slow_mark..].iter().any(|e| matches!(e, UiEvent::CoordState { busy: true, .. })));
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::AddStep("Keep this user step".into()) });
    h.wait("rev 3", 5.0, |h| h.store.plan("demo").1.revision == 3);
    h.settle();
    let (after_stale, meta_after) = h.store.plan("demo");
    assert_eq!(meta_after.revision, 3);
    assert!(after_stale.contains("User-edited goal.") && after_stale.contains("Keep this user step") && !after_stale.contains("Clobbered by stale coordinator"));

    let before_toggle = h.store.plan("demo").0;
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 43, op: PlanOp::ToggleStep("Keep this user step".into()) });
    h.wait("toggled done with op 43", 5.0, |h| h.events.iter().any(|e| matches!(e, UiEvent::Plan { applied_op: Some(43), .. })));
    let rev_after_toggle = h.store.plan("demo").1.revision;
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::Restore { markdown: before_toggle.clone(), expected_revision: rev_after_toggle } });
    h.wait("restored exact", 5.0, |h| h.store.plan("demo").0 == before_toggle);

    let stale_rev = h.store.plan("demo").1.revision;
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::AddStep("Later write must survive stale undo".into()) });
    h.wait("later write saved", 5.0, |h| h.store.plan("demo").0.contains("Later write must survive stale undo"));
    let rev_after_later = h.store.plan("demo").1.revision;
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::Restore { markdown: before_toggle.clone(), expected_revision: stale_rev } });
    h.settle();
    assert_eq!(h.store.plan("demo").1.revision, rev_after_later);
    assert!(h.store.plan("demo").0.contains("Later write must survive stale undo"));

    assert_plan_start_step_and_loose_guards(&mut h, before_toggle);
}

#[cfg(test)]
fn assert_loose_scan_and_start_step_undo(h: &mut H) {
    use loom_core::hub::Command;
    use loom_core::plan::PlanOp;
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::ScanLooseThreads });
    h.wait("scan added only new idea", 15.0, |h| h.store.plan("demo").0.contains("Add keyboard shortcut to jump to Loose threads"));

    let plan_after = h.store.plan("demo").0;
    for absent in ["swarmanything", "step x of y", "Improve research handoff UX", "- [ ] Cache receipts", "- [ ] Chime on land"] {
        assert!(!plan_after.contains(absent), "unexpected {absent} in {plan_after}");
    }
    assert!(plan_after.contains("Export usage CSV | from chat 3d ago"));

    let scan_prompt = h.calls().into_iter().filter(|c| c["role"] == "plan_scan").filter_map(|c| c["prompt"].as_str().map(str::to_owned)).next_back().expect("plan_scan");
    for want in ["Existing threads", "Research krishhgg/swarmanything for Loom", "Evaluated swarmanything multi-agent patterns.", "Design decision-gated research threads", "Won't do: Chime on land."] {
        assert!(scan_prompt.contains(want), "missing {want} in {scan_prompt}");
    }

    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::AddStep("Export usage CSV".into()) });
    h.wait("added matching To do step", 5.0, |h| h.store.plan("demo").0.contains("- [ ] Export usage CSV\n"));
    let ev_mark = h.events.len();
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::StartStep("Export usage CSV".into()) });
    h.wait("started step and pruned loose thread", 15.0, |h| {
        let p = h.store.plan("demo").0;
        p.contains("- [ ] Export usage CSV — @t-") && !p.contains("from chat 3d ago")
    });
    h.settle();
    let final_rev = h.store.plan("demo").1.revision;
    let slice = &h.events[ev_mark..];
    let last_plan_idx = slice.iter().rposition(|e| matches!(e, UiEvent::Plan { .. })).expect("final UiEvent::Plan");
    let (undo_idx, undo_prev, undo_rev) = slice.iter().enumerate().rev().find_map(|(i, e)| {
        if let UiEvent::PlanUndo { label, prev, revision, .. } = e && label.contains("Export usage CSV") { Some((i, prev.clone(), *revision)) } else { None }
    }).expect("live PlanUndo after StartStep prune");
    assert!(undo_idx > last_plan_idx && undo_rev == final_rev);
    assert!(slice.iter().any(|e| matches!(e, UiEvent::Toast(t) if t.contains("Pruned 1 loose thread") && t.contains("Export usage CSV"))));

    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 0, op: PlanOp::Restore { markdown: undo_prev, expected_revision: undo_rev } });
    h.wait("undo restored loose thread with link kept", 5.0, |h| {
        let p = h.store.plan("demo").0;
        p.contains("Export usage CSV | from chat 3d ago") && p.contains("- [ ] Export usage CSV — @t-")
    });
}

#[test]
fn loose_thread_scan_passes_threads_filters_duplicates_and_prunes_on_thread_start() {
    let seed_plan = "## Goal\n\nKeep Loom sharp.\n\n## To do\n\n- [ ] Ship interactive Plan sheet\n\n## Loose threads\n\n- [ ] Research adopting `krishhgg/swarmanything` for Loom | from chat 1d ago\n- [ ] Decision-gated research threads | from chat 1d ago\n- [ ] Prototype static Strand progress bar | from chat 2d ago\n- [ ] Export usage CSV | from chat 3d ago\n\n## Done\n\n- [x] Cache HostCheck receipts\n\n## Decisions\n\n- Won't do: Chime on land.\n";
    let rules = json!([
        coord("seed", "Seeded.", json!([{"type": "update_plan", "markdown": seed_plan}])),
        coord("start research", "Starting research.", json!([
            {"type": "start_thread", "title": "Research krishhgg/swarmanything for Loom", "prompt": "Research krishhgg/swarmanything", "kind": "research"},
            {"type": "start_thread", "title": "Design decision-gated research threads", "prompt": "Design research handoff", "kind": "research"},
        ])),
        coord("start strand", "Starting strand prototype.", json!([
            {"type": "start_thread", "title": "Prototype static Strand progress bar (step X of Y)", "prompt": "Prototype strand progress bar", "kind": "research"},
            {"type": "update_plan", "markdown": "## Goal\n\nKeep Loom sharp.\n\n## To do\n\n- [ ] Ship interactive Plan sheet\n- [ ] Prototype static Strand progress bar — @t-0003\n\n## Loose threads\n\n- [ ] Prototype static Strand progress bar | from chat 2d ago\n- [ ] Export usage CSV | from chat 3d ago\n\n## Done\n\n- [x] Cache HostCheck receipts\n\n## Decisions\n\n- Won't do: Chime on land.\n"},
        ])),
        {"when": {"role": "thread", "contains": "swarmanything"}, "script": [{"report": {"status": "done", "summary": "Evaluated swarmanything multi-agent patterns."}}]},
        {"when": {"role": "thread", "contains": "Design research handoff"}, "script": [{"report": {"status": "needs_input", "question": "Pick option A or B?", "summary": "Drafted decision-gated UX options."}}]},
        {"when": {"role": "thread", "contains": "strand progress bar"}, "script": [{"report": {"status": "done", "summary": "Prototyped static strand progress bar."}}]},
        {"when": {"role": "plan_scan"}, "envelope": {"items": [
            {"title": "Research adopting `krishhgg/swarmanything` for Loom", "provenance": "from chat"},
            {"title": "Add a static strand progress bar showing step x of y status", "provenance": "from chat"},
            {"title": "Improve research handoff UX", "provenance": "discussed in @t-0002"},
            {"title": "Cache receipts", "provenance": "from chat"},
            {"title": "Chime on land", "provenance": "from chat"},
            {"title": "Add keyboard shortcut to jump to Loose threads", "provenance": "from chat 1h ago"},
        ]}},
    ]);
    let mut h = H::new("plan-loose-dedup", rules);
    h.send("seed");
    h.wait("seeded", 15.0, |h| h.store.plan("demo").1.revision == 1);

    h.send("start research");
    h.wait("both threads ran", 15.0, |h| {
        h.threads().len() == 2
            && h.threads().iter().any(|t| t.title.contains("swarmanything") && t.last_report.contains("Evaluated swarmanything"))
            && h.threads().iter().any(|t| t.title.contains("decision-gated") && !t.last_report.is_empty())
    });
    h.settle();
    let plan_after_research = h.store.plan("demo").0;
    assert!(!plan_after_research.contains("swarmanything") && !plan_after_research.contains("Decision-gated research threads"));
    assert!(h.toasts().iter().any(|t| t.contains("Pruned 1 loose thread") && t.contains("swarmanything")));
    let rev_after_research = h.store.plan("demo").1.revision;
    let (merged_prev, merged_rev) = h.events.iter().rev().find_map(|e| {
        if let UiEvent::PlanUndo { label, prev, revision, .. } = e && label.contains("2 started threads") { Some((prev.clone(), *revision)) } else { None }
    }).expect("merged UiEvent::PlanUndo");
    assert_eq!(merged_rev, rev_after_research);
    assert!(merged_prev.contains("swarmanything") && merged_prev.contains("Decision-gated research threads"));

    h.send("start strand");
    h.wait("strand started and plan updated", 15.0, |h| {
        let p = h.store.plan("demo").0;
        p.contains("- [ ] Prototype static Strand progress bar — @t-0003") && !p.contains("from chat 2d ago")
    });
    h.settle();
    assert!(!h.conv().iter().any(|e| e.text().contains("stale coordinator plan update")));
    assert!(!h.store.plan("demo").0.contains("from chat 2d ago"));

    assert_loose_scan_and_start_step_undo(&mut h);
}

#[test]
fn multi_thread_turn_with_update_plan_never_emits_stale_pre_update_plan_undo() {
    let seed_plan = "## Goal\n\nKeep Loom sharp.\n\n## To do\n\n- [ ] Existing step\n\n## Loose threads\n\n- [ ] Add dark theme tokens | from chat 1d ago\n- [ ] Export telemetry JSON | from chat 2d ago\n";
    let rewritten_plan = "## Goal\n\nKeep Loom sharp and observable.\n\n## To do\n\n- [ ] Existing step\n- [ ] Add dark theme tokens — @t-0001\n- [ ] Export telemetry JSON — @t-0002\n";
    let rules = json!([
        coord("seed", "Seeded.", json!([{"type": "update_plan", "markdown": seed_plan}])),
        coord("launch both", "Launching both.", json!([
            {"type": "start_thread", "title": "Add dark theme tokens", "prompt": "Add dark theme tokens", "kind": "research"},
            {"type": "start_thread", "title": "Export telemetry JSON", "prompt": "Export telemetry JSON", "kind": "research"},
            {"type": "update_plan", "markdown": rewritten_plan},
        ])),
        {"when": {"role": "thread"}, "script": [{"report": {"status": "done", "summary": "Done."}}]},
    ]);
    let mut h = H::new("plan-multi-update-undo", rules);
    h.send("seed");
    h.wait("seeded", 15.0, |h| h.store.plan("demo").1.revision == 1);

    let mark = h.events.len();
    h.send("launch both");
    h.wait("both threads and updated plan", 15.0, |h| {
        h.threads().len() == 2 && h.store.plan("demo").0.contains("Keep Loom sharp and observable.")
    });
    h.settle();

    // Safeguard #9: UpdatePlan already omitted both loose items, so NO PlanUndo may arrive after
    // UpdatePlan's final UiEvent::Plan (otherwise Undo would discard the Coordinator's rewrite).
    let slice = &h.events[mark..];
    let last_plan_idx = slice.iter().rposition(|e| matches!(e, UiEvent::Plan { .. })).expect("final UiEvent::Plan");
    let trailing_undo = slice[last_plan_idx + 1..].iter().find(|e| matches!(e, UiEvent::PlanUndo { .. }));
    assert!(trailing_undo.is_none(), "must not emit a stale pre-UpdatePlan PlanUndo after UpdatePlan: {trailing_undo:?}");
}

fn assert_proactive_ideas_call(call: &serde_json::Value) {
    let argv: Vec<&str> = call["argv"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
    assert!(argv.contains(&"--no-builtin-tools") && !argv.contains(&"--tools"), "ProactiveIdeas oneshot must be strictly tool-free: {argv:?}");
    let thinking = argv.windows(2).find_map(|w| (w[0] == "--thinking").then_some(w[1]));
    assert_eq!(thinking, Some("medium"), "Constellation synthesis must use Effort::Medium: {argv:?}");
    assert_eq!(call["structured"], true, "ProactiveIdeas must request structured JSON: {call}");
    assert!(call["env"]["LOOM_RESPONSE_SCHEMA_FILE"].as_str().is_some_and(|s| !s.is_empty()), "must pass strict JSON schema file");
    let prompt = call.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
    assert!(prompt.contains("## Project Signals") && prompt.contains("Tax rule"), "digest missing extracted signals: {prompt}");
    assert!(prompt.contains("## Memory index") && prompt.contains("Tax rule"), "digest missing memory: {prompt}");
    assert!(prompt.contains("## Plan goal") && prompt.contains("Ship checkout cleanly."), "digest missing goal: {prompt}");
    assert!(prompt.contains("## Open plan steps") && prompt.contains("Add tax rounding tests"), "digest missing open steps: {prompt}");
    assert!(prompt.contains("## Recent chat") && prompt.contains("User: seed"), "digest missing chat: {prompt}");
}

#[test]
fn proactive_ideas_is_strictly_manual_tool_free_effort_medium_two_phase_and_rejects_concurrent_or_paused() {
    use loom_core::hub::Command;
    use loom_core::ideas::{IdeaLens, SynthMode};
    let seed_plan = "## Goal\n\nShip checkout cleanly.\n\n## To do\n\n- [ ] Add tax rounding tests\n- [x] Done step\n";
    let rules = json!([
        coord("seed", "Seeded.", json!([
            {"type": "update_plan", "markdown": seed_plan},
            {"type": "remember", "title": "Tax rule", "kind": "decision", "content": "Always round half-even."}
        ])),
        {
            "when": {"role": "proactive_ideas"},
            "delay_ms": 250,
            "envelope": {
                "ideas": [
                    {"title": "Add tax rounding tests", "lens": "next_leap", "hook": "Cover half-even edge cases.", "why_now": "Builds on Tax rule decision and past t-0001.", "prompt": "Add unit tests for half-even tax rounding referencing t-0001.", "signal_ids": ["sig-dec-1"]},
                    {"title": "Audit checkout retries", "lens": "friction_killer", "hook": "Verify idempotent retry keys.", "why_now": "Matches Tax rule decision.", "prompt": "Audit checkout retry idempotency.", "signal_ids": ["sig-dec-1", "sig-bogus"]},
                    {"title": "Verify receipt formatting", "lens": "wild_card", "hook": "Snapshot HTML receipts.", "why_now": "Mentioned in recent chat.", "prompt": "Check receipt formatting.", "signal_ids": []},
                    {"title": "Unfinished billing edge", "lens": "unfinished", "hook": "Close currency rounding gap.", "why_now": "Open gap in checkout.", "prompt": "Audit multi-currency rounding.", "signal_ids": ["sig-dec-1"]},
                    {"title": "Fifth extra idea", "lens": "next_leap", "hook": "Must be capped.", "why_now": "Should be dropped by max-4 cap.", "prompt": "Dropped.", "signal_ids": ["sig-dec-1"]}
                ]
            }
        }
    ]);
    let mut h = H::new("proactive-ideas-s1", rules);
    h.send("seed");
    h.wait("seeded", 15.0, |h| h.store.plan("demo").1.revision == 1);
    h.advance(3600);
    h.settle();

    // S1a: Zero automatic runs on open, chat, or clock advance.
    let auto_calls = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "proactive_ideas").count();
    assert_eq!(auto_calls, 0, "ProactiveIdeas must never run automatically");
    let threads_before = h.threads().len();

    // S1b: Concurrent Default calls while pending are rejected (only 1 oneshot runs).
    // Phase 1 emits local ProjectSignals immediately (`pending: true`) before Phase 2 completes.
    let mark0 = h.events.len();
    h.hub.send(Command::ProactiveIdeas { slug: "demo".into(), mode: SynthMode::Default });
    h.hub.send(Command::ProactiveIdeas { slug: "demo".into(), mode: SynthMode::Default });
    h.wait("ideas arrived", 15.0, |h| {
        h.events[mark0..].iter().any(|e| matches!(e, UiEvent::ProactiveIdeas { pending: false, ideas: Some(_), .. }))
    });
    h.settle();

    let phase1 = h.events[mark0..].iter().find_map(|e| {
        if let UiEvent::ProactiveIdeas { pending: true, signals, .. } = e { Some(signals.clone()) } else { None }
    }).expect("Phase-1 local signals event");
    assert!(!phase1.is_empty(), "Phase 1 must surface extracted local signals immediately");
    assert!(phase1.iter().any(|s| s.title.contains("Tax rule")), "signals: {phase1:?}");

    let calls: Vec<_> = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "proactive_ideas").collect();
    assert_eq!(calls.len(), 1, "concurrent Default ProactiveIdeas call must be rejected");

    // S1c: Strictly tool-free, Effort::Medium, strict JSON schema, and grounded digest.
    assert_proactive_ideas_call(&calls[0]);

    // S1d: Max 4 ideas across 4 Creative Lenses, validated signal_ids lineage, never auto-starts threads.
    let ideas = h.events[mark0..].iter().rev().find_map(|e| {
        if let UiEvent::ProactiveIdeas { pending: false, ideas: Some(list), .. } = e { Some(list.clone()) } else { None }
    }).expect("ProactiveIdeas Phase-2 event");
    assert_eq!(ideas.len(), 4, "must cap ideas at 4 lenses");
    assert_eq!(ideas[0].lens, IdeaLens::NextLeap);
    assert!(ideas[0].why_now.contains("t-0001"), "historical t-NNNN lineage must be preserved");
    assert_eq!(ideas[1].signal_ids, vec!["sig-dec-1".to_owned()], "invalid signal_ids must be stripped");
    assert!(!ideas[2].signal_ids.is_empty(), "empty signal_ids must fall back to valid signal");
    assert_eq!(h.threads().len(), threads_before, "ProactiveIdeas must never auto-start threads");

    verify_weave_park_and_pause(&mut h, &phase1[0].id);
}

fn verify_weave_park_and_pause(h: &mut H, sig_id: &str) {
    use loom_core::hub::Command;
    use loom_core::ideas::SynthMode;
    let mark_w = h.events.len();
    h.hub.send(Command::ProactiveIdeas { slug: "demo".into(), mode: SynthMode::WeaveCrossover([sig_id.to_owned(), sig_id.to_owned()]) });
    h.wait("woven arrived", 15.0, |h| h.events[mark_w..].iter().any(|e| matches!(e, UiEvent::ProactiveIdeas { pending: false, ideas: Some(_), .. })));
    let woven = h.events[mark_w..].iter().rev().find_map(|e| if let UiEvent::ProactiveIdeas { pending: false, ideas: Some(list), .. } = e { Some(list.clone()) } else { None }).unwrap_or_default();
    assert_eq!(woven.len(), 1);
    assert!(woven[0].is_woven);

    let mark_p = h.events.len();
    h.hub.send(Command::Plan { slug: "demo".into(), op_id: 77, op: loom_core::plan::PlanOp::AddLooseThread { title: "Verify receipt formatting".into(), provenance: Some("Constellation · Wild Card".into()) } });
    h.wait("parked in plan", 5.0, |h| h.events[mark_p..].iter().any(|e| matches!(e, UiEvent::Plan { applied_op: Some(77), text, .. } if text.contains("Verify receipt formatting"))));

    let mark = h.events.len();
    h.hub.send(Command::Pause { slug: "demo".into() });
    h.settle();
    let calls_before_pause = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "proactive_ideas").count();
    h.hub.send(Command::ProactiveIdeas { slug: "demo".into(), mode: SynthMode::Default });
    h.wait("paused rejection", 5.0, |h| h.events[mark..].iter().any(|e| matches!(e, UiEvent::ProactiveIdeas { pending: false, error: Some(err), .. } if err.contains("paused"))));
    h.settle();
    let total_calls = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "proactive_ideas").count();
    assert_eq!(total_calls, calls_before_pause, "paused project must not spawn a ProactiveIdeas oneshot");
}

#[test]
fn ideas_cold_start_and_dismiss_persists_caps_at_50_injects_into_digest_filters_and_undoes() {
    use loom_core::hub::Command;
    use loom_core::ideas::SynthMode;
    let rules = json!([
        {
            "when": {"role": "proactive_ideas"},
            "envelope": {
                "ideas": [
                    {"title": "Audit checkout retries", "lens": "friction_killer", "hook": "Harden retries.", "why_now": "Matches decision.", "prompt": "Audit retries.", "signal_ids": []},
                    {"title": "Add keyboard shortcut cheatsheet", "lens": "unfinished", "hook": "Show shortcuts.", "why_now": "Open step.", "prompt": "Add cheatsheet.", "signal_ids": []}
                ]
            }
        }
    ]);
    let mut h = H::new("ideas-dismiss-undo", rules);

    // ColdStart on 0-thread, 0-context project: returns 3 starter sparks at 0 LLM tokens!
    let mark_cs = h.events.len();
    h.hub.send(Command::ProactiveIdeas { slug: "demo".into(), mode: SynthMode::Default });
    h.wait("cold start starters", 5.0, |h| {
        h.events[mark_cs..].iter().any(|e| matches!(e, UiEvent::ProactiveIdeas { pending: false, starters, .. } if starters.len() == 3))
    });
    assert_eq!(h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "proactive_ideas").count(), 0, "ColdStart must cost 0 LLM tokens");

    // Dismiss one idea and verify persistence in ideas_dismissed.json.
    h.hub.send(Command::DismissIdea { slug: "demo".into(), title: "Audit checkout retries".into(), undo: false });
    // A dismissal emits no event, so `settle` can return before the hub has read the command.
    h.wait("the dismissal saved", 5.0, |h| h.store.ideas_dismissed("demo") == ["Audit checkout retries"]);

    // Steered synthesis runs even on 0-thread project: digest includes Recently dismissed, and post-filter rejects the dismissed title.
    let mark = h.events.len();
    h.hub.send(Command::ProactiveIdeas { slug: "demo".into(), mode: SynthMode::Steered("checkout ergonomics".into()) });
    h.wait("filtered ideas", 15.0, |h| {
        h.events[mark..].iter().any(|e| matches!(e, UiEvent::ProactiveIdeas { pending: false, ideas: Some(_), .. }))
    });
    h.settle();
    let calls: Vec<_> = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "proactive_ideas").collect();
    let prompt = calls.last().and_then(|c| c.get("prompt")).and_then(|v| v.as_str()).unwrap_or("");
    assert!(prompt.contains("## Recently dismissed (do NOT resurface)"), "missing dismissed section: {prompt}");
    assert!(prompt.contains("Audit checkout retries"), "missing dismissed title in digest: {prompt}");
    let ideas = h.events[mark..].iter().rev().find_map(|e| {
        if let UiEvent::ProactiveIdeas { pending: false, ideas: Some(list), .. } = e { Some(list.clone()) } else { None }
    }).expect("ideas event");
    assert_eq!(ideas.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), vec!["Add keyboard shortcut cheatsheet"]);

    // Undo dismissal: removes entry from ideas_dismissed.json and allows the idea again.
    h.hub.send(Command::DismissIdea { slug: "demo".into(), title: "Audit checkout retries".into(), undo: true });
    h.wait("the dismissal undone", 5.0, |h| h.store.ideas_dismissed("demo").is_empty());

    let mark2 = h.events.len();
    h.hub.send(Command::ProactiveIdeas { slug: "demo".into(), mode: SynthMode::Steered("checkout ergonomics".into()) });
    h.wait("restored ideas", 15.0, |h| {
        h.events[mark2..].iter().any(|e| matches!(e, UiEvent::ProactiveIdeas { pending: false, ideas: Some(_), .. }))
    });
    h.settle();
    let ideas2 = h.events[mark2..].iter().rev().find_map(|e| {
        if let UiEvent::ProactiveIdeas { pending: false, ideas: Some(list), .. } = e { Some(list.clone()) } else { None }
    }).expect("ideas2 event");
    assert_eq!(ideas2.len(), 2);

    // Cap enforcement: dismissing 55 titles keeps only the newest 50.
    for i in 0..55 {
        h.hub.send(Command::DismissIdea { slug: "demo".into(), title: format!("Dismissed item {i:02}"), undo: false });
    }
    h.wait("the last dismissal saved", 10.0, |h| h.store.ideas_dismissed("demo").first().is_some_and(|t| t == "Dismissed item 54"));
    let capped = h.store.ideas_dismissed("demo");
    assert_eq!(capped.len(), 50);
    assert_eq!(capped[49], "Dismissed item 05");
}

#[expect(clippy::expect_used, reason = "test helper")]
fn seed_idea_outcome_harness() -> H {
    use loom_core::model::{PipelineEvent, PipelineOutcome, TurnPhase};
    let rules = json!([
        {"when": {"role": "proactive_ideas"}, "envelope": {"ideas": [
            {"title": "Eliminate verification fix churn", "lens": "friction_killer", "hook": "Stop repeated verification_fix loops.", "why_now": "pipeline.jsonl shows repeated churn.", "prompt": "work-churn", "signal_ids": ["sig-pip-1"]},
            {"title": "Reorganize subsystem memory hub", "lens": "wild_card", "hook": "Split coordinator hub notes.", "why_now": "Memory hub is growing.", "prompt": "work-hub", "signal_ids": ["sig-hub-1"]}
        ]}},
        thread_rule("work-churn", work_script("churn_fix.txt", "fixed churn")),
    ]);
    let h = H::new("ideas-outcome-loop", rules);
    let _ = h.store.append_pipeline("demo", &PipelineEvent::new("t-0000", TurnPhase::VerificationFix, "auto", 2_000, PipelineOutcome::Churn));
    let mem = loom_core::memory::Memory::new(h.store.memory_dir("demo"));
    mem.ensure().expect("ensure mem");
    mem.write_hub("coordinator.md", "# Coordinator Hub\n\nCentral orchestration notes.", 1_000).expect("write hub");
    h
}

#[test]
fn idea_outcome_telemetry_records_lifecycle_and_injects_signal_weights() {
    use loom_core::hub::{Command, MergeTarget};
    use loom_core::ideas::{IdeaLens, IdeaOutcomeKind, SignalKind, SynthMode};
    use loom_core::model::StateKind;

    let mut h = seed_idea_outcome_harness();

    // 1. Trigger ProactiveIdeas -> records Shown events keyed by lens + signal_kinds.
    let mark = h.events.len();
    h.hub.send(Command::ProactiveIdeas { slug: "demo".into(), mode: SynthMode::Default });
    h.wait("ideas shown", 15.0, |h| h.events[mark..].iter().any(|e| matches!(e, UiEvent::ProactiveIdeas { pending: false, ideas: Some(list), .. } if list.len() == 2)));
    let shown: Vec<_> = h.store.ideas_outcomes("demo").into_iter().filter(|e| e.event == IdeaOutcomeKind::Shown).collect();
    assert_eq!(shown.len(), 2, "expected 2 Shown events: {shown:?}");
    assert!(shown.iter().any(|e| e.lens == IdeaLens::FrictionKiller && e.signal_kinds == vec![SignalKind::Pipeline]));
    assert!(shown.iter().any(|e| e.lens == IdeaLens::WildCard && e.signal_kinds == vec![SignalKind::MemoryHub]));

    // 2. Dismiss hub idea -> records Dismissed; Undo reverts Dismissed; Dismiss again persists it.
    h.hub.send(Command::DismissIdea { slug: "demo".into(), title: "Reorganize subsystem memory hub".into(), undo: false });
    h.settle();
    assert_eq!(h.store.ideas_outcomes("demo").iter().filter(|e| e.event == IdeaOutcomeKind::Dismissed).count(), 1);
    h.hub.send(Command::DismissIdea { slug: "demo".into(), title: "Reorganize subsystem memory hub".into(), undo: true });
    h.settle();
    assert_eq!(h.store.ideas_outcomes("demo").iter().filter(|e| e.event == IdeaOutcomeKind::Dismissed).count(), 0);
    h.hub.send(Command::DismissIdea { slug: "demo".into(), title: "Reorganize subsystem memory hub".into(), undo: false });
    h.settle();
    let dismissed: Vec<_> = h.store.ideas_outcomes("demo").into_iter().filter(|e| e.event == IdeaOutcomeKind::Dismissed).collect();
    assert_eq!(dismissed.len(), 1);
    assert_eq!((dismissed[0].lens, &dismissed[0].signal_kinds), (IdeaLens::WildCard, &vec![SignalKind::MemoryHub]));

    // 3. Launch pipeline idea -> attaches idea_lineage on ThreadMeta and records Launched.
    h.hub.send(Command::StartThread { slug: "demo".into(), title: "Eliminate verification fix churn".into(), prompt: "work-churn".into(), repo: Some("demo".into()) });
    h.wait("idea thread ready", 25.0, |h| h.state("t-0001") == Some(StateKind::ReadyForReview));
    let launched: Vec<_> = h.store.ideas_outcomes("demo").into_iter().filter(|e| e.event == IdeaOutcomeKind::Launched).collect();
    assert_eq!(launched.len(), 1);
    assert_eq!((launched[0].lens, &launched[0].signal_kinds, launched[0].thread.as_deref()), (IdeaLens::FrictionKiller, &vec![SignalKind::Pipeline], Some("t-0001")));
    assert!(h.thread("t-0001").and_then(|t| t.idea_lineage).is_some());

    // 4. Merge spawned thread -> records Landed exactly once.
    h.hub.send(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: MergeTarget::LocalOnly });
    h.wait("idea thread merged", 20.0, |h| h.state("t-0001") == Some(StateKind::Resolved));
    h.settle();
    let landed: Vec<_> = h.store.ideas_outcomes("demo").into_iter().filter(|e| e.event == IdeaOutcomeKind::Landed).collect();
    assert_eq!(landed.len(), 1, "Landed must be recorded exactly once: {landed:?}");
    assert_eq!((landed[0].lens, &landed[0].signal_kinds, landed[0].thread.as_deref()), (IdeaLens::FrictionKiller, &vec![SignalKind::Pipeline], Some("t-0001")));

    // 5. Next ProactiveIdeas synthesis prompt injects Signal engagement summary ranking pipeline > hub while keeping all 4 lenses.
    let mark2 = h.events.len();
    h.hub.send(Command::ProactiveIdeas { slug: "demo".into(), mode: SynthMode::Default });
    h.wait("second synthesis done", 15.0, |h| h.events[mark2..].iter().any(|e| matches!(e, UiEvent::ProactiveIdeas { pending: false, ideas: Some(_), .. })));
    let calls: Vec<_> = h.calls().into_iter().filter(|c| c["env"]["LOOM_ROLE"] == "proactive_ideas").collect();
    let prompt = calls.last().and_then(|c| c.get("prompt")).and_then(|v| v.as_str()).unwrap_or("");
    assert!(prompt.contains("## Signal engagement (rolling history)"), "missing signal weights section: {prompt}");
    assert!(prompt.contains("- pipeline: 1 launched (1 landed), 0 dismissed [prefer]"), "missing pipeline weight: {prompt}");
    assert!(prompt.contains("- hub: 0 launched, 1 dismissed [de-emphasize]"), "missing hub weight: {prompt}");
    assert!(prompt.contains("all 4 lenses (next_leap, friction_killer, wild_card, unfinished)"), "must keep all 4 lenses represented: {prompt}");
}

