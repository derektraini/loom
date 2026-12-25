//! Switching a pi thread's model in place, driven headless through the real app against the fake
//! pi: "Switch model" on a thread parked on its usage limit, and the coordinator's suggestion card.
//! Both keep the same pi process and history, and the header says which models the thread ran on.

mod common;
use common::*;
use loom_core::model::StateKind;
use serde_json::json;
use std::sync::Arc;

const NEON: &str = "google/gemini-4-argon";
const NO_THINK: &str = "google/gemini-no-think";

fn boot_with_pi(f: &Fake) -> rune::Runtime<loom_app::state::UiState> {
    let env = [("FAKEAGENT_SCENARIO", f.scenario.to_string_lossy().into_owned()), ("FAKEAGENT_LOG", f.log.to_string_lossy().into_owned())];
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let pi: Arc<dyn loom_engine::Provider> = Arc::new(loom_engine::testing::WithEnv::new(Arc::new(loom_engine::pi::Pi::at(loom_fakeagent::bin_path())), &env));
    boot(f.home.clone(), vec![f.provider(), pi])
}

fn pi_threads(rt: &mut rune::Runtime<loom_app::state::UiState>) {
    rt.update(|s, _| {
        let choice = loom_core::model::AgentChoice { provider: "pi".into(), model: "anthropic/claude-haiku-5-5".into(), effort: "low".into() };
        s.send(loom_core::hub::Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::Threads(choice) });
    });
    pump_until(rt, 5.0, "pi threads", |rt| rt.state.project().is_some_and(|p| p.threads.as_ref().is_some_and(|c| c.provider == "pi")));
    pump_until(rt, 20.0, "the pi probe lists models", |rt| rt.state.probes.iter().any(|p| p.provider == "pi" && p.models.iter().any(|m| m == NEON)));
}

fn pi_calls(f: &Fake, tid: &str) -> usize {
    std::fs::read_dir(&f.log).map(|d| d.filter_map(Result::ok).filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|s| s.contains("\"provider\": \"pi\"") && s.contains("\"role\": \"thread\"") && s.contains(tid))).count()).unwrap_or(0)
}

