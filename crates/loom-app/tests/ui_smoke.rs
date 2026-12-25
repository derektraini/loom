//! M0: the Rune proof. The real app runs headless, a message typed into the composer goes to the
//! hub thread, an in-process provider answers on another thread, and the reply comes back through
//! the bridge queue into the view.

mod common;
use common::*;
use loom_engine::{AgentEvent, Cancel, EndReason, EventSink, Oneshot, Probe, Provider, Session, SessionSpec, TurnEnd, TurnUsage};
use std::sync::Arc;

/// Answers every coordinator turn with `echo: <the event text>`, from the hub's worker thread.
struct Echo;

impl Provider for Echo {
    fn id(&self) -> &'static str {
        "pi"
    }
    fn probe(&self) -> Probe {
        Probe { provider: "pi".into(), path: Some("/test/echo".into()), source: "test".into(), version: Some("0.0.0".into()), signed_in: Some(true), problems: vec![], models: vec![], model_thinking: Default::default() }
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
    pump_until(&mut rt, 5.0, "empty onboarding opens Step 3 once probed", |rt| has(rt, "empty-new"));

    create_project(&mut rt, "Demo");
    send_message(&mut rt, "hi");
    pump_until(&mut rt, 10.0, "the echoed reply", |rt| screen_text(rt).contains("echo: hi"));

    // The user's message and the reply are distinct conversation entries, persisted on disk
    // (the write can land a moment after the screen shows the reply).
    let conv_path = home.join("projects/demo/conversation.jsonl");
    pump_until(&mut rt, 5.0, "the reply on disk", |_| std::fs::read_to_string(&conv_path).is_ok_and(|c| c.contains("echo: hi")));
    let conv = std::fs::read_to_string(&conv_path).unwrap();
    assert!(conv.contains("\"kind\":\"user\"") && conv.contains("\"text\":\"hi\""));
    assert!(conv.contains("\"kind\":\"coordinator\"") && conv.contains("echo: hi"));
    pump_until(&mut rt, 5.0, "both entries on screen", |rt| has(rt, "entry:1") && has(rt, "entry:2"));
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

#[cfg(test)]
/// A fixture scene, rendered, after `tweak` changes its state.
fn scene_with(name: &'static str, tweak: fn(&mut loom_app::state::UiState)) -> rune::Runtime<loom_app::state::UiState> {
    let scene = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("no scene {name}")).1;
    let mut rt = rune::App::new(loom_app::spec())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            scene(&mut s);
            tweak(&mut s);
            s
        })
        .headless_runtime(loom_app::SIZE, rune::Env::new(false, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

#[test]
fn stored_genui_cards_show_their_fallback_text() {
    let rt = scene_with("stored-cards", |_| {});
    let reply = text_under(&rt, "entry:8");
    assert!(reply.contains("Here is where the release stands.") && reply.contains("Release checklist run (1 of 4 done)"), "{reply}");
    assert!(text_under(&rt, "entry:9").contains("Conversion by week"));
    let v = rt.state.view().unwrap();
    assert!(v.conv.iter().any(|e| matches!(&e.body, loom_core::model::ConvBody::Coordinator { ui, .. } if !ui.is_empty())), "the stored cards stay on the row");
}

#[test]
fn settings_collapsed_to_seven_clean_tabs_with_aligned_column() {
    use loom_app::state::{LOOM_TABS, LoomTab, SETTINGS_TABS, SettingsTab};
    let proj_labels: Vec<&str> = SETTINGS_TABS.iter().map(|(_, l)| *l).collect();
    assert_eq!(proj_labels, ["General", "Workflow", "Environment", "Manage"]);
    assert_eq!(SettingsTab::default(), SettingsTab::General, "General opens first");
    let loom_labels: Vec<&str> = LOOM_TABS.iter().map(|(_, l)| *l).collect();
    assert_eq!(loom_labels, ["General", "Agents", "Advanced"]);
    assert_eq!(LoomTab::default(), LoomTab::General);

    // Project Settings > General: Name, Goal, Icon, Repos, Instructions, Memory.
    let rt = scene_with("settings-general", |_| {});
    for key in ["settings-general", "settings-name", "settings-goal", "settings-icon", "settings-repos", "settings-instructions-input", "settings-memory"] {
        assert!(has(&rt, key), "General has {key}");
    }
    // Header, tab bar, and content column align on the exact same left edge.
    let header_x = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("page-header")).unwrap().rect[0];
    let tabs_x = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("settings-tabs")).unwrap().rect[0];
    let content_x = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("settings-general")).unwrap().rect[0];
    assert!((header_x - content_x).abs() < 1.0 && (tabs_x - content_x).abs() < 1.0, "settings column alignment: header={header_x} tabs={tabs_x} content={content_x}");

    // Project Settings > Workflow: Coordinator/Thread/Advisor models + workflow toggles + Release freeze.
    let rt = scene_with("settings-workflow", |_| {});
    for key in ["settings-workflow", "settings-coord-model", "settings-coord-effort", "settings-thread-model", "settings-thread-effort", "settings-advisor-model", "settings-permission-mode", "settings-grants", "settings-max-parallel", "settings-go-ahead", "settings-freeze-new-threads", "settings-auto-continue", "settings-safeguard-nudge", "settings-autopilot", "settings-pull-requests", "settings-notifications"] {
        assert!(has(&rt, key), "Workflow has {key}");
    }
    let words = text_under(&rt, "settings-workflow");
    assert!(words.contains(&format!("Up to {} across all projects", loom_core::model::HARD_MAX_PARALLEL)), "{words}");

    // Project Settings > Environment: Env vars and Worktree root.
    let rt = scene_with("settings-environment-layers", |_| {});
    assert!(has(&rt, "settings-environment"));
    assert!(has(&rt, "settings-worktree-root") && has(&rt, "settings-env"));

    // Project Settings > Manage: Pause, Restart, Archive, Delete, compact 1-line Usage summary.
    let rt = scene_with("settings-manage", |_| {});
    for key in ["settings-manage", "settings-pause", "settings-restart", "settings-archive", "settings-delete", "settings-usage"] {
        assert!(has(&rt, key), "Manage has {key}");
    }

    // Loom Settings alignment check too.
    let rt = scene_with("loom-settings", |_| {});
    let header_x = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("page-header")).unwrap().rect[0];
    let tabs_x = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("loom-settings-tabs")).unwrap().rect[0];
    let content_x = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("loom-settings-general")).unwrap().rect[0];
    assert!((header_x - content_x).abs() < 1.0 && (tabs_x - content_x).abs() < 1.0, "loom settings column alignment: header={header_x} tabs={tabs_x} content={content_x}");
}

