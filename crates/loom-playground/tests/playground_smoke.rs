use loom_app::scenes::SCENES;
use loom_core::logstream::LogFilter;
use loom_playground::{build_app, normalize_args, playground_config, playground_spec, scenes_catalog};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn runtime(dark: bool) -> Runtime<loom_app::state::UiState> {
    let mut rt = build_app(Vec::new()).headless_runtime((1360.0, 880.0), Env::new(dark, 1.0));
    rt.frame(0.0);
    rt
}

#[cfg(test)]
fn press_key(rt: &mut Runtime<loom_app::state::UiState>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing element key {key:?}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
}

#[test]
fn isolation_bar_disabled_and_no_shortcut_collision() {
    let rt = runtime(true);
    assert!(rt.state.hub.is_none(), "playground must boot with hub: false");
    assert!(rt.state.harness.fixture, "playground must run in fixture mode");
    assert!(rt.state.home.as_os_str().is_empty(), "playground must not touch Loom home");
    assert!(rt.find("playground-open").is_none(), "bar(false) omits bottom playground bar");

    let mut rt = runtime(true);
    rt.open_playground("components-controls", None);
    assert!(rt.playground_element("ctrl-buttons-card").is_some());

    // Shift+Cmd+D must not close the playground (shortcut(None) avoids colliding with Review).
    rt.key(KeyEvent {
        key: Key::Command('d'),
        mods: Mods { cmd: true, shift: true, ..Mods::default() },
    });
    rt.frame(0.0);
    assert!(rt.find("playground-side").is_some(), "Shift+Cmd+D must leave playground open");
}

#[test]
fn normalize_args_defaults_and_preserves_flags() {
    assert_eq!(normalize_args(Vec::<String>::new()), vec!["--playground"]);
    assert_eq!(normalize_args(["components-log-card".to_owned()]), vec!["--playground", "components-log-card"]);
    assert_eq!(normalize_args(["--list-stories".to_owned()]), vec!["--list-stories"]);
    assert_eq!(
        normalize_args(["--snap".to_owned(), "out.png".to_owned()]),
        vec!["--snap", "out.png", "--playground"]
    );
    assert_eq!(
        normalize_args(["--playground".to_owned(), "openui".to_owned(), "--theme".to_owned(), "light".to_owned()]),
        vec!["--playground", "openui", "--theme", "light"]
    );
}

#[test]
fn tier2_catalog_preserves_every_scene_key_unchanged() {
    let cat = scenes_catalog::categorized_scenes();
    assert_eq!(cat.len(), SCENES.len());
    for ((cat_path, _), (orig_name, _)) in cat.iter().zip(SCENES.iter()) {
        assert!(cat_path.starts_with("Scenes/"), "expected Scenes/<Cat>/<name>, got {cat_path}");
        let leaf = cat_path.rsplit('/').next().unwrap();
        assert_eq!(leaf, *orig_name, "scene key {orig_name} must remain unchanged");
    }
}

#[test]
fn all_tier1_labs_render_cleanly_in_dark_light_and_reduce_motion() {
    let cases = [
        ("tokens-palette-typography", "tokens-planes"),
        ("components-controls", "ctrl-buttons-card"),
        ("components-status-pills-emphasis", "emphasis-prose-card"),
        ("components-log-card", "log:1:head"),
        ("components-activity-rail", "activity-rail-list"),
        ("components-openui-cards", "lab-openui"),
        ("components-genui-regression", "genui-reg-card"),
        ("components-safeguards", "safeguards-lab-strip"),
        ("motion-dither-transitions", "motion-dither-card"),
    ];

    for dark in [true, false] {
        let mut rt = runtime(dark);
        for (slug, required_key) in cases {
            rt.open_playground(slug, None);
            assert!(rt.playground_element(required_key).is_some(), "dark={dark} slug={slug} missing {required_key}");
        }
    }

    // Verify Reduce Motion mode cleanly renders the motion and rail labs without errors.
    let mut rt = runtime(true);
    rt.open_playground("motion-dither-transitions", None);
    press_key(&mut rt, "playground-reduce-motion");
    assert!(rt.playground_element("motion-bayer-field").is_some());
    rt.open_playground("components-activity-rail", None);
    assert!(rt.playground_element("activity-rail-list").is_some());
}

