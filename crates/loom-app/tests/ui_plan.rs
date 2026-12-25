//! The Plan tab: the coordinator writes the plan, the queue footer and the Overview show it, and
//! "since you looked" marks what changed between visits.

mod common;
use common::*;
use loom_app::state::OverviewTab;
use rune::{Key, KeyEvent, Mods};
use serde_json::json;

fn plan_v1() -> String {
    "## Goal\n\nShip it.\n\n## To do\n\n- [ ] Fix the flaky login test. — @t-0001\n- [ ] Later: tidy the docs.\n\n## Done\n\n- [x] Map the repository.\n".to_owned()
}

fn plan_v2() -> String {
    "## Goal\n\nShip it.\n\n## To do\n\n- [ ] Fix the flaky login test. — @t-0001\n- [ ] Write the release notes.\n- [ ] Later: tidy the docs.\n\n## Done\n\n- [x] Map the repository.\n".to_owned()
}

fn plan_v3_new_goal() -> String {
    "## Goal\n\nShip it with telemetry and rollback guardrails.\n\n## To do\n\n- [ ] Fix the flaky login test. — @t-0001\n- [ ] Write the release notes.\n- [ ] Later: tidy the docs.\n\n## Done\n\n- [x] Map the repository.\n".to_owned()
}

fn assert_goal_change_unfolds_and_refolds(rt: &mut rune::Runtime<loom_app::state::UiState>) {
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    pump_until(rt, 5.0, "closed before goal change", |rt| !rt.state.overview_open);
    send_message(rt, "Please rewrite goal");
    pump_until(rt, 20.0, "goal rewritten", |rt| rt.state.view().is_some_and(|v| v.plan.contains("telemetry and rollback guardrails")));
    click(rt, "needs-sheet-plan");
    pump_until(rt, 5.0, "changed Goal auto-unfolded", |rt| has(rt, "plan-goal-card"));
    assert!(text_under(rt, "plan-freshness").ends_with("1 change since you looked"));
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    pump_until(rt, 5.0, "closed after seeing goal", |rt| !rt.state.overview_open);
    click(rt, "needs-sheet-plan");
    pump_until(rt, 5.0, "reopened with seen goal", |rt| has(rt, "plan-tab"));
    assert!(!has(rt, "plan-goal-card"), "Goal folds again once the change has been seen");
}