#[test]
fn wave3_regression_guards_pass() {
    // 1. Canonical Needs-you count: narrow toolbar badge matches floating rail header count.
    let mut rt = scene_with("queue-worst", |s| {
        s.queue.overlay = true;
    });
    // Render at narrow width (900x600) so needs-badge and needs-float mount together.
    let mut narrow = rune::App::new(loom_app::spec())
        .init(|| {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "queue-worst").unwrap().1)(&mut s);
            s.queue.overlay = true;
            s
        })
        .headless_runtime((900.0, 600.0), rune::Env::new(true, 2.0));
    narrow.frame(0.0);
    narrow.frame(1.0 / 60.0);
    let badge = text_under(&narrow, "needs-badge");
    let count = text_under(&narrow, "needs-count");
    assert_eq!(badge, format!("Needs you {count}"), "narrow badge and rail header must never disagree");

    // 2. Calm resting screen: no static dotted strand bars on rail cards or Coordinator anchor.
    assert!(!has(&rt, "needs-selected-mist"));
    assert!(!rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("needs-scope:"))));

    // 3. Stall subtitle in strip-crowded never repeats the thread's own title.
    let crowded = scene_with("strip-crowded", |_| {});
    for t in &crowded.state.view().unwrap().threads {
        let key = format!("needs-line:{}:sub", t.id);
        if has(&crowded, &key) {
            let sub = text_under(&crowded, &key);
            assert!(!sub.contains(&t.title), "subtitle {sub:?} repeated thread title {:?}", t.title);
        }
    }

    // 4. Lightweight local UI surface counter increments and round-trips through UiPrefs.
    rt.update(|s, _| {
        s.open_project_settings();
        s.set_settings_tab(loom_app::state::SettingsTab::Workflow);
        s.open_overview(loom_app::state::OverviewTab::Plan);
        s.set_overview_tab(loom_app::state::OverviewTab::Context);
    });
    let prefs = rt.state.prefs();
    assert_eq!(prefs.surface_opens.get("settings:general").copied(), Some(1));
    assert_eq!(prefs.surface_opens.get("settings:workflow").copied(), Some(1));
    assert_eq!(prefs.surface_opens.get("overview:plan").copied(), Some(1));
    assert_eq!(prefs.surface_opens.get("overview:files").copied(), Some(1));
    let json = serde_json::to_string(&prefs).unwrap();
    let decoded: loom_core::model::UiPrefs = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded.surface_opens, prefs.surface_opens);
}

#[test]
fn restart_says_coordinator_not_claude() {
    let rt = scene_with("settings-manage", |s| s.projects[0].coordinator.as_mut().unwrap().provider = "pi".into());
    assert_eq!(text_under(&rt, "settings-restart"), "Restart coordinator");
    assert!(text_under(&rt, "settings-manage").contains("Restart coordinator"));
    assert!(!screen_text(&rt).contains("Restart Claude"));
    // The stuck-coordinator banner says the same.
    let rt = scene_with("route-choice", |_| {});
    assert_eq!(text_under(&rt, "banner-restart-btn"), "Restart coordinator");
    assert!(!text_under(&rt, "banner-restart").contains("Claude"), "{}", text_under(&rt, "banner-restart"));
}

#[test]
fn each_repository_card_shows_its_own_setup_command() {
    let rt = scene_with("settings-environment", |_| {});
    for (repo, cmd) in [("storefront", None), ("api", Some("make deps"))] {
        let key = loom_app::state::setup_key(repo);
        assert!(inside(&rt, &format!("settings-repo:{repo}"), &key), "{repo}'s field is inside its own card");
        if let Some(cmd) = cmd {
            assert!(text_under(&rt, &key).contains(cmd), "{repo} shows {cmd}: {}", text_under(&rt, &key));
        }
    }
    assert!(!has(&rt, &loom_app::state::setup_key("design-tokens")), "no worktree, no setup field");
}

#[test]
fn scene_batch_matches_cli_tree_json() {
    let dir = temp_dir("scene-batch-parity");
    let loom = env!("CARGO_BIN_EXE_loom");
    let batch_dir = dir.join("batch");
    let jobs: Vec<serde_json::Value> = ["light", "dark"]
        .iter()
        .map(|theme| serde_json::json!({ "scene": "conversation", "size": [1280, 800], "theme": theme, "scale": 2.0, "tree": batch_dir.join(format!("conversation-{theme}.json")) }))
        .collect();
    let manifest = dir.join("manifest.json");
    std::fs::write(&manifest, serde_json::to_vec(&jobs).unwrap()).unwrap();
    let out = std::process::Command::new(loom)
        .args(["--scene-batch", "--manifest", manifest.to_str().unwrap()])
        .output()
        .expect("run loom --scene-batch");
    assert!(out.status.success(), "scene-batch failed: {}", String::from_utf8_lossy(&out.stderr));

    // Fields emitted by both Rune's `--tree` and `scene_batch::tree_json`.
    let shared_fields = [
        "path", "key", "role", "rect", "fill", "color", "borderColor", "shadows", "text", "label",
        "help", "description", "opacity", "layerOpacity", "scale", "radius", "blur", "backdropBlur",
        "focusable", "focused", "focusVisible", "inert", "textStyle", "selected", "level", "expanded",
        "itemSelected", "moving", "exiting", "hover", "press", "target",
    ];
    for theme in ["light", "dark"] {
        let cli_tree = dir.join(format!("cli-{theme}.json"));
        let cli_png = dir.join(format!("cli-{theme}.png"));
        let out = std::process::Command::new(loom)
            .args(["--scene", "conversation", "--snap", cli_png.to_str().unwrap(), "--tree", cli_tree.to_str().unwrap(), "--theme", theme, "--settle", "--size", "1280x800", "--scale", "2"])
            .output()
            .expect("run loom --scene --tree");
        assert!(out.status.success(), "cli --scene failed ({theme}): {}", String::from_utf8_lossy(&out.stderr));

        let cli: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&cli_tree).unwrap()).unwrap();
        let batch: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(batch_dir.join(format!("conversation-{theme}.json"))).unwrap()).unwrap();
        assert_eq!(batch["viewport"], cli["viewport"], "{theme} viewport");
        assert_eq!(batch["dark_system"], cli["dark_system"], "{theme} dark_system");
        assert_eq!(batch["warnings"], cli["warnings"], "{theme} warnings");

        let cli_els = cli["elements"].as_array().unwrap();
        let batch_els = batch["elements"].as_array().unwrap();
        assert_eq!(batch_els.len(), cli_els.len(), "{theme} element count");
        for (i, (c, b)) in cli_els.iter().zip(batch_els.iter()).enumerate() {
            for f in shared_fields {
                if f == "shadows" && b.get("key").is_none() {
                    continue;
                }
                if matches!(f, "opacity" | "scale") {
                    let bv = b.get(f).and_then(|v| v.as_f64());
                    let cv = c.get(f).and_then(|v| v.as_f64());
                    assert!(
                        bv.zip(cv).is_some_and(|(x, y)| (x - y).abs() < 1e-6),
                        "{theme} element[{i}] ({:?}) field {f:?} mismatch: batch={bv:?} cli={cv:?}",
                        c.get("path")
                    );
                    continue;
                }
                assert_eq!(b.get(f), c.get(f), "{theme} element[{i}] ({:?}) field {f:?} mismatch", c.get("path"));
            }
        }
    }
}

#[test]
fn overview_sheet_has_three_clean_tabs() {
    let rt = scene_with("overview-groups", |_| {});
    let tabs = text_under(&rt, "overview-tabs");
    assert!(tabs.contains("Plan") && tabs.contains("Files") && tabs.contains("Scheduled") && !tabs.contains("Threads"), "{tabs}");
    assert!(!has(&rt, "overview-selected-mist"));
}

#[test]
fn report_headers_show_twelve_hour_time() {
    let rt = scene_with("conv-reports", |_| {});
    let heads: Vec<(String, String)> = rt.elements().into_iter().filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("report-head:"))).map(|e| (e.label.clone().unwrap_or_default(), text_under(&rt, e.key.as_deref().unwrap()))).collect();
    assert!(!heads.is_empty(), "the scene has report headers");
    for (label, shown) in heads {
        let when = label.rsplit(" at ").next().unwrap();
        assert!(when.ends_with(" AM") || when.ends_with(" PM"), "12-hour time in {label:?}");
        let (h, m) = when.trim_end_matches([' ', 'A', 'P', 'M']).split_once(':').unwrap();
        assert!((1..=12).contains(&h.parse::<u32>().unwrap()) && m.len() == 2, "{label:?}");
        assert!(shown.contains(when), "the header shows {when}: {shown:?}");
    }
}