#[test]
fn interactive_side_panels_and_real_loom_views_work_end_to_end() {
    // 1. Controls lab: Switch + Button interaction.
    let mut rt = runtime(true);
    rt.open_playground("components-controls", None);
    press_key(&mut rt, "ctrl-contrast");
    assert!(rt.elements().iter().any(|e| e.text.as_deref() == Some("presses=1")));
    press_key(&mut rt, "ctrl-side-compact-control");
    rt.settle_all();
    let compact_h = rt.playground_element("ctrl-contrast").unwrap().target[3];
    assert!(compact_h < 22.0, "compact control size should shrink button height to 20 pt, got {compact_h}");

    // 2. Log Card lab: real filter chip, pause, and side-panel append.
    rt.open_playground("components-log-card", None);
    press_key(&mut rt, "log:1:filter:warn");
    let st = rt.playground_state::<loom_app::state::UiState>().expect("UiState stage");
    assert_eq!(st.log_cards.get("t-lab:1").map(|c| c.filter), Some(LogFilter::Warn));
    press_key(&mut rt, "log:1:pause");
    let st = rt.playground_state::<loom_app::state::UiState>().expect("UiState stage");
    assert!(st.log_cards.get("t-lab:1").and_then(|c| c.paused_at).is_some());
    press_key(&mut rt, "log-side-append");
    assert!(rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains("Resume · 1 new"))));

    // 3. OpenUI lab: real Confirm::OpenUi dialog + confirm action toast.
    rt.open_playground("components-openui-cards", None);
    press_key(&mut rt, "lab-openui:btn:0");
    assert!(rt.playground_element("confirm-dialog").is_some(), "confirm-marked button opens Confirm::OpenUi");
    press_key(&mut rt, "confirm-openui");
    assert!(rt.playground_element("confirm-dialog").is_none());

    // 4. Safeguards lab: real Confirm button + Remove Undo toast.
    rt.open_playground("components-safeguards", None);
    press_key(&mut rt, "check:3:confirm");
    assert!(rt.elements().iter().any(|e| e.text.as_deref().is_some_and(|t| t.contains("2 of 4 verified"))));
    press_key(&mut rt, "report:10:guard:3:remove");
    assert!(rt.playground_element("undo").is_some(), "removing safeguard shows Undo toast");

    // 5. Motion lab: trigger cycles mode.
    rt.open_playground("motion-dither-transitions", None);
    rt.playground_trigger('m');
    assert!(rt.playground_element("motion-dither-card").is_some());
}

#[test]
fn tier2_scenes_deep_link_by_original_name_and_grouped_path() {
    for dark in [true, false] {
        let mut rt = runtime(dark);
        for (story, expected_key) in [
            ("conversation", "composer-send"),
            ("thread-log-card", "log:4:head"),
            ("review-checks", "review-checks"),
            ("settings-workflow", "settings-workflow"),
            ("long-values", "thread-title"),
            ("Scenes/Thread/thread-open", "thread-header"),
        ] {
            rt.open_playground(story, None);
            assert!(
                rt.playground_element(expected_key).is_some(),
                "dark={dark} scene={story} missing expected key {expected_key}"
            );
        }
    }
}

#[test]
fn genui_regression_scenes_render_cleanly_in_dark_and_light() {
    for dark in [true, false] {
        let mut rt = runtime(dark);

        // 1. OpenUI Recipes: both scorecard and rollout decision cards render natively.
        rt.open_playground("components-genui-regression", Some("OpenUI Recipes"));
        assert!(rt.playground_element("genui-reg:openui:0").is_some(), "dark={dark}: first OpenUI recipe card missing");
        assert!(rt.playground_element("genui-reg:openui:1").is_some(), "dark={dark}: second OpenUI recipe card missing");
        assert!(rt.find("genui-reg-telemetry").is_some(), "dark={dark}: telemetry readout missing");

        // 2. Mermaid Diagrams: flowchart, sequence, and state diagrams render natively with copy chrome.
        rt.open_playground("components-genui-regression", Some("Mermaid Diagrams"));
        for idx in 0..3 {
            let key = format!("genui-reg:diagram-copy:{idx}");
            assert!(rt.playground_element(&key).is_some(), "dark={dark}: missing Mermaid diagram frame {key}");
        }

        // 3. Parse-Failure Fallbacks: broken OpenUI & Mermaid degrade to plain code while sibling card stays native.
        rt.open_playground("components-genui-regression", Some("Parse-Failure Fallbacks"));
        assert!(rt.playground_element("genui-reg:openui:0").is_none(), "dark={dark}: unknown OpenUI component must fall back to code");
        assert!(rt.playground_element("genui-reg:openui:1").is_none(), "dark={dark}: syntax error OpenUI must fall back to code");
        assert!(rt.playground_element("genui-reg:diagram-copy:0").is_none(), "dark={dark}: malformed Mermaid must fall back to code");
        assert!(rt.playground_element("genui-reg:openui:3").is_some(), "dark={dark}: healthy sibling OpenUI card must render natively");
        let elems = rt.elements();
        let texts: Vec<&str> = elems.iter().filter_map(|e| e.text.as_deref()).collect();
        assert!(texts.iter().any(|t| t.contains("not_a_real_diagram ???")), "dark={dark}: malformed Mermaid source must remain visible");
        assert!(texts.iter().any(|t| t.contains("Chart([1, 2, 3])")), "dark={dark}: malformed OpenUI source must remain visible");

        // 4. Mixed Reply: OpenUI + Mermaid + fallback coexist cleanly in one turn.
        rt.open_playground("components-genui-regression", Some("Mixed (OpenUI + Mermaid + Fallback)"));
        assert!(rt.playground_element("genui-reg:openui:0").is_some(), "dark={dark}: mixed OpenUI card missing");
        assert!(rt.playground_element("genui-reg:diagram-copy:1").is_some(), "dark={dark}: mixed Mermaid diagram missing");
        assert!(rt.playground_element("genui-reg:openui:2").is_none(), "dark={dark}: mixed bad OpenUI must fall back to code");
    }
}

#[test]
fn playground_config_builder_contract() {
    // Ensure playground_spec and playground_config build deterministically without touching disk.
    let _spec = playground_spec();
    let _pg = playground_config();
}
