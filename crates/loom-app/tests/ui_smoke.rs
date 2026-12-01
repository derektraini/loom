//! M0: the Rune proof. The real app runs headless, a message typed into the composer goes to the
//! hub thread, an in-process provider answers on another thread, and the reply comes back through
//! the bridge queue into the view.

mod common;
use common::*;
use loom_engine::{AgentEvent, Cancel, Caps, EndReason, EventSink, Oneshot, Probe, Provider, Session, SessionSpec, TurnEnd, TurnUsage};
use std::sync::Arc;

/// Answers every coordinator turn with `echo: <the event text>`, from the hub's worker thread.
struct Echo;

impl Provider for Echo {
    fn id(&self) -> &'static str {
        "claude"
    }
    fn probe(&self) -> Probe {
        Probe { provider: "claude".into(), path: Some("/test/echo".into()), source: "test".into(), version: Some("0.0.0".into()), signed_in: Some(true), account: None, problems: vec![] }
    }
    fn caps(&self) -> Caps {
        Caps { structured_output: true, permission_prompts: true, steer_mid_turn: true, efforts: &["low"], cost_reported: false }
    }
    fn oneshot(&self, spec: &Oneshot, sink: &mut dyn FnMut(AgentEvent), _on_spawn: &mut dyn FnMut(Arc<dyn Cancel>)) -> anyhow::Result<TurnEnd> {
        let body = spec.prompt.rsplit("<event type=\"user_message\">").next().unwrap_or("").split("</event>").next().unwrap_or("").trim().to_owned();
        let say = format!("echo: {body}");
        let json = serde_json::json!({"say": say, "actions": []});
        sink(AgentEvent::StructuredDelta { partial_json: json.to_string() });
        Ok(TurnEnd { reason: EndReason::Completed, final_text: String::new(), structured: Some(json), usage: TurnUsage { input: 10, output: 2, ..TurnUsage::default() }, exit_code: Some(0) })
    }
    fn open(&self, _spec: &SessionSpec, _sink: EventSink) -> anyhow::Result<Box<dyn Session>> {
        anyhow::bail!("echo provider has no sessions")
    }
}

#[test]
fn a_typed_message_round_trips_through_the_hub_and_the_bridge() {
    let home = temp_dir("smoke");
    let mut rt = boot(home.clone(), vec![Arc::new(Echo)]);
    assert!(has(&rt, "sidebar-new"), "the sidebar renders");
    assert!(has(&rt, "empty-new"), "with no projects the empty state shows");

    create_project(&mut rt, "Demo");
    send_message(&mut rt, "hi");
    pump_until(&mut rt, 10.0, "the echoed reply", |rt| screen_text(rt).contains("echo: hi"));

    // The user's message and the reply are distinct conversation entries, persisted on disk.
    let conv = std::fs::read_to_string(home.join("projects/demo/conversation.jsonl")).unwrap();
    assert!(conv.contains("\"kind\":\"user\"") && conv.contains("\"text\":\"hi\""));
    assert!(conv.contains("\"kind\":\"coordinator\"") && conv.contains("echo: hi"));
    assert!(has(&rt, "entry:1") && has(&rt, "entry:2"));
    // The composer cleared, and the coordinator is idle again.
    assert_eq!(rt.state.draft.text, "");
    pump_until(&mut rt, 5.0, "the coordinator going idle", |rt| !rt.state.view().unwrap().busy);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn every_scene_builds_and_names_its_controls() {
    for (name, scene) in loom_app::scenes::SCENES {
        let mut rt = rune::App::new(loom_app::spec()).init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            scene(&mut s);
            s
        })
        .headless_runtime(loom_app::SIZE, rune::Env::new(false, 2.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let els = rt.elements();
        assert!(els.len() > 10, "scene {name} rendered almost nothing");
        // Every focusable control has an accessible name.
        for e in els.iter().filter(|e| e.focusable && e.role == "button") {
            assert!(e.label.as_deref().is_some_and(|l| !l.is_empty()) || e.text.as_deref().is_some_and(|t| !t.is_empty()), "scene {name}: unnamed button at {}", e.path);
        }
    }
}

#[test]
fn codex_is_selectable_for_threads_and_displays_its_account() {
    let start = serde_json::json!({"type":"start_thread", "title":"Codex edit", "prompt":"Write the file", "repo":"demo", "kind":"code"});
    let rules = serde_json::json!([coord("Codex edit", "Started the edit.", serde_json::json!([start])), quiet_reports()]);
    let f = Fake::new("codex-settings", rules);
    let codex = Arc::new(loom_engine::codex::Codex::at(loom_fakeagent::bin_path()));
    let mut rt = boot(f.home.clone(), vec![f.provider(), codex]);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pump_until(&mut rt, 10.0, "Codex discovery", |rt| rt.state.probes.iter().any(|p| p.provider == "codex" && p.usable()));
    click(&mut rt, "settings-open");
    reveal(&mut rt, "settings-coord-provider");
    click(&mut rt, "settings-coord-provider");
    pump_until(&mut rt, 2.0, "coordinator choices", |rt| has(rt, "option0"));
    assert!(!has(&rt, "option1"), "only Claude is an eligible coordinator in this fixture");
    click(&mut rt, "option0");

    reveal(&mut rt, "settings-thread-provider");
    click(&mut rt, "settings-thread-provider");
    pump_until(&mut rt, 2.0, "Codex worker choice", |rt| has(rt, "option1"));
    assert_eq!(text_under(&rt, "option1"), "codex");
    click(&mut rt, "option1");
    pump_until(&mut rt, 5.0, "Codex thread settings", |rt| rt.state.project().is_some_and(|p| p.threads.provider == "codex"));
    assert_eq!(text_under(&rt, "settings-thread-model"), "Codex default");
    assert!(screen_text(&rt).contains("ChatGPT (Plus)"));
    click(&mut rt, "settings-back");
    send_message(&mut rt, "Start a Codex edit");
    pump_until(&mut rt, 10.0, "the new thread", |rt| has(rt, "thread-card:t-0001"));
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 10.0, "the Codex permission card", |rt| rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|key| key.starts_with("perm:") && key.ends_with(":allow"))));
    assert!(!has(&rt, "thread-unattended"));
    let controls: Vec<_> = rt.elements().into_iter().filter_map(|e| e.key).filter(|key| key.starts_with("perm:")).collect();
    assert!(!controls.iter().any(|key| key.ends_with(":allow-session")));
    let allow = controls.iter().find(|key| key.ends_with(":allow")).unwrap();
    click(&mut rt, allow);
    pump_until(&mut rt, 10.0, "Codex edit ready for review", |rt| has(rt, "thread-review"));
    click(&mut rt, "thread-review");
    pump_until(&mut rt, 10.0, "the worktree diff", |rt| has(rt, "review-diff") && screen_text(rt).contains("codex-work.txt"));
    assert!(!f.repo.join("codex-work.txt").exists());
    loom_app::bridge::shutdown(&mut rt.state);
}