/// Mock `pi` provider that starts missing and becomes ready on demand, counting `probe()` calls.
struct SetupPi {
    ready: std::sync::atomic::AtomicBool,
    probes: std::sync::atomic::AtomicUsize,
}

impl Provider for SetupPi {
    fn id(&self) -> &'static str {
        "pi"
    }
    fn probe(&self) -> Probe {
        self.probes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.ready.load(std::sync::atomic::Ordering::SeqCst) {
            Probe { provider: "pi".into(), path: Some("/opt/homebrew/bin/pi".into()), source: "path".into(), version: Some("1.8.0".into()), signed_in: Some(true), problems: vec![], models: vec![], model_thinking: Default::default() }
        } else {
            Probe { provider: "pi".into(), problems: vec!["not installed".into()], ..Default::default() }
        }
    }
    fn oneshot(&self, _spec: &Oneshot, _sink: &mut dyn FnMut(AgentEvent), _on_spawn: &mut dyn FnMut(Arc<dyn Cancel>)) -> anyhow::Result<TurnEnd> {
        anyhow::bail!("unused")
    }
    fn open(&self, _spec: &SessionSpec, _sink: EventSink) -> anyhow::Result<Box<dyn Session>> {
        anyhow::bail!("unused")
    }
}

#[test]
fn first_launch_setup_card_copies_command_and_rechecks_on_window_focus() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let home = temp_dir("onboarding");
    let pi = Arc::new(SetupPi { ready: AtomicBool::new(false), probes: AtomicUsize::new(0) });
    let mut rt = boot(home, vec![pi.clone()]);
    let clip = rune::clipboard::memory();
    rt.use_clipboard(&clip);

    pump_until(&mut rt, 5.0, "setup card appears when pi is missing", |rt| has(rt, "empty-setup"));
    assert!(text_under(&rt, "empty-setup-cmd").contains("brew install pi-coding-agent"));
    assert!(has(&rt, "empty-setup-run"));
    assert!(has(&rt, "empty-setup-copy"));
    assert!(has(&rt, "empty-setup-recheck"));
    // Poka-yoke: Step 3 stays folded while pi is missing (no premature Contrast CTA).
    assert!(has(&rt, "empty-step-3-pending"));
    assert!(!has(&rt, "empty-new"));

    click(&mut rt, "empty-setup-copy");
    assert_eq!(clip.text().as_deref().map(String::as_str), Some("brew install pi-coding-agent"));

    // Clicking "Install pi in Terminal" enters the inline Waiting-for-Terminal state.
    click(&mut rt, "empty-setup-run");
    assert!(has(&rt, "empty-setup-waiting"), "Terminal handoff shows Waiting-for-Terminal strip");
    assert!(has(&rt, "empty-setup-recheck"));

    // Become ready and regain window focus: auto-triggers Command::Recheck.
    let before = pi.probes.load(Ordering::SeqCst);
    pi.ready.store(true, Ordering::SeqCst);
    rt.frame(3.0);
    rt.window_focus(false);
    rt.frame(0.1);
    rt.window_focus(true);
    pump_until(&mut rt, 5.0, "focus regain rechecks and clears setup card", |rt| !has(rt, "empty-setup"));
    assert!(has(&rt, "empty-new"), "Step 3 opens once pi is ready");
    let after = pi.probes.load(Ordering::SeqCst);
    assert!(after > before, "focus regain triggered a re-probe ({before} -> {after})");

    // Once cli_problem() is None, focus regain must not re-probe.
    rt.frame(3.0);
    rt.window_focus(false);
    rt.frame(0.1);
    rt.window_focus(true);
    rt.frame(0.2);
    assert_eq!(pi.probes.load(Ordering::SeqCst), after, "no recheck when cli_problem is None");
}

#[test]
fn empty_setup_card_shows_sign_in_when_pi_unauthenticated() {
    let rt = scene_with("empty-pi-auth", |_| {});
    assert!(has(&rt, "empty-setup"));
    assert!(text_under(&rt, "empty-setup-title").contains("Sign in to pi"));
    assert_eq!(text_under(&rt, "empty-setup-cmd").trim(), "pi");
    assert!(has(&rt, "empty-setup-run"));
    assert!(has(&rt, "empty-setup-copy"));
    assert!(has(&rt, "empty-setup-recheck"));
}

#[test]
fn loom_settings_general_shows_loomctl_row_and_conflict_state() {
    let rt = scene_with("loom-settings", |_| {});
    assert!(has(&rt, "loom-settings-loomctl"));
    assert!(has(&rt, "loom-settings-loomctl-action"));
    assert!(text_under(&rt, "loom-settings-loomctl-status").contains("/opt/homebrew/bin/loomctl"));

    let conflict = scene_with("loom-settings-loomctl-conflict", |_| {});
    assert!(has(&conflict, "loom-settings-loomctl"));
    let status = text_under(&conflict, "loom-settings-loomctl-status");
    assert!(status.contains("/Applications/OtherLoom/Loom.app/Contents/MacOS/loomctl"), "conflict names target: {status:?}");
    assert!(status.contains("will not overwrite"), "conflict reassures user: {status:?}");
}

#[test]
fn onboarding_safeguard_1_zero_cls_during_cold_probe() {
    let rect_of = |rt: &rune::Runtime<loom_app::state::UiState>, key: &str| {
        rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element {key}"))
            .rect
    };

    let probing = scene_with("empty-probing", |_| {});
    assert!(!has(&probing, "empty-new"), "no premature primary CTA while probing");
    assert!(!has(&probing, "empty-step-2") && !has(&probing, "empty-step-2-pending"), "Steps 2/3 wait until probe settles so nothing below Step 1 jumps");
    assert!(!has(&probing, "empty-step-3") && !has(&probing, "empty-step-3-pending"), "Steps 2/3 wait until probe settles so nothing below Step 1 jumps");
    let r_probe = rect_of(&probing, "empty-setup");

    // Step 1 Y-origin holds at 0.0 pt shift across every resolved Step 1 state,
    // height matches the common ready receipt (0 px CLS on happy path), and error cards only grow downward.
    for (name, key, is_ready) in [
        ("empty", "empty-step-1", true),
        ("empty-loomctl-conflict", "empty-step-1", true),
        ("empty-pi-missing", "empty-setup", false),
        ("empty-pi-auth", "empty-setup", false),
        ("empty-pi-broken", "empty-setup", false),
        ("empty-offline", "empty-setup", false),
        ("empty-perm-denied", "empty-setup", false),
    ] {
        let rt = scene_with(name, |_| {});
        let r = rect_of(&rt, key);
        assert!((r_probe[1] - r[1]).abs() <= 0.5, "Step 1 Y-origin shifted for {name}: probing={} resolved={}", r_probe[1], r[1]);
        if is_ready {
            assert!((r_probe[3] - r[3]).abs() <= 0.5, "Probing row height must match common ready receipt for {name}: probing={} resolved={}", r_probe[3], r[3]);
        } else {
            assert!(r[3] >= r_probe[3], "Error card for {name} must not collapse upward: probing={} resolved={}", r_probe[3], r[3]);
        }
    }
}