#[test]
fn a_parked_pi_thread_switches_model_and_carries_on_in_the_same_session() {
    let rules = json!([
        coord("park it", "Started **Park**.", json!([{"type": "start_thread", "title": "Park", "prompt": "hit the limit", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "hit the limit"}, "script": [{"text": "working"}, {"rate_limit": {}}]},
        {"when": {"role": "thread", "contains": "Switched to"}, "script": [{"report": {"status": "done", "summary": "finished on neon"}}]},
    ]);
    let f = Fake::new("pi-switch-parked", rules);
    let mut rt = boot_with_pi(&f);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pi_threads(&mut rt);
    send_message(&mut rt, "Please park it");
    pump_until(&mut rt, 20.0, "parked on the limit", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::WaitingOnYou && t.state.park().is_some()));

    rt.update(|s, _| s.open_thread = Some("t-0001".into()));
    pump_until(&mut rt, 5.0, "Switch model", |rt| has(rt, "thread-switch-model"));
    assert!(!has(&rt, "thread-handoff"), "a pi thread switches models in place");
    click(&mut rt, "thread-switch-model");
    let item = format!("thread-switch-model-{NEON}");
    pump_until(&mut rt, 5.0, "the model list", |rt| has(rt, &item));
    assert!(!has(&rt, "thread-switch-model-anthropic/claude-haiku-5-5"), "the current model is not offered");
    click(&mut rt, &item);

    pump_until(&mut rt, 20.0, "finished on neon", |rt| rt.state.thread("t-0001").is_some_and(|t| t.model == NEON && t.state.park().is_none() && t.state.kind() != StateKind::WaitingOnYou && t.turns == 2));
    // Neon has no `minimal`; the effort kept is one it has.
    assert!(rt.state.thread("t-0001").unwrap().thinking_levels.iter().any(|l| *l == rt.state.thread("t-0001").unwrap().effort));
    // The composer's model line names the model it runs on now; its tooltip lists the ones it ran on.
    let help = |rt: &rune::Runtime<loom_app::state::UiState>| rt.elements().into_iter().find(|e| e.key.as_deref() == Some("thread-composer-model")).and_then(|e| e.help).unwrap_or_default();
    pump_until(&mut rt, 5.0, "the model trail", |rt| help(rt).contains("then Gemini 4 Argon"));
    assert!(text_under(&rt, "thread-composer-model").starts_with("Gemini 4 Argon"), "{}", text_under(&rt, "thread-composer-model"));
    assert_eq!(pi_calls(&f, "t-0001"), 1, "the same pi process carried on");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn hidden_models_leave_the_thread_menu_but_the_threads_own_model_stays() {
    let rules = json!([
        coord("start it", "Started **Work**.", json!([{"type": "start_thread", "title": "Work", "prompt": "do some work", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "do some work"}, "script": [{"report": {"status": "done", "summary": "done"}}]},
    ]);
    let f = Fake::new("pi-hide-models", rules);
    let mut rt = boot_with_pi(&f);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pi_threads(&mut rt);
    send_message(&mut rt, "Please start it");
    pump_until(&mut rt, 20.0, "the first turn", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() != StateKind::Working));
    const HAIKU: &str = "anthropic/claude-haiku-5-5";
    assert_eq!(rt.state.thread("t-0001").unwrap().model, HAIKU);
    // The thread overflow (⋯) menu no longer duplicates model lists, effort levels, or Manage models….
    rt.update(|s, _| s.open_thread = Some("t-0001".into()));
    pump_until(&mut rt, 5.0, "thread menu", |rt| has(rt, "thread-menu"));
    click(&mut rt, "thread-menu");
    pump_until(&mut rt, 5.0, "thread menu list", |rt| has(rt, "thread-menu-list-menu"));
    assert!(!has(&rt, &format!("thread-menu-model-{HAIKU}")), "overflow menu omits models");
    assert!(!has(&rt, "thread-menu-effort-low"), "overflow menu omits effort levels");
    assert!(!has(&rt, "thread-menu-manage-models"), "overflow menu omits Manage models…");
    click(&mut rt, "thread-menu");

    let open_picker = |rt: &mut rune::Runtime<loom_app::state::UiState>| {
        rt.update(|s, _| s.open_thread = Some("t-0001".into()));
        pump_until(rt, 5.0, "model trigger", |rt| has(rt, "thread-composer-model"));
        click(rt, "thread-composer-model");
        pump_until(rt, 5.0, "the composer model picker", |rt| has(rt, &format!("model-deck-item:{HAIKU}")));
    };

    // Unset: every probed model shows. Manage models… in the composer model picker opens Loom Settings > Agents at Models.
    open_picker(&mut rt);
    assert!(has(&rt, &format!("model-deck-item:{NEON}")));
    click(&mut rt, "model-deck-manage");
    pump_until(&mut rt, 5.0, "Loom Settings > Agents", |rt| rt.state.screen == loom_app::state::Screen::LoomSettings && rt.state.loom_tab == loom_app::state::LoomTab::Agents && has(rt, "loom-settings-models"));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    // The page scrolls to Models (as far as its end allows): the heading and every switch show.
    let y_of = |rt: &rune::Runtime<loom_app::state::UiState>, key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect[1] + e.rect[3]).unwrap();
    let bottom = loom_app::SIZE.1;
    let head = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("loom-settings-models")).map(|e| e.rect[1]).unwrap();
    let last = y_of(&rt, "loom-settings-model-toggle:google/gemini-no-think");
    assert!(head > 0.0 && last < bottom, "Models shows in the window: {head}..{last} of {bottom}");

    // Hide a non-default model and the thread's own model: both are saved; the picker keeps Haiku.
    for m in [NO_THINK, HAIKU] {
        let key = format!("loom-settings-model-toggle:{m}");
        click(&mut rt, &key);
        pump_until(&mut rt, 5.0, "hidden", |rt| rt.state.app_settings.as_ref().is_some_and(|a| a.cfg.hidden_models.contains(m)));
    }
    let saved = || std::fs::read_to_string(f.home.join("config.json")).unwrap_or_default();
    pump_until(&mut rt, 5.0, "config.json holds the hidden models", |_| saved().contains(NO_THINK) && saved().contains(HAIKU));
    assert!(text_under(&rt, "loom-settings-models-group:google:count").contains("1 of 2 shown"), "{}", text_under(&rt, "loom-settings-models-group:google:count"));
    rt.update(|s, _| s.leave_loom_settings());
    open_picker(&mut rt);
    assert!(!has(&rt, &format!("model-deck-item:{NO_THINK}")), "a hidden model leaves the picker");
    assert!(has(&rt, "model-deck-item:anthropic/claude-opus-5-5"), "a shown model stays");
    assert!(has(&rt, &format!("model-deck-item:{HAIKU}")), "the thread's own hidden model stays");

    // Show all brings every model back.
    click(&mut rt, "model-deck-manage");
    pump_until(&mut rt, 5.0, "Show all models", |rt| has(rt, "loom-settings-models-show-all"));
    click(&mut rt, "loom-settings-models-show-all");
    pump_until(&mut rt, 5.0, "nothing hidden", |rt| rt.state.app_settings.as_ref().is_some_and(|a| a.cfg.hidden_models.is_empty()));
    pump_until(&mut rt, 5.0, "config.json has no hidden models", |_| !saved().contains("hidden_models"));
    loom_app::bridge::shutdown(&mut rt.state);
}

fn start_slow_midturn_thread() -> (Fake, rune::Runtime<loom_app::state::UiState>) {
    let rules = json!([
        coord("start slow", "Started **Slow**.", json!([{"type": "start_thread", "title": "Slow", "prompt": "do first turn", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "do first turn"}, "script": [{"report": {"status": "done", "summary": "turn one done"}}]},
        {"when": {"role": "thread", "contains": "slow second turn"}, "script": [
            {"fs": {"write": "midturn.txt", "content": "kept across switch\n"}},
            {"text": "tick ", "repeat": 400, "delay_ms": 50},
            {"report": {"status": "done", "summary": "slow finished on haiku"}}
        ]},
        {"when": {"role": "thread", "contains": "Your last turn was stopped to switch to"}, "script": [
            {"report": {"status": "done", "summary": "resumed and finished on opus"}}
        ]},
    ]);
    let f = Fake::new("pi-midturn-force-stop", rules);
    let mut rt = boot_with_pi(&f);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pi_threads(&mut rt);
    send_message(&mut rt, "Please start slow");
    pump_until(&mut rt, 20.0, "first turn done", |rt| rt.state.thread("t-0001").is_some_and(|t| t.turns == 1 && t.state.kind() != StateKind::Working));

    rt.update(|s, _| s.open_thread("t-0001"));
    rt.update(|s, _| s.send(loom_core::hub::Command::Send {
        slug: "demo".into(),
        target: loom_core::model::Target::Thread("t-0001".into()),
        text: "slow second turn".into(),
        mode: loom_core::hub::SendMode::Now,
    }));
    pump_until(&mut rt, 10.0, "thread working mid-turn", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Working));
    (f, rt)
}

#[test]
fn changing_thread_model_or_effort_mid_turn_offers_apply_after_turn_and_force_stop_resume() {
    const OPUS: &str = "anthropic/claude-opus-5-5";
    const HAIKU: &str = "anthropic/claude-haiku-5-5";
    let (_f, mut rt) = start_slow_midturn_thread();

    // Open composer model picker, pick Opus, then single-click Effort and pick High.
    click(&mut rt, "thread-composer-model");
    pump_until(&mut rt, 5.0, "model deck open", |rt| has(rt, &format!("model-deck-item:{OPUS}")));
    click(&mut rt, &format!("model-deck-item:{OPUS}"));
    pump_until(&mut rt, 5.0, "pending switch card appears in popover and banner", |rt| {
        has(rt, "model-deck-pending-switch")
            && has(rt, "model-deck-force-switch")
            && has(rt, "model-deck-after-turn")
            && has(rt, "model-deck-cancel-switch")
            && has(rt, "thread-pending-model")
            && has(rt, "thread-pending-model-force")
    });
    assert_eq!(text_under(&rt, "thread-composer-model"), "Claude Haiku 5.5", "running model stays on trigger while pending");

    click(&mut rt, "thread-composer-effort");
    pump_until(&mut rt, 5.0, "effort deck open with pending action", |rt| {
        has(rt, "effort-deck-effort:high") && has(rt, "effort-deck-pending-switch") && has(rt, "effort-deck-force-switch")
    });
    click(&mut rt, "effort-deck-effort:high");
    pump_until(&mut rt, 5.0, "pending effort updated to high", |rt| {
        rt.state.thread("t-0001").is_some_and(|t| t.pending_model.as_ref().is_some_and(|pm| pm.model == OPUS && pm.effort == "high"))
    });

    click(&mut rt, "effort-deck-after-turn");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "effort-deck-popover"), "Apply after turn closes popover");
    assert!(has(&rt, "thread-pending-model-force"), "banner keeps Force stop & resume accessible");
    assert_eq!(rt.state.thread("t-0001").unwrap().model, HAIKU, "still running on Haiku");

    click(&mut rt, "thread-pending-model-force");
    pump_until(&mut rt, 20.0, "resumed and finished on Opus high", |rt| {
        rt.state.thread("t-0001").is_some_and(|t| {
            t.model == OPUS && t.effort == "high" && t.pending_model.is_none() && t.state.kind() == StateKind::ReadyForReview && t.last_report.contains("resumed and finished on opus")
        })
    });
    let tr = rt.state.view().unwrap().transcripts.get("t-0001").unwrap();
    assert!(tr.iter().any(|i| i.text().contains("do first turn")), "prior user prompt preserved");
    assert!(tr.iter().any(|i| i.text().contains("Stopped turn and switched to Claude Opus 5.5")), "switch note recorded");
    let wt = std::path::PathBuf::from(&rt.state.thread("t-0001").unwrap().cwd);
    assert_eq!(std::fs::read_to_string(wt.join("midturn.txt")).unwrap_or_default(), "kept across switch\n");
    assert!(rt.state.thread("t-0001").unwrap().model_trail().contains(&HAIKU.to_owned()));
    assert!(rt.state.thread("t-0001").unwrap().model_trail().contains(&OPUS.to_owned()));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn changing_coordinator_model_mid_turn_offers_force_stop_and_rerun() {
    const OPUS: &str = "anthropic/claude-opus-5-5";
    let rules = json!([
        {"when": {"role": "coordinator", "event_contains": "slow coord turn", "not_contains": "Stopped turn and switched Coordinator"}, "delay_ms": 6000, "envelope": {"say": "Old slow coordinator reply.", "actions": []}},
        {"when": {"role": "coordinator", "event_contains": "slow coord turn", "contains": "Stopped turn and switched Coordinator"}, "envelope": {"say": "Fast re-run on Opus.", "actions": []}},
        {"when": {"role": "coordinator", "event_contains": "queued follow-up"}, "envelope": {"say": "Follow-up reply.", "actions": []}},
    ]);
    let f = Fake::new("coord-midturn-force-stop", rules);
    let mut rt = boot_with_pi(&f);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pump_until(&mut rt, 20.0, "pi probe models", |rt| rt.state.probe("pi").is_some_and(|p| p.models.iter().any(|m| m == OPUS)));

    send_message(&mut rt, "slow coord turn");
    pump_until(&mut rt, 5.0, "coordinator busy", |rt| rt.state.view().is_some_and(|v| v.busy && v.coord_running.is_some()));

    // Queue a second Coordinator message behind the running turn to prove the re-run goes to the
    // head of the queue ahead of already-waiting events.
    rt.update(|s, _| s.send(loom_core::hub::Command::Send {
        slug: "demo".into(),
        target: loom_core::model::Target::Coordinator,
        text: "queued follow-up".into(),
        mode: loom_core::hub::SendMode::Now,
    }));
    pump_until(&mut rt, 5.0, "queued follow-up in conv", |rt| rt.state.view().is_some_and(|v| v.conv.iter().any(|e| e.text().contains("queued follow-up"))));

    // Switch Coordinator model mid-turn via composer-model popover.
    click(&mut rt, "composer-model");
    pump_until(&mut rt, 5.0, "coord model deck open", |rt| has(rt, &format!("model-deck-item:{OPUS}")));
    click(&mut rt, &format!("model-deck-item:{OPUS}"));
    pump_until(&mut rt, 5.0, "pending switch UI appears for Coordinator", |rt| {
        has(rt, "model-deck-pending-switch")
            && has(rt, "model-deck-force-switch")
            && has(rt, "coord-pending-model")
            && has(rt, "coord-pending-model-force")
    });

    click(&mut rt, "model-deck-force-switch");
    pump_until(&mut rt, 15.0, "re-run and follow-up replies arrive on Opus", |rt| {
        rt.state.view().is_some_and(|v| {
            !v.busy
                && v.conv.iter().any(|e| e.text().contains("Fast re-run on Opus."))
                && v.conv.iter().any(|e| e.text().contains("Follow-up reply."))
        })
    });
    let v = rt.state.view().unwrap();
    let rerun_idx = v.conv.iter().position(|e| e.text().contains("Fast re-run on Opus.")).unwrap();
    let followup_idx = v.conv.iter().position(|e| e.text().contains("Follow-up reply.")).unwrap();
    assert!(rerun_idx < followup_idx, "interrupted turn re-runs immediately ahead of waiting queue events");
    assert_eq!(v.conv.iter().filter(|e| matches!(e.body, loom_core::model::ConvBody::User { .. }) && e.text().contains("slow coord turn")).count(), 1, "user message is not duplicated");
    assert!(!v.conv.iter().any(|e| e.text().contains("Old slow coordinator reply.")), "cancelled old reply never lands");
    assert!(!has(&rt, "coord-pending-model"), "banner clears once re-run settles");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn force_stop_and_resume_is_hidden_while_waiting_on_an_open_request() {
    let scene = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "pi-permission-waiting").unwrap().1;
    let mut rt = rune::App::new(loom_app::spec())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            scene(&mut s);
            s.view_mut().unwrap().threads[1].pending_model = Some(loom_core::model::PendingModel {
                model: "anthropic/claude-opus-5-5".into(),
                effort: "high".into(),
            });
            s
        })
        .headless_runtime(loom_app::SIZE, rune::Env::new(false, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "thread-pending-model"));
    assert!(text_under(&rt, "thread-pending-model").contains("answer the open request first"));
    assert!(!has(&rt, "thread-pending-model-force"), "force stop is not offered while an open permission awaits an answer");
    click(&mut rt, "thread-composer-model");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "model-deck-popover"));
    assert!(!has(&rt, "model-deck-force-switch"), "popover omits force stop while an answer is pending");
}