#[test]
fn the_plan_tab_shows_the_coordinators_plan_and_what_changed_since_you_looked() {
    let rules = json!([
        quiet_reports(), // first: the thread's report also says "flaky login", and must not start the first rule again
        coord("flaky login", "Started it.", json!([
            {"type": "start_thread", "title": "Fix flaky login", "prompt": "do the work", "repo": "demo", "kind": "code"},
            {"type": "update_plan", "markdown": plan_v1()}
        ])),
        coord("release notes", "Added it to the plan.", json!([{"type": "update_plan", "markdown": plan_v2()}])),
        coord("rewrite goal", "Updated the goal.", json!([{"type": "update_plan", "markdown": plan_v3_new_goal()}])),
        {"when": {"role": "thread", "contains": "do the work"}, "script": [{"report": {"status": "done", "summary": "Fixed the flaky login test"}}]},
    ]);
    let f = Fake::new("plan-tab", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);

    // Before a plan exists the footer says "Plan" and the tab says how to get one.
    send_message(&mut rt, "Fix the flaky login test");
    pump_until(&mut rt, 20.0, "the footer counts the plan", |rt| text_under(rt, "needs-sheet-plan") == "Plan 1/2");

    // The footer opens the sheet on the Plan tab: progress, the age line, sections and steps.
    click(&mut rt, "needs-sheet-plan");
    pump_until(&mut rt, 5.0, "the plan tab", |rt| has(rt, "plan-tab"));
    assert_eq!(rt.state.tab, OverviewTab::Plan);
    assert_eq!(text_under(&rt, "plan-progress"), "1 of 2 done", "the Later idea does not count");
    assert_eq!(text_under(&rt, "plan-section:1:head"), "To do\n1 · 1 later", "To do section count reconciles planned + later with progress header");
    assert!(!has(&rt, "plan-goal-card"), "Goal starts folded by default");
    assert!(text_under(&rt, "plan-freshness").starts_with("Updated just now"), "{}", text_under(&rt, "plan-freshness"));
    assert!(!text_under(&rt, "plan-freshness").contains("since you looked"), "a first look marks nothing");
    assert!(!has(&rt, "plan-step:1:mark"));
    // The step's link shows as the thread's state and title (never its id), not as text.
    assert_eq!(text_under(&rt, "plan-step:0:text"), "Fix the flaky login test.");
    assert!(has(&rt, "plan-step:0:thread"));
    assert_eq!(text_under(&rt, "plan-step:0:title"), "Fix flaky login");
    assert!(!text_under(&rt, "plan-step:0:thread").contains("t-0001"), "{}", text_under(&rt, "plan-step:0:thread"));
    assert_eq!(text_under(&rt, "plan-step:1:label"), "Later");
    // Goal and an all-done section start folded; a press opens one.
    assert!(!has(&rt, "plan-step:2"), "Done is folded");
    click(&mut rt, "plan-section:2:head");
    pump_until(&mut rt, 2.0, "Done opens", |rt| has(rt, "plan-step:2"));

    // The plan changes while the tab shows: the new step is marked, and stays marked.
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    pump_until(&mut rt, 5.0, "the sheet has gone", |rt| !rt.state.overview_open && !has(rt, "overview-layer"));
    send_message(&mut rt, "Add the release notes to the plan");
    pump_until(&mut rt, 20.0, "the new plan", |rt| text_under(rt, "needs-sheet-plan") == "Plan 1/3");
    click(&mut rt, "needs-sheet-plan");
    pump_until(&mut rt, 5.0, "the mark", |rt| text_under(rt, "plan-step:1:mark") == "New");
    assert!(text_under(&rt, "plan-freshness").ends_with("1 change since you looked"));
    assert_eq!(text_under(&rt, "plan-step:1:text"), "Write the release notes.");

    // Leave and come back: the marks are gone, because that is what was seen (4 steps + 1 goal hash).
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    pump_until(&mut rt, 5.0, "closed", |rt| !rt.state.overview_open);
    click(&mut rt, "needs-sheet-plan");
    pump_until(&mut rt, 5.0, "the tab again", |rt| has(rt, "plan-tab"));
    assert!(!has(&rt, "plan-step:1:mark"));
    assert!(!has(&rt, "plan-goal-card"), "unchanged Goal stays folded");
    assert!(rt.state.prefs().plan_seen.get("demo").is_some_and(|k| k.len() == 5), "what was seen is saved with the window's state");

    assert_goal_change_unfolds_and_refolds(&mut rt);

    // A step's thread opens that thread and closes the sheet.
    click(&mut rt, "plan-step:0:thread");
    pump_until(&mut rt, 5.0, "the thread", |rt| !rt.state.overview_open && rt.state.open_thread.as_deref() == Some("t-0001"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[cfg(test)]
fn rect_of(rt: &rune::Runtime<loom_app::state::UiState>, key: &str) -> [f32; 4] {
    rt.elements()
        .iter()
        .find(|e| e.key.as_deref() == Some(key))
        .map(|e| e.rect)
        .unwrap_or_else(|| panic!("no element with key {key}"))
}

fn assert_plan_rails_and_zero_cls(rt: &mut rune::Runtime<loom_app::state::UiState>) {
    let dialog_r = rect_of(rt, "overview-dialog");
    let goal_r = rect_of(rt, "plan-goal-card");
    let steps_r = rect_of(rt, "plan-steps:1:0");
    let loose_r = rect_of(rt, "plan-loose:list");
    assert!((goal_r[0] - (dialog_r[0] + loom_app::theme::SHEET_PAD)).abs() < 1.5, "Goal card rail mismatch: goal={} dialog={}", goal_r[0], dialog_r[0]);
    assert!((goal_r[0] - steps_r[0]).abs() < 0.5, "To-do card rail mismatch: goal={} steps={}", goal_r[0], steps_r[0]);
    assert!((goal_r[0] - loose_r[0]).abs() < 0.5, "Loose threads rail mismatch: goal={} loose={}", goal_r[0], loose_r[0]);
    let (row0_before, row1_before, loose0_before) = (rect_of(rt, "plan-step:0"), rect_of(rt, "plan-step:1"), rect_of(rt, "plan-loose:0"));
    rt.pointer_move(row0_before[0] + 40.0, row0_before[1] + 10.0);
    for _ in 0..6 { rt.frame(1.0 / 60.0); }
    assert_eq!(row0_before, rect_of(rt, "plan-step:0"), "0 px CLS violated on hovered To-do row");
    assert_eq!(row1_before, rect_of(rt, "plan-step:1"), "0 px CLS violated on sibling To-do row");
    rt.pointer_move(loose0_before[0] + 40.0, loose0_before[1] + 10.0);
    for _ in 0..6 { rt.frame(1.0 / 60.0); }
    assert_eq!(loose0_before, rect_of(rt, "plan-loose:0"), "0 px CLS violated on hovered Loose-thread row");
}

#[test]
fn upgraded_plan_sheet_verifies_zero_cls_shared_rail_undo_and_poka_yoke_actions() {
    let rich_plan = "## Goal\n\nShip reliable checkout.\n\n## To do\n\n- [ ] Verify that very long multi-clause task descriptions wrap cleanly to two or three lines without ever colliding with the trailing hover actions or shifting row height when the pointer enters — @t-0001\n- [ ] Add Developer ID notarization for the checkout helper\n- [ ] Clean up orphaned thread reference — @t-9999\n\n## Loose threads\n\n- [ ] Cache HostCheck receipts by content hash | from chat 4d ago: \"skip clean rebases\"\n- [ ] Subtle chime on Land | deferred 6d ago\n\n## Done\n\n- [x] Prior win\n\n## Decisions\n\n- Keep two tabs.\n";
    let rules = json!([
        coord("seed plan", "Seeded.", json!([
            {"type": "start_thread", "title": "Fix flaky login", "prompt": "do login work", "repo": "demo", "kind": "code"},
            {"type": "update_plan", "markdown": rich_plan}
        ])),
        {"when": {"role": "plan_goal"}, "envelope": {"goal": "Coordinator refreshed checkout goal."}},
        quiet_reports(),
        {"when": {"role": "thread"}, "script": [{"report": {"status": "done", "summary": "Finished"}}]},
    ]);
    let f = Fake::new("plan-safeguards", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "seed plan");
    pump_until(&mut rt, 20.0, "seeded plan", |rt| text_under(rt, "needs-sheet-plan") == "Plan 1/4");
    click(&mut rt, "needs-sheet-plan");
    pump_until(&mut rt, 5.0, "plan tab open", |rt| has(rt, "plan-step:0") && has(rt, "plan-loose:0"));
    assert!(!has(&rt, "plan-goal-card"), "Goal starts folded by default when unchanged");
    click(&mut rt, "plan-section:0:head");
    pump_until(&mut rt, 2.0, "Goal unfolded", |rt| has(rt, "plan-goal-card"));
    for _ in 0..10 { rt.frame(1.0 / 60.0); }
    assert_plan_rails_and_zero_cls(&mut rt);

    let before_toggle = rt.state.view().unwrap().plan.clone();
    click(&mut rt, "plan-step:1:check");
    pump_until(&mut rt, 5.0, "optimistic done + undo bar", |rt| rt.state.view().unwrap().plan.contains("- [x] Add Developer ID notarization") && has(rt, "plan-undo"));
    click(&mut rt, "plan-undo");
    pump_until(&mut rt, 5.0, "undo restored exact plan", |rt| rt.state.view().unwrap().plan == before_toggle);

    let before_dismiss = rt.state.view().unwrap().plan.clone();
    reveal(&mut rt, "plan-loose:0:dismiss");
    click(&mut rt, "plan-loose:0:dismiss");
    pump_until(&mut rt, 5.0, "dismissed to Decisions + undo", |rt| rt.state.view().unwrap().plan.contains("- Won't do: Cache HostCheck receipts by content hash.") && has(rt, "plan-undo"));
    click(&mut rt, "plan-undo");
    pump_until(&mut rt, 5.0, "undo restored loose thread", |rt| rt.state.view().unwrap().plan == before_dismiss);

    assert!(has(&rt, "plan-step:0:open") && !has(&rt, "plan-step:0:start") && has(&rt, "plan-step:1:start"));
    assert!(!has(&rt, "plan-step:2:start") && !has(&rt, "plan-step:2:open") && has(&rt, "plan-step:2:discuss"));

    reveal(&mut rt, "plan-goal-refresh");
    click(&mut rt, "plan-goal-refresh");
    pump_until(&mut rt, 10.0, "inline refresh preview", |rt| has(rt, "plan-goal-proposal"));
    assert!(rt.state.view().unwrap().plan.contains("Ship reliable checkout."), "Refresh must not overwrite before Accept");
    click(&mut rt, "plan-goal-accept");
    pump_until(&mut rt, 5.0, "goal accepted", |rt| rt.state.view().unwrap().plan.contains("Coordinator refreshed checkout goal.") && !has(rt, "plan-goal-proposal"));

    let conv_len_before = rt.state.view().unwrap().conv.len();
    reveal(&mut rt, "plan-step:1:discuss");
    click(&mut rt, "plan-step:1:discuss");
    pump_until(&mut rt, 5.0, "composer pre-filled", |rt| !rt.state.overview_open && rt.state.draft.text.contains("Add Developer ID notarization"));
    assert_eq!(rt.state.view().unwrap().conv.len(), conv_len_before, "Discuss must never auto-send");
    loom_app::bridge::shutdown(&mut rt.state);
}

fn assert_breaker_recovery_flow(rt: &mut rune::Runtime<loom_app::state::UiState>, slug: &str) {
    use loom_core::hub::Command;
    use loom_core::schedule::{CatchUpPolicy, ScheduleOp, SchedulePauseReason, SchedulePreset, ScheduleScope, ScheduledJobDraft};
    rt.state.send(Command::Schedule {
        slug: slug.to_owned(),
        op: ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Flaky sweep".into(), prompt: "always fail".into(),
            preset: SchedulePreset::Hourly { minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }),
    });
    pump_until(rt, 5.0, "second job synced", |rt| rt.state.view().is_some_and(|v| v.schedules.jobs.len() == 2));
    let fail_id = rt.state.view().and_then(|v| v.schedules.jobs.get(1)).map(|j| j.id.clone()).unwrap_or_default();
    assert!(!fail_id.is_empty(), "expected second scheduled job id");
    for attempt in 1..=3u8 {
        rt.state.send(Command::Schedule { slug: slug.to_owned(), op: ScheduleOp::RunNow { job_id: fail_id.clone() } });
        pump_until(rt, 20.0, &format!("failure {attempt}/3 settled"), |rt| {
            rt.state.view().is_some_and(|v| v.schedules.jobs.iter().any(|j| j.id == fail_id && j.consecutive_failures >= attempt && j.active_tid.is_none()))
        });
    }
    pump_until(rt, 5.0, "breaker recovery card visible in Needs you", |rt| {
        rt.state.view().is_some_and(|v| v.schedules.jobs.iter().any(|j| j.id == fail_id && matches!(j.pause_reason, Some(SchedulePauseReason::FailureBreaker { failures: 3, .. }))))
            && has(rt, &format!("needs-sched:{fail_id}"))
    });
    assert!(has(rt, &format!("needs-sched:{fail_id}:resume")) && has(rt, &format!("needs-sched:{fail_id}:edit")));
    click(rt, &format!("needs-sched:{fail_id}:resume"));
    pump_until(rt, 5.0, "resumed job clears recovery card", |rt| {
        !has(rt, &format!("needs-sched:{fail_id}"))
            && rt.state.view().is_some_and(|v| v.schedules.jobs.iter().any(|j| j.id == fail_id && !j.paused && j.consecutive_failures == 0))
    });
    rt.update(|s, _| s.open_overview(OverviewTab::Scheduled));
    pump_until(rt, 5.0, "scheduled tab rendered", |rt| has(rt, "sched-tab") && has(rt, &format!("sched-edit:{fail_id}")));
    // Safeguard 9: Edit action loads existing job and allows selecting all 6 presets (e.g. Weekly Mon 8:00 AM, idx 3).
    click(rt, &format!("sched-edit:{fail_id}"));
    pump_until(rt, 5.0, "edit form opened", |rt| has(rt, "sched-form-preset-0") && has(rt, "sched-form-preset-1") && rt.state.schedule_form.editing_id.as_deref() == Some(fail_id.as_str()));
    rt.update(|s, _| s.schedule_form.preset_idx = 3);
    click(rt, "sched-form-save");
    pump_until(rt, 5.0, "updated cadence persisted", |rt| {
        rt.state.view().is_some_and(|v| v.schedules.jobs.iter().any(|j| j.id == fail_id && matches!(j.preset, SchedulePreset::Weekly { weekday: 1, hour: 8, minute: 0 })))
    });
}

#[test]
fn quiet_scheduled_run_adds_zero_needs_you_and_zero_os_alerts_and_breaker_shows_recovery_card() {
    use loom_app::notify::Recorder;
    use loom_core::hub::Command;
    use loom_core::schedule::{CatchUpPolicy, ScheduleOp, SchedulePreset, ScheduleScope, ScheduledJobDraft};
    use std::sync::Arc;

    let rules = json!([
        quiet_reports(),
        {"when": {"role": "thread", "contains": "clean nightly audit"}, "script": [{"report": {"status": "done", "summary": "All 48 crates clean"}}]},
        {"when": {"role": "thread", "contains": "always fail"}, "fail": "cargo audit offline"},
    ]);
    let f = Fake::new("sched-ui-quiet", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    let slug = rt.state.current.clone().unwrap();
    let recorder = Arc::new(Recorder { focused: false, ..Recorder::new(true) });
    rt.state.poster = recorder.clone();

    rt.state.send(Command::Schedule {
        slug: slug.clone(),
        op: ScheduleOp::Upsert(ScheduledJobDraft {
            id: None, name: "Nightly audit".into(), prompt: "clean nightly audit".into(),
            preset: SchedulePreset::Daily { hour: 2, minute: 0 }, scope: ScheduleScope::Research, catch_up: CatchUpPolicy::Coalesce,
        }),
    });
    pump_until(&mut rt, 5.0, "schedule synced", |rt| rt.state.view().is_some_and(|v| !v.schedules.jobs.is_empty()));
    let job_id = rt.state.view().unwrap().schedules.jobs[0].id.clone();

    rt.state.send(Command::Schedule { slug: slug.clone(), op: ScheduleOp::RunNow { job_id } });
    pump_until(&mut rt, 20.0, "clean run landed in Coordinator away digest", |rt| {
        rt.state.view().is_some_and(|v| {
            v.schedules.jobs.iter().any(|j| matches!(j.last_outcome, Some(loom_core::schedule::ScheduleOutcome::Clean { .. })))
                && v.conv.iter().any(|e| matches!(&e.body, loom_core::model::ConvBody::Coordinator { event, .. } if event == "catch_up"))
        })
    });
    assert!(recorder.posted().is_empty(), "expected 0 OS alerts on clean run, got {:?}", recorder.posted());
    let needs_cards: Vec<_> = rt.elements().into_iter().filter_map(|e| e.key).filter(|k| {
        k.starts_with("needs-ask:") || k.starts_with("needs-sched:") || k.starts_with("needs-ready:") || k.starts_with("needs-stall:")
    }).collect();
    assert!(needs_cards.is_empty(), "expected 0 Needs you cards on clean run, got {needs_cards:?}");
    assert!(rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("away-summary:"))));

    assert_breaker_recovery_flow(&mut rt, &slug);
    loom_app::bridge::shutdown(&mut rt.state);
}