#[test]
fn onboarding_safeguard_5_hung_or_non_executable_pi_routes_to_advanced() {
    // Real-shaped hung binary (`--version failed: ... timed out after 20s`) must route to Broken/Advanced, never Offline.
    let mut hung = scene_with("empty-pi-broken", |s| {
        s.probes = vec![loom_engine::Probe {
            provider: "pi".into(),
            path: Some("/usr/local/bin/pi".into()),
            source: "path".into(),
            problems: vec!["--version failed: /usr/local/bin/pi timed out after 20s".into()],
            ..Default::default()
        }];
    });
    assert!(has(&hung, "empty-setup-settings"), "hung pi binary routes to Broken/Advanced, not Offline");
    assert!(!has(&hung, "empty-setup-offline"), "hung pi binary must not show offline escape hatch");
    click(&mut hung, "empty-setup-settings");
    assert_eq!(hung.state.screen, loom_app::state::Screen::LoomSettings);
    assert_eq!(hung.state.loom_tab, loom_app::state::LoomTab::Advanced);

    // Non-executable binary (`--version failed: Permission denied (os error 13)`) must route to Broken/Advanced, never Privacy settings.
    let no_exec = scene_with("empty-pi-broken", |s| {
        s.probes = vec![loom_engine::Probe {
            provider: "pi".into(),
            path: Some("/usr/local/bin/pi".into()),
            source: "path".into(),
            problems: vec!["--version failed: Permission denied (os error 13)".into()],
            ..Default::default()
        }];
    });
    assert!(has(&no_exec, "empty-setup-settings"), "non-executable pi routes to Broken/Advanced");
    assert!(!has(&no_exec, "empty-setup-privacy"), "non-executable pi must not route to macOS Privacy settings");
}

#[test]
fn onboarding_safeguard_2_recovery_targets_and_conflict_escape_hatch() {
    // Broken pi names and opens LoomTab::Advanced (not LoomTab::Agents).
    let mut broken = scene_with("empty-pi-broken", |_| {});
    assert!(text_under(&broken, "empty-setup-desc").contains("Loom Settings > Advanced"));
    click(&mut broken, "empty-setup-settings");
    assert_eq!(broken.state.screen, loom_app::state::Screen::LoomSettings);
    assert_eq!(broken.state.loom_tab, loom_app::state::LoomTab::Advanced);

    // Offline state offers an explicit escape hatch into Step 3.
    let mut offline = scene_with("empty-offline", |_| {});
    assert!(!has(&offline, "empty-new"));
    click(&mut offline, "empty-setup-offline");
    assert!(has(&offline, "empty-new"), "offline escape hatch opens Step 3");
    assert!(has(&offline, "empty-setup-resume"), "deferred Step 1 can be resumed");

    // Permission denied shows Privacy settings recovery + copyable command.
    let perm = scene_with("empty-perm-denied", |_| {});
    assert!(has(&perm, "empty-setup-privacy"));
    assert!(has(&perm, "empty-setup-copy"));
    assert!(text_under(&perm, "empty-setup-cmd").contains("brew install pi-coding-agent && pi"));

    // loomctl conflict offers manual ~/.local/bin command and Keep existing & continue.
    let mut conflict = scene_with("empty-loomctl-conflict", |_| {});
    assert!(text_under(&conflict, "empty-loomctl-cmd").contains("~/.local/bin/loomctl"));
    assert!(has(&conflict, "empty-loomctl-copy"));
    assert!(!has(&conflict, "empty-new"), "Step 3 waits until Step 2 is resolved or skipped");
    click(&mut conflict, "empty-loomctl-skip");
    assert!(has(&conflict, "empty-new"), "keeping existing loomctl advances to Step 3");
}

#[test]
fn onboarding_safeguard_3_blank_project_has_starter_prompts_that_fill_composer() {
    let mut rt = scene_with("welcome-fresh", |s| {
        if let Some(p) = s.projects.first_mut() {
            p.goal.clear();
            p.repos.clear();
        }
    });
    assert!(has(&rt, "conv-starters"), "Fresh Home shows Ways to start even when goal and repo are blank");
    assert!(has(&rt, "conv-starter:0"));
    assert!(has(&rt, "conv-starter:1"));
    click(&mut rt, "conv-starter:0");
    assert!(!rt.state.draft.text.trim().is_empty(), "clicking a starter fills the composer without sending");
}

#[test]
fn onboarding_safeguard_6_inline_non_git_folder_added_as_readable_files() {
    let home = temp_dir("onboarding-plain-folder");
    let plain = home.join("design-notes");
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::write(plain.join("brief.txt"), "hello library").unwrap();

    let mut rt = boot(home.clone(), vec![Arc::new(Echo)]);
    pump_until(&mut rt, 5.0, "inline Step 3 opens once probed", |rt| has(rt, "empty-new"));
    click(&mut rt, "empty-np-name");
    type_text(&mut rt, "Notes Project");
    click(&mut rt, "empty-np-add-repo");
    pump_until(&mut rt, 5.0, "folder picker", |rt| rt.file_dialog().is_some());
    rt.resolve_file_dialog(Some(plain.clone())).unwrap();
    pump_until(&mut rt, 5.0, "non-git folder row + caution", |rt| has(rt, "empty-np-repo:0:caution"));
    assert!(text_under(&rt, "empty-np-repo:0").contains("Not a git repo"));
    assert!(text_under(&rt, "empty-np-repo:0:caution").contains("Added as readable files"));

    reveal(&mut rt, "empty-new");
    click(&mut rt, "empty-new");
    pump_until(&mut rt, 10.0, "project created and opened", |rt| has(rt, "composer-input") && rt.state.current.is_some());
    let proj = rt.state.project().expect("project open");
    assert!(proj.repos.is_empty(), "plain folder is not added as a git repo");
    let lib_file = home.join("projects/notes-project/library/files/design-notes/brief.txt");
    pump_until(&mut rt, 5.0, "plain folder copied into project library", |_| lib_file.is_file());
    assert!(rt.state.toasts.iter().all(|t| !t.text.contains("was not added")), "hub must not drop the folder with an error toast: {:?}", rt.state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn routing_inspector_and_proposal_cards_render_cleanly() {
    use loom_core::model::{CardStatus, ConvBody, ConvEntry};

    // 1. Settings > Workflow renders Routing calibration inspector aligned on the Settings rail.
    let rt = scene_with("settings-workflow", |_| {});
    for key in [
        "settings-routing",
        "settings-routing-pause",
        "settings-routing-brief",
        "settings-routing-models",
        "settings-routing-reset:pi:gemini-4-argon",
        "settings-routing-rules",
        "settings-routing-undo",
    ] {
        assert!(has(&rt, key), "Settings > Workflow must render {key}");
    }
    let tabs_x = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("settings-tabs")).unwrap().rect[0];
    let routing_x = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("settings-routing")).unwrap().rect[0];
    assert!((tabs_x - routing_x).abs() < 1.0, "routing inspector must share the Settings rail: tabs={tabs_x} routing={routing_x}");
    assert!(text_under(&rt, "settings-routing-brief").contains("<routing_calibration"), "brief well must show live calibration snippet");

    // 2. ConvBody::RoutingProposal renders Apply/Dismiss when Open and Undo when Applied.
    let rt_prop = scene_with("stored-cards", |s| {
        let slug = s.current.clone().unwrap();
        let v = s.views.get_mut(&slug).unwrap();
        v.conv.clear();
        v.conv.push(ConvEntry {
            n: 901,
            ts: 0,
            body: ConvBody::RoutingProposal {
                rule_key: "effort:pi/gemini-4-argon:multi-file-core".into(),
                category: "Effort calibration".into(),
                evidence: "9 threads · 6/9 rework".into(),
                text: "Medium effort repeatedly needed escalation on multi-file-core.".into(),
                rule_line: "- For multi-file-core threads on gemini-4-argon, start at high effort.".into(),
                status: CardStatus::Open,
            },
        });
        v.conv.push(ConvEntry {
            n: 902,
            ts: 0,
            body: ConvBody::RoutingProposal {
                rule_key: "model:research:claude/claude-sonnet-5-6".into(),
                category: "Model adoption".into(),
                evidence: "4 clean switches".into(),
                text: "You cleanly switched 4 research threads to claude-sonnet-5-6.".into(),
                rule_line: "- For research threads, prefer claude-sonnet-5-6 (medium effort).".into(),
                status: CardStatus::Applied,
            },
        });
    });
    assert!(has(&rt_prop, "routing-proposal:901:apply"));
    assert!(has(&rt_prop, "routing-proposal:901:dismiss"));
    assert!(has(&rt_prop, "routing-proposal:902:undo"));
}

#[test]
fn track_a_onboarding_fits_above_fold_and_keeps_signed_in_uncut() {
    let rt = scene_with("empty", |_| {});
    let rect_of = |key: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing {key}")).rect;
    let empty_vp = rect_of("empty");
    let vp_bottom = empty_vp[1] + empty_vp[3];
    let create_btn = rect_of("empty-new");
    let tour_btn = rect_of("empty-tour");
    assert!(create_btn[1] + create_btn[3] <= vp_bottom, "F-04: Step 3 CTA must fit above the fold at 1280x800 ({create_btn:?} vs vp_bottom={vp_bottom})");
    assert!(tour_btn[1] + tour_btn[3] <= vp_bottom, "F-04: Interactive feature tour must fit above the fold at 1280x800 ({tour_btn:?} vs vp_bottom={vp_bottom})");
    let step1_text = text_under(&rt, "empty-step-1");
    assert!(step1_text.contains("signed in"), "F-02: Step 1 must keep 'signed in' visible: {step1_text}");
    assert!(!step1_text.contains("signe…"), "F-02: Step 1 must not clip 'signed in': {step1_text}");
}

#[test]
fn track_a_openui_resolves_thread_ids_and_draws_modal_scrim() {
    let rt = scene_with("openui-confirm", |_| {});
    let says = text_under(&rt, "confirm-openui-says");
    assert!(says.contains("Fix flaky checkout total test"), "F-07: confirm resolves t-0001 to title: {says}");
    assert!(says.contains("Add Apple Pay button to cart"), "F-07: confirm resolves t-0002 to title: {says}");
    assert!(!says.contains("t-0001") && !says.contains("t-0002"), "F-07: no raw thread IDs in confirm prose: {says}");
    let scrim = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("confirm-scrim")).expect("F-07: confirm-scrim must exist");
    assert!(scrim.rect[2] >= 1279.0 && scrim.rect[3] >= 799.0, "F-07: scrim must cover viewport: {:?}", scrim.rect);

    let rt_ui = scene_with("openui", |_| {});
    let screen = screen_text(&rt_ui);
    assert!(screen.contains("Fix flaky checkout total test"), "F-07: table resolves t-0001");
    assert!(screen.contains("Audit payment error copy"), "F-07: table resolves t-0003");
    assert!(!screen.contains("t-0001") && !screen.contains("t-0002") && !screen.contains("t-0003"), "F-07: OpenUI table must not expose raw thread IDs");

    // Safeguard #4: confirm-openui-does must preserve the literal outgoing payload even when it
    // contains a known thread ID, while surfacing the `<title> · t-NNNN` mapping in its tooltip.
    let rt_lit = scene_with("openui-confirm", |s| {
        if let Some(loom_app::state::Confirm::OpenUi { action, .. }) = &mut s.confirm {
            *action = loom_core::openui::Action::ToAssistant("Merge t-0001 into main".into());
        }
    });
    let does_text = text_under(&rt_lit, "confirm-openui-does");
    assert!(does_text.contains("Merge t-0001 into main"), "sg#4: confirm-openui-does must show the literal outgoing payload: {does_text}");
    let does_el = rt_lit.elements().into_iter().find(|e| e.key.as_deref() == Some("confirm-openui-does")).expect("confirm-openui-does");
    let does_tip = does_el.help.as_deref().unwrap_or("");
    assert!(does_tip.contains("Fix flaky checkout total test · t-0001"), "sg#4: tooltip must carry <title> · t-NNNN mapping: {does_tip}");
}

#[test]
fn openui_phase1_scenes_render_charts_tables_and_answered_lock() {
    // Visualization scene: Notice, Metrics, DonutChart/Ring, Steps, Tabs, Disclosure.
    let viz = scene_with("openui-phase1-viz", |_| {});
    let viz_text = screen_text(&viz);
    assert!(
        viz_text.contains("Canary Watch")
            && viz_text.contains("99.4%")
            && viz_text.contains("Coverage")
            && viz_text.contains("88%")
            && viz_text.contains("Canary"),
        "openui-phase1-viz must render expected charts and metrics: {viz_text}"
    );
    assert!(
        has(&viz, "entry:2:openui:0")
            && has(&viz, "entry:2:openui:0:chart:0")
            && viz.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("entry:2:openui:0:area:"))),
        "openui-phase1-viz must render OpenUI elements"
    );

    // Interactive scene: DataTable, Choice, and answered-lock (`Sent ·` + `Change` unlock).
    let inter = scene_with("openui-phase1-interactive", |_| {});
    let inter_text = screen_text(&inter);
    assert!(
        inter_text.contains("Rollout Decision")
            && inter_text.contains("us-east-1")
            && inter_text.contains("Sent \u{00b7} Promote canary to 100%")
            && inter_text.contains("Change"),
        "openui-phase1-interactive must show answered-lock ('Sent ·' + 'Change'): {inter_text}"
    );
    assert!(
        has(&inter, "entry:2:openui:0:tabs:0")
            && has(&inter, "entry:2:openui:0:disc:0")
            && has(&inter, "entry:2:openui:0:tbl:0:filter")
            && has(&inter, "entry:2:openui:0:answered")
            && has(&inter, "entry:2:openui:0:unlock"),
        "openui-phase1-interactive must render expected OpenUI control keys"
    );
}

#[test]
fn track_a_review_diff_trailing_fade_and_wrap_toggle() {
    let mut rt = scene_with("review", |_| {});
    assert!(rt.state.diff.wrap(), "F10: Review diff starts soft-wrapped by default so long lines never clip");
    assert_eq!(rt.state.diff_fade.right.get(), 0.0, "F10: soft-wrapped diff has no horizontal overflow fade");
    // Exactly one comment button per diff line (no duplicate left-gutter `plus` / "Comment on this line").
    assert!(!rt.elements().iter().any(|e| e.key.as_deref() == Some("plus") && !e.exiting), "F10: duplicate gutter plus must not mount");
    assert!(rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("diff-comment:")) && !e.exiting), "F10: row-scoped diff-comment trigger must mount");

    // Toggle wrap off via the compact 1-line Review ⋯ menu: unwrapped diff shows trailing SCROLL_FADE.
    click(&mut rt, "review-menu");
    assert!(has(&rt, "review-wrap"), "F10: Review overflow menu offers line-wrap toggle");
    let wrap_el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("review-wrap") && !e.exiting).expect("review-wrap item");
    assert!(wrap_el.rect[2] <= 260.0 && wrap_el.rect[3] <= 34.0, "F11: Review ⋯ menu row must be compact 1-line (~232 pt wide): {:?}", wrap_el.rect);
    assert!(wrap_el.help.as_deref().is_some_and(|h| !h.is_empty()), "F11: Review ⋯ menu explanation lives in .help() tooltip");
    click(&mut rt, "review-wrap");
    assert!(!rt.state.diff.wrap(), "F10: pressing review-wrap unwraps long lines");
    assert!(has(&rt, "diff-edge-fade"), "F-01: overflowing unwrapped diff draws trailing SCROLL_FADE");
    // Advisor #2: once scrolled to the right edge (fade == 0.0), a subsequent view rebuild must not
    // reset diff_fade back to 1.0.
    rt.state.diff_fade.right.set(0.0);
    rt.state.clock += 1.0;
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.diff_fade.right.get(), 0.0, "Advisor #2: rebuild must preserve scroll-offset fade");
    click(&mut rt, "review-menu");
    click(&mut rt, "review-wrap");
    assert!(rt.state.diff.wrap(), "F-01: pressing review-wrap toggles soft wrap back on");
    assert_eq!(rt.state.diff_fade.right.get(), 0.0, "F-01: wrap clears trailing horizontal fade");

    // F17: branch chip expands past the old 136 pt cap when strip space allows (e.g. queue hidden),
    // without squeezing the state pill when 3 panes share 1280 pt.
    let state_el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("review-state") && !e.exiting).expect("review-state");
    assert!(!state_el.text_cut, "F17: review-state must stay uncut at 1280x800");
    click(&mut rt, "needs-toggle");
    rt.frame(1.0 / 60.0);
    let branch_el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("review-branch") && !e.exiting).expect("review-branch");
    assert!(branch_el.rect[2] > 140.0 && branch_el.rect[2] <= 281.0, "F17: branch chip should use available strip space up to ~280 pt: {:?}", branch_el.rect);
}

#[test]
fn review_advisor_walkthrough_non_diff_finding_expands_and_exits() {
    use loom_core::advisor::{Category, Finding, Severity};

    let mut rt = scene_with("review-advisor-findings", |s| {
        if let Some(rec) = s.view_mut().and_then(|v| v.advisors.get_mut("t-0001")) {
            rec.findings = vec![Finding {
                severity: Severity::Major,
                category: Category::Defect,
                location: "docs/keys.md:18".into(),
                title: "Keybinding docs out of sync".into(),
                detail: "Update docs/keys.md to list the new shortcut.".into(),
                escalate: false,
                safeguard: None,
                check_id: None,
            }];
            rec.escalated = 0;
        }
        s.advisor_open.remove("review:t-0001");
        if let Some(r) = &mut s.review {
            r.advisor_step = None;
        }
        s.sync_annotations();
    });
    assert!(!has(&rt, "review-advisor-details"), "starts collapsed before Walk through");
    assert!(has(&rt, "review-advisor-walk"));

    click(&mut rt, "review-advisor-walk");
    assert!(has(&rt, "review-advisor-details"), "F03: Walk through must expand Advisor findings card");
    assert!(has(&rt, "review-advisor-finding:0"), "F03: active finding must be visible inline");
    assert!(has(&rt, "review-advisor-nodiff:0"), "F03: unanchored finding must show Not in diff indicator");
    assert_eq!(text_under(&rt, "review-advisor-nodiff:0"), "Not in diff");
    assert!(has(&rt, "review-advisor-exit"), "F03: Walkthrough must offer explicit Exit button");

    click(&mut rt, "review-advisor-exit");
    assert!(has(&rt, "review-advisor-walk"), "F03: clicking Exit leaves Walkthrough mode");
    assert!(!has(&rt, "review-advisor-exit"));
}

#[test]
fn review_diff_multiline_drag_selection_comment_uses_single_trigger() {
    let mut rt = scene_with("review", |_| {});
    let gutter_center = |rt: &rune::Runtime<loom_app::state::UiState>, suffix: &str| {
        let e = rt.elements().into_iter().find(|e| e.path.ends_with(suffix) && !e.exiting).unwrap_or_else(|| panic!("missing {suffix}"));
        (e.rect[0] + e.rect[2] / 2.0, e.rect[1] + e.rect[3] / 2.0)
    };
    let (x1, y1) = gutter_center(&rt, ".n14/gutter/nn");
    let (x2, y2) = gutter_center(&rt, ".n16/gutter/nn");
    rt.pointer_down(x1, y1);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(x2, y2);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x2, y2);
    rt.frame(1.0 / 60.0);

    let sel = rt.state.diff.selection().expect("gutter drag selects multi-line range");
    assert!(sel.start.line == 14 && sel.end.line >= 16, "expected multi-line selection from 14..>=16, got {sel:?}");

    click(&mut rt, "diff-comment:0:16");
    let draft = rt.state.comment_draft.as_ref().expect("diff-comment opens multi-line draft");
    assert_eq!((draft.line, draft.end_line), (sel.start.line, sel.end.line));
    let expected = format!("Comment on lines {}-{}", sel.start.line, sel.end.line);
    let input_el = rt.elements().into_iter().find(|e| e.label.as_deref() == Some(expected.as_str()) && !e.exiting);
    assert!(input_el.is_some(), "comment draft input must carry multi-line label {expected:?}");
}

#[test]
fn collapsed_sidebar_rail_one_spine_and_motion_safeguards() {
    use loom_core::model::SidebarMode;

    let mut rt = scene_with("sidebar-icons", |_| {});
    let el_rect = |rt: &rune::Runtime<loom_app::state::UiState>, key: &str| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing element {key}")).rect
    };

    // Safeguard 1: One-Spine Invariant (X = 28 pt) in Expanded (248 pt) and Collapsed (56 pt).
    assert_eq!(rt.state.sidebar_mode, SidebarMode::Expanded);
    assert_eq!(el_rect(&rt, "sidebar-pane")[2], 248.0);
    let slugs: Vec<String> = rt.state.projects.iter().map(|p| p.slug.clone()).collect();
    for slug in &slugs {
        let r = el_rect(&rt, &format!("project-icon:{slug}"));
        assert!((r[0] + r[2] / 2.0 - 28.0).abs() < 0.5, "expanded icon {slug} center != 28.0 ({r:?})");
    }

    // Safeguard 4: pointer toggle animates width over 200 ms EASE_OUT when Reduce Motion is off.
    rt.set_system_reduced_motion(false);
    rt.frame(1.0 / 60.0);
    let tr = el_rect(&rt, "sidebar-toggle");
    let (tx_x, tx_y) = (tr[0] + tr[2] * 0.5, tr[1] + tr[3] * 0.5);
    rt.pointer_move(tx_x, tx_y);
    rt.pointer_down(tx_x, tx_y);
    rt.pointer_up(tx_x, tx_y);
    rt.frame(0.05);
    let mid_w = el_rect(&rt, "sidebar-pane")[2];
    let expected_w = 248.0 + (56.0 - 248.0) * loom_app::theme::motion::EASE_OUT.eval(0.05 / 0.20);
    assert!((mid_w - expected_w).abs() < 2.0, "pointer toggle must follow EASE_OUT(0.20) at t=50 ms: got {mid_w:.2}, expected {expected_w:.2}");
    rt.frame(0.25);
    assert_eq!(el_rect(&rt, "sidebar-pane")[2], 56.0, "pointer toggle settles at 56 pt");

    rt.pointer_down(tx_x, tx_y);
    rt.pointer_up(tx_x, tx_y);
    rt.frame(0.25);
    assert_eq!(el_rect(&rt, "sidebar-pane")[2], 248.0);

    // Active project filter is ignored while collapsed so every project stays reachable.
    rt.update(|s, _| s.project_filter = rune::TextEdit::new("zzzz-no-match"));
    rt.frame(1.0 / 60.0);

    // Safeguard 2: Cmd+Shift+B and Reduce Motion snap instantaneously.
    rt.key(rune::KeyEvent { key: rune::Key::Command('b'), mods: rune::Mods { cmd: true, shift: true, ..rune::Mods::default() } });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.sidebar_mode, SidebarMode::Collapsed);
    assert_eq!(el_rect(&rt, "sidebar-pane")[2], 56.0);
    for slug in &slugs {
        let tile = el_rect(&rt, &format!("project:{slug}"));
        assert_eq!((tile[2], tile[3]), (40.0, 40.0));
        let icon = el_rect(&rt, &format!("project-icon:{slug}"));
        assert!((icon[0] + icon[2] / 2.0 - 28.0).abs() < 0.5, "collapsed icon {slug} center != 28.0");
    }
    for util_key in ["sidebar-new", "sidebar-palette", "sidebar-loom-settings"] {
        let r = el_rect(&rt, util_key);
        assert_eq!((r[2], r[3]), (32.0, 32.0));
        assert!((r[0] + r[2] / 2.0 - 28.0).abs() < 0.5, "collapsed utility {util_key} center != 28.0");
    }
}

#[test]
fn collapsed_sidebar_rail_hover_card_and_a11y_safeguards() {
    use loom_app::state::RailHoverTarget;
    use loom_core::model::SidebarMode;

    let mut rt = scene_with("sidebar-icons", |_| {});
    let el_rect = |rt: &rune::Runtime<loom_app::state::UiState>, key: &str| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing element {key}")).rect
    };
    rt.key(rune::KeyEvent { key: rune::Key::Command('b'), mods: rune::Mods { cmd: true, shift: true, ..rune::Mods::default() } });
    rt.frame(1.0 / 60.0);

    // Safeguard 3: 7 pt dot + 2 pt cutout ring = 11x11 pt badge on top-right of 28 pt icon.
    let dot_rect = el_rect(&rt, "collapsed-status-dot");
    assert_eq!((dot_rect[2], dot_rect[3]), (11.0, 11.0));

    // Safeguard 4: unclipped Floating hover card + preserved accessible labels.
    let first_slug = rt.state.projects[0].slug.clone();
    let tile_el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(&format!("project:{first_slug}"))).unwrap();
    let a11y_label = tile_el.label.as_deref().unwrap_or("");
    assert!(a11y_label.contains(&rt.state.projects[0].name), "collapsed tile preserves a11y name: {a11y_label}");

    rt.update(|s, _| s.sidebar_ui.rail_hover = Some(RailHoverTarget::Project(first_slug.clone())));
    rt.frame(1.0 / 60.0);
    assert!(el_rect(&rt, "sidebar-rail-hover-card")[0] >= 56.0);
    assert!(has(&rt, "rail-hover-name"));

    rt.update(|s, _| s.sidebar_ui.rail_hover = Some(RailHoverTarget::Action("sidebar-new")));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "rail-hover-action"));
    assert!(text_under(&rt, "sidebar-rail-hover-card").contains("New project"));
    assert!(text_under(&rt, "sidebar-rail-hover-card").contains("⌘N"));

    // Reduce Motion pointer toggle snaps immediately; Option+Cmd+Shift+B hides completely.
    rt.set_system_reduced_motion(true);
    click(&mut rt, "sidebar-toggle");
    assert_eq!(rt.state.sidebar_mode, SidebarMode::Expanded);
    assert_eq!(el_rect(&rt, "sidebar-pane")[2], 248.0);

    rt.key(rune::KeyEvent { key: rune::Key::Command('b'), mods: rune::Mods { cmd: true, shift: true, alt: true, ..rune::Mods::default() } });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.sidebar_mode, SidebarMode::Hidden);
    assert_eq!(el_rect(&rt, "sidebar-pane")[2], 0.0);
}

#[test]
fn sidebar_three_states_drag_to_hide_and_vertical_traffic_lights_have_zero_overlap() {
    use loom_core::model::SidebarMode;

    let el_rect = |rt: &rune::Runtime<loom_app::state::UiState>, key: &str| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing element {key}")).rect
    };

    for inset in [76.0_f32, 0.0_f32] {
        let mut rt = scene_with("sidebar-icons", |_| {});
        rt.set_system_reduced_motion(true);
        rt.set_titlebar_inset(inset);
        rt.frame(1.0 / 60.0);

        // 1. Expanded: toggle sits in sidebar header past traffic lights; title sits in main pane.
        assert_eq!(rt.state.effective_sidebar_mode(), SidebarMode::Expanded);
        let toggle = el_rect(&rt, "sidebar-toggle");
        let title = el_rect(&rt, "title");
        if inset > 0.0 {
            assert!(toggle[0] >= inset + 8.0 - 0.5, "expanded toggle clears horizontal traffic lights: {toggle:?}");
        }
        assert!(title[0] >= 248.0 + 12.0 - 0.5, "expanded title sits cleanly inside main pane: {title:?}");

        // 2. Toggle button -> Slim (Collapsed 56 pt rail) with vertical traffic lights.
        click(&mut rt, "sidebar-toggle");
        assert_eq!(rt.state.effective_sidebar_mode(), SidebarMode::Collapsed);
        assert_eq!(el_rect(&rt, "sidebar-pane")[2], 56.0);
        let toggle = el_rect(&rt, "sidebar-toggle");
        let title = el_rect(&rt, "title");
        let new_btn = el_rect(&rt, "sidebar-new");
        assert!(toggle[0] >= 56.0 + 12.0 - 0.5, "slim toggle sits cleanly inside main toolbar: {toggle:?}");
        assert!(title[0] >= toggle[0] + toggle[2] + 8.0 - 0.5, "slim title clears toggle (no overlap): toggle={toggle:?} title={title:?}");
        if inset > 0.0 {
            let v_rects = loom_app::macos_chrome::vertical_rects(56.0, 14.0);
            let green_bottom = v_rects[2][1] + v_rects[2][3];
            assert!(new_btn[1] >= green_bottom + 12.0, "slim rail icons clear vertical green button: new_btn={new_btn:?} green_bottom={green_bottom}");
            assert!(v_rects[2][0] + v_rects[2][2] <= 56.0 - 16.0, "vertical lights stay well inside 56 pt rail");
        }

        // 3. Toggle button from Slim -> Expanded.
        click(&mut rt, "sidebar-toggle");
        assert_eq!(rt.state.effective_sidebar_mode(), SidebarMode::Expanded);
        assert_eq!(el_rect(&rt, "sidebar-pane")[2], 248.0);

        // 4. Drag sidebar resize handle past collapse threshold -> 0 pt Hidden with zero overlap.
        rt.update(|s, _| s.sidebar.drag_to(40.0));
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.effective_sidebar_mode(), SidebarMode::Hidden);
        assert_eq!(el_rect(&rt, "sidebar-pane")[2], 0.0);
        let toggle = el_rect(&rt, "sidebar-toggle");
        let title = el_rect(&rt, "title");
        if inset > 0.0 {
            assert!(toggle[0] >= inset + 8.0 - 0.5, "hidden toggle clears horizontal traffic lights: {toggle:?}");
        } else {
            assert!(toggle[0] >= 20.0 - 0.5, "fullscreen hidden toggle respects main pane inset: {toggle:?}");
        }
        assert!(title[0] >= toggle[0] + toggle[2] + 8.0 - 0.5, "drag-hidden title never overlaps toggle: toggle={toggle:?} title={title:?}");

        // After release, poll automatically commits SidebarMode::Hidden to state and prefs.
        assert_eq!(rt.state.sidebar_mode, SidebarMode::Hidden);
        assert_eq!(rt.state.prefs().sidebar_mode, Some(SidebarMode::Hidden));

        // 5. Clicking sidebar toggle from Hidden cleanly restores Expanded.
        click(&mut rt, "sidebar-toggle");
        assert_eq!(rt.state.effective_sidebar_mode(), SidebarMode::Expanded);
        assert_eq!(el_rect(&rt, "sidebar-pane")[2], 248.0);
    }
}

#[test]
fn p1_select_ax_labels_and_queue_naming() {
    let assert_no_raw_select_names = |rt: &rune::Runtime<loom_app::state::UiState>, ctx: &str| {
        for el in rt.elements() {
            if let Some(lbl) = el.label.as_deref()
                && (lbl.starts_with("settings-") || lbl.starts_with("loom-settings-"))
            {
                panic!("{ctx}: raw key leaked into AX label: key={:?} label={lbl:?}", el.key);
            }
        }
    };
    let rt = scene_with("settings-workflow", |_| {});
    assert_no_raw_select_names(&rt, "Project Settings > Workflow");
    assert!(rt.elements().iter().any(|e| e.label.as_deref() == Some("Coordinator model")));
    assert!(rt.elements().iter().any(|e| e.label.as_deref() == Some("Permission mode")));

    for name in ["loom-settings", "loom-settings-agents", "loom-settings-advanced"] {
        let rt_tab = scene_with(name, |s| { s.disclosures.loom_timing = true; });
        assert_no_raw_select_names(&rt_tab, name);
    }
    let adv = scene_with("loom-settings-advanced", |s| { s.disclosures.loom_timing = true; });
    assert!(adv.elements().iter().any(|e| e.label.as_deref() == Some("Max budget per call")));
    assert!(adv.elements().iter().any(|e| e.label.as_deref() == Some("Coordinator turn timeout")));

    // F12: unified "Needs you" naming across toolbar toggle and Quick Jump (aligned with PR #414).
    let main = scene_with("conversation", |s| s.inspector.set_open(true));
    let toggle = main.elements().into_iter().find(|e| e.key.as_deref() == Some("needs-toggle")).expect("needs-toggle");
    assert_eq!(toggle.label.as_deref(), Some("Hide Needs you"));
    assert_eq!(toggle.help.as_deref(), Some("Hide Needs you · ⌥⌘I"));
    let rail = main.elements().into_iter().find(|e| e.key.as_deref() == Some("needs-rail")).expect("needs-rail");
    assert_eq!((rail.role, rail.label.as_deref()), ("region", Some("Queue")));
    let cmds: Vec<String> = loom_app::view::palette::all(&main.state).into_iter().map(|i| i.title).collect();
    assert!(cmds.iter().any(|t| t == "Toggle Needs you"), "Quick Jump must list Toggle Needs you: {cmds:?}");
    assert!(!cmds.iter().any(|t| t == "Toggle Overview"), "Quick Jump must not list misleading Toggle Overview");
}

#[test]
fn p1_review_diff_menus_and_branch_chip() {
    let mut rt = scene_with("review", |s| {
        s.inspector.set_open(false);
    });
    // F10: no duplicate gutter "Comment on this line" trigger; single diff-comment per line.
    assert!(!rt.elements().iter().any(|e| e.label.as_deref() == Some("Comment on this line")), "F10: duplicate gutter comment button must be removed");
    assert!(rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("diff-comment:0:"))));

    // F17: review-branch uses available strip width beyond the old 136 pt cap.
    let branch_w = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("review-branch")).expect("review-branch").rect[2];
    assert!(branch_w > 220.0, "F17: review-branch should expand beyond old 136 pt cap, got {branch_w}");

    // F11 (Review): crisp 1-line menu rows (~232 pt) with .help() tooltips.
    click(&mut rt, "review-menu");
    let wrap_el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("review-wrap")).expect("review-wrap");
    assert!(wrap_el.help.as_deref().is_some_and(|h| !h.is_empty()), "F11: review-wrap needs .help() tooltip");
    assert!(wrap_el.rect[2] <= 290.0 && wrap_el.rect[3] <= 34.0, "F11: review-wrap must be crisp 1-line row, got {:?}", wrap_el.rect);

    // F11 (Terminal): crisp 1-line menu rows right-aligned inside main-pane.
    let mut trt = scene_with("terminal-open", |_| {});
    click(&mut trt, "terminal-menu");
    let main_r = trt.elements().into_iter().find(|e| e.key.as_deref() == Some("main-pane")).expect("main-pane").rect;
    let restart = trt.elements().into_iter().find(|e| e.key.as_deref() == Some("terminal-menu-restart")).expect("terminal-menu-restart");
    assert!(restart.help.as_deref().is_some_and(|h| !h.is_empty()), "F11: terminal-menu-restart needs .help() tooltip");
    assert!(restart.rect[2] <= 290.0 && restart.rect[3] <= 34.0, "F11: terminal-menu-restart must be crisp 1-line row, got {:?}", restart.rect);
    assert!(restart.rect[0] + restart.rect[2] <= main_r[0] + main_r[2] + 1.0, "F11: terminal menu must stay inside main-pane: item={:?} main={main_r:?}", restart.rect);
}

#[test]
fn openui_phase2_forms_scene_renders_all_controls_and_expand_button() {
    let rt = scene_with("openui-phase2-forms", |_| {});
    let text = screen_text(&rt);
    assert!(
        text.contains("Deploy Configuration"),
        "openui-phase2-forms must render 'Deploy Configuration': {text}"
    );
    for key in [
        "entry:2:openui:0",
        "entry:2:openui:0:expand",
        "entry:2:openui:0:field:service",
        "entry:2:openui:0:field:env",
        "entry:2:openui:0:field:replicas:inc",
        "entry:2:openui:0:field:canary",
    ] {
        assert!(has(&rt, key), "openui-phase2-forms must render {key}");
    }
}

#[test]
fn mermaid_fences_render_natively_with_copy_and_fallback() {
    let rt = scene_with("mermaid", |_| {});
    assert!(has(&rt, "entry:2:diagram-copy:0"), "first valid Mermaid diagram rendered natively with diagram frame");
    assert!(has(&rt, "entry:2:diagram-copy:1"), "second valid Mermaid diagram rendered natively with diagram frame");
    assert!(!has(&rt, "entry:2:diagram-copy:2") && screen_text(&rt).contains("not_a_real_diagram ???"), "malformed Mermaid fell back to a syntax-highlighted code block");
}



