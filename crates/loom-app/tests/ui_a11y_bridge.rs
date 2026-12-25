//! The app as a screen reader and an agent meet it (research prototype of vercel-labs/ui's
//! `snapshot`/`act` and `checkPattern`; helpers in `common/a11y.rs`, findings in
//! docs/research/vercel-labs-ui.md).

mod common;
use common::a11y::*;
use common::*;
use loom_app::state::UiState;
use loom_core::skills::{Catalog, Skill};
use rune::Runtime;
use serde_json::json;

fn pin_skills(rt: &mut Runtime<UiState>) {
    let mut all: Vec<Skill> = (1..=12).map(|i| Skill { name: format!("sk-{i:02}"), description: format!("Skill number {i}."), providers: vec!["pi"] }).collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    rt.update(move |s, _| s.slash.catalog = Catalog::pinned(all));
    rt.frame(1.0 / 60.0);
}

fn boot_project(tag: &str) -> (Fake, Runtime<UiState>) {
    let f = Fake::new(tag, json!([coord("hello", "Hi.", json!([])), quiet_reports()]));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    (f, rt)
}

#[cfg(test)]
/// A fixture scene, headless and without a hub.
fn scene(name: &str) -> Runtime<UiState> {
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("no scene {name}")).1;
    let mut rt = rune::App::new(loom_app::spec())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s
        })
        .headless_runtime(loom_app::SIZE, rune::Env::new(false, 2.0));
    // Settle layout and entrance animations once, as ui_phase4's scene helper does.
    rt.frame(0.0);
    for _ in 0..8 {
        if !rt.frame(0.0) {
            break;
        }
    }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    rt
}

#[cfg(test)]
/// Run `f` over `items` on up to eight threads and return the results in item order. Each call
/// builds its own runtime, so nothing is shared between workers.
fn par_map<I: Sync, T: Send>(items: &[I], f: impl Fn(&I) -> T + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(items.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(16 * 1024 * 1024)
                .spawn_scoped(scope, || loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some(item) = items.get(i) else { break };
                    let out = f(item);
                    done.lock().unwrap_or_else(|e| e.into_inner()).push((i, out));
                })
                .expect("spawn scoped a11y worker");
        }
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, t)| t).collect()
}

// ---- snapshot and act -----------------------------------------------------------------------------

#[test]
fn an_agent_sends_a_message_by_name_with_no_pointer() {
    let (_f, mut rt) = boot_project("a11y-act");
    // The composer's text field is keyed `input` in the tree (the kit's inner key), not
    // `composer-input`, so a key from `--tree` does not reach it; its name does.
    find(&rt, "composer-input").unwrap_err();
    set_text(&mut rt, "Message", "hello").unwrap();
    assert_eq!(find(&rt, "Message").unwrap().value.as_deref(), Some("hello"));
    press(&mut rt, "Send").unwrap();
    pump_until(&mut rt, 10.0, "the reply", |rt| has(rt, "entry:2"));
    assert!(screen_text(&rt).contains("Hi."));
    // A wrong name is refused, never guessed.
    assert!(press(&mut rt, "Delete everything").unwrap_err().contains("no control named"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn every_control_on_the_live_main_screen_has_a_name_no_other_control_holds() {
    let (_f, mut rt) = boot_project("a11y-names");
    open_rail(&mut rt);
    click(&mut rt, "composer-input");
    type_text(&mut rt, "draft");
    let controls = snapshot(&rt);
    assert!(controls.len() > 15, "{controls:#?}");
    assert_eq!(unnamed(&controls), Vec::<String>::new(), "controls a reader cannot name or an action cannot reach");
    assert_eq!(clashes(&controls), Vec::<String>::new(), "names a lookup cannot tell apart");
    assert_eq!(structure(&rt.accessibility_json()), Vec::<String>::new());
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- every scene ----------------------------------------------------------------------------------

/// Every scene in `SCENES` order: its name, how many elements it draws, and its accessibility tree.
/// Building all of them is the slowest thing the UI tests do, so the tests that sweep them share
/// one pass.
static EVERY_SCENE: std::sync::LazyLock<Vec<(&'static str, usize, serde_json::Value)>> = std::sync::LazyLock::new(|| {
    let names: Vec<&'static str> = loom_app::scenes::SCENES.iter().map(|(n, _)| *n).collect();
    par_map(&names, |name| {
        let rt = scene(name);
        (*name, rt.elements().len(), rt.accessibility_json())
    })
});

/// Every Loom-owned and rune-kit control carries a unique file- or row-scoped accessible name;
/// any duplicate fails.
const KNOWN_DUPLICATES: &[&str] = &[];

#[test]
fn every_scene_names_every_control_and_keeps_the_apg_structure_rules() {
    let mut problems = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (name, elements, tree) in EVERY_SCENE.iter() {
        if *elements <= 10 {
            problems.push(format!("{name}: rendered almost nothing ({elements} elements)"));
        }
        let controls = snapshot_of(tree);
        problems.extend(structure(tree).into_iter().map(|p| format!("{name}: {p}")));
        problems.extend(unnamed(&controls).into_iter().map(|p| format!("{name}: unnamed or unkeyed {p}")));
        for (n, keys) in duplicates(&controls) {
            // Long names are a file's or an image's own name: two views of one thing.
            if n.split(' ').count() <= 4 {
                if !KNOWN_DUPLICATES.contains(&n.as_str()) {
                    problems.push(format!("{name}: {} controls named {n:?}: {}", keys.len(), keys.join(" ")));
                }
                seen.insert(n);
            }
        }
    }
    assert_eq!(problems, Vec::<String>::new());
    let fixed: Vec<&&str> = KNOWN_DUPLICATES.iter().filter(|n| !seen.contains(**n)).collect();
    assert!(fixed.is_empty(), "no longer duplicated, take them off KNOWN_DUPLICATES: {fixed:?}");
}

// ---- patterns, pressed ----------------------------------------------------------------------------

#[test]
fn the_slash_menu_against_the_apg_combobox_pattern() {
    let (_f, mut rt) = boot_project("a11y-slash");
    pin_skills(&mut rt);
    click(&mut rt, "composer-input");
    type_text(&mut rt, "/");
    assert!(has(&rt, "slash-list"));
    assert_eq!(check_combobox(&mut rt, "composer", "slash-list"), Vec::<String>::new());
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_palette_against_the_apg_combobox_pattern() {
    let (_f, mut rt) = boot_project("a11y-palette");
    press(&mut rt, "Quick jump").unwrap();
    pump_until(&mut rt, 5.0, "the palette", |rt| has(rt, "palette-list"));
    assert_eq!(check_combobox(&mut rt, "palette", "palette-list"), Vec::<String>::new());

    // Reopen and test with fallback note visible (Tier 6 typo match).
    press(&mut rt, "Quick jump").unwrap();
    pump_until(&mut rt, 5.0, "the palette for fallback", |rt| has(rt, "palette-list"));
    type_text(&mut rt, "settkngs");
    pump_until(&mut rt, 5.0, "fallback note visible", |rt| has(rt, "palette-fallback-note") && has(rt, "palette-item:1"));
    assert_eq!(check_combobox(&mut rt, "palette", "palette-list"), Vec::<String>::new());

    // Reopen in Messages scope with multiple hits and verify APG combobox stays green.
    press(&mut rt, "Quick jump").unwrap();
    pump_until(&mut rt, 5.0, "the palette for messages", |rt| has(rt, "palette-list"));
    rt.update(|s, _| {
        use loom_core::search::{SearchHit, SearchSource, SearchSpeaker};
        s.palette_scope = loom_app::state::PaletteScope::Messages;
        s.palette_query = rune::TextEdit::new("checkout");
        s.palette_search.dispatched_for = "checkout".into();
        s.palette_search.dispatched_slug = s.current.clone().unwrap_or_default();
        s.palette_search.hits = vec![
            SearchHit { source: SearchSource::Coordinator, entry_n: 1, ts: 100, speaker: SearchSpeaker::User, snippet: "Checkout first message".into(), tier: 2 },
            SearchHit { source: SearchSource::Coordinator, entry_n: 2, ts: 200, speaker: SearchSpeaker::Coordinator, snippet: "Checkout second message".into(), tier: 2 },
        ];
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(check_combobox(&mut rt, "palette", "palette-list"), Vec::<String>::new());
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- dialogs, radio groups, disclosures -----------------------------------------------------------

#[cfg(test)]
/// The first scene whose tree has a node keyed `key`.
fn scene_with(key: &str) -> (&'static str, Runtime<UiState>) {
    let (name, ..) = EVERY_SCENE.iter().find(|(_, _, tree)| node(tree, key).is_some()).unwrap_or_else(|| panic!("no scene has {key}"));
    (name, scene(name))
}

/// Like [`scene_with`], but tries the scenes `hints` name first and scans every scene only when
/// none of them has `key`: booting a scene costs far more than reading its tree.
fn scene_for_key(key: &str, hints: &[&'static str]) -> (&'static str, Runtime<UiState>) {
    for name in hints {
        let rt = scene(name);
        if node(&rt.accessibility_json(), key).is_some() {
            return (*name, rt);
        }
    }
    scene_with(key)
}

#[test]
fn the_new_project_dialog_against_the_apg_dialog_pattern() {
    let (_f, mut rt) = boot_project("a11y-dialog");
    let found = check_dialog(&mut rt, "sidebar-new", "new-project-dialog", |rt| key(rt, rune::Key::Text(" ".into())));
    assert_eq!(found, Vec::<String>::new(), "new project");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn radio_groups_against_the_apg_radio_group_pattern() {
    let (name, mut rt) = scene_for_key("customize-symbols", &["settings-icon"]);
    assert_eq!(check_radio_group(&mut rt, "customize-symbols"), Vec::<String>::new(), "{name}/customize-symbols");
    assert_eq!(check_radio_group(&mut rt, "customize-colors"), Vec::<String>::new(), "{name}/customize-colors");
}

#[test]
fn disclosures_against_the_apg_disclosure_pattern() {
    // Every kind of disclosure in the scenes (by key before its first `:`), once each; menu
    // buttons (`hasPopup`) are menus, not disclosures.
    fn disclosures(n: &serde_json::Value, out: &mut Vec<String>) {
        if (has_state(n, "expanded") || has_state(n, "collapsed")) && n["hasPopup"].is_null() && let Some(k) = n["key"].as_str() {
            out.push(k.to_owned());
        }
        for c in n["children"].as_array().into_iter().flatten() {
            disclosures(c, out);
        }
    }
    // The first scene (in SCENES order) with each kind of disclosure is the one pressed.
    let mut kinds = std::collections::BTreeSet::new();
    let mut picks: Vec<(&'static str, String)> = Vec::new();
    for (name, _, tree) in EVERY_SCENE.iter() {
        let mut keys = Vec::new();
        disclosures(tree, &mut keys);
        for k in keys {
            if kinds.insert(k.split(':').next().unwrap().to_owned()) {
                picks.push((*name, k));
            }
        }
    }
    let all: Vec<String> = par_map(&picks, |(name, k)| {
        let mut rt = scene(name);
        check_disclosure(&mut rt, k).into_iter().map(|p| format!("{name}: {p}")).collect::<Vec<_>>()
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(kinds.len() >= 5, "{kinds:?}");
    assert!(all.is_empty(), "disclosure failures: {all:?}");
}

#[test]
fn the_mention_picker_against_the_apg_combobox_pattern() {
    let pickers: [(&str, &str, &[&'static str]); 1] = [("mention-list", "composer", &["mention-menu"])];
    for (list, field, hints) in pickers {
        let (name, mut rt) = scene_for_key(list, hints);
        // A scene sets state, not focus: put it in the field that controls the list.
        let field_key = {
            fn owner(n: &serde_json::Value, list: &str) -> Option<String> {
                if n["controls"].as_array().is_some_and(|c| c.iter().any(|k| k.as_str() == Some(list))) {
                    return n["key"].as_str().map(str::to_owned);
                }
                n["children"].as_array().into_iter().flatten().find_map(|c| owner(c, list))
            }
            owner(&rt.accessibility_json(), list).unwrap_or_else(|| panic!("{name}: no field controls {list}"))
        };
        assert!(rt.accessibility_action(&field_key, rune::accesskit::Action::Focus, None));
        rt.frame(1.0 / 60.0);
        assert_eq!(check_combobox(&mut rt, field, list), Vec::<String>::new(), "{name}/{list}");
    }
}

// ---- layer stack and focus recovery ---------------------------------------------------------------

#[test]
fn blocking_modal_pauses_page_shortcuts_and_escape_pops_top_layer_only() {
    let (_f, mut rt) = boot_project("a11y-layers");
    let cmd = |rt: &mut Runtime<UiState>, ch: char| {
        rt.key(rune::KeyEvent { key: rune::Key::Command(ch), mods: rune::Mods { cmd: true, ..rune::Mods::default() } });
        rt.frame(1.0 / 60.0);
    };

    // Open New Project modal with Cmd+N.
    cmd(&mut rt, 'n');
    assert!(rt.state.new_project.open);

    // Blocking modal pauses page-level shortcuts underneath it.
    cmd(&mut rt, 'k');
    assert!(!rt.state.palette_open, "Cmd+K must not open the palette over New Project");
    cmd(&mut rt, ',');
    assert_eq!(rt.state.screen, loom_app::state::Screen::Main, "Cmd+, must not open Settings over New Project");

    // Stack Confirm on top of New Project: first Escape dismisses only Confirm, second dismisses New Project.
    rt.update(|s, _| {
        s.confirm = Some(loom_app::state::Confirm::Delete { slug: "demo".into(), name: "Demo".into(), worktrees: 0, remove_worktrees: false });
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.confirm.is_some());

    key(&mut rt, rune::Key::Escape);
    assert!(rt.state.confirm.is_none(), "first Escape dismisses Confirm");
    assert!(rt.state.new_project.open, "New Project stays open underneath Confirm");

    key(&mut rt, rune::Key::Escape);
    assert!(!rt.state.new_project.open, "second Escape dismisses New Project");

    // Overview lets Cmd+K open the palette above it; Escape closes Palette first, then Overview.
    rt.update(|s, _| s.open_overview(loom_app::state::OverviewTab::Plan));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.overview_open);
    cmd(&mut rt, 'k');
    assert!(rt.state.palette_open, "Cmd+K opens the palette above Overview");
    key(&mut rt, rune::Key::Escape);
    assert!(!rt.state.palette_open && rt.state.overview_open, "first Escape returns from Palette to Overview");
    key(&mut rt, rune::Key::Escape);
    assert!(!rt.state.overview_open, "second Escape closes Overview");

    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn escape_on_review_clears_diff_selection_before_leaving_review() {
    let mut rt = scene("review");
    assert_eq!(rt.state.screen, loom_app::state::Screen::Review);
    // Select a line in the diff while nothing else holds focus.
    rt.update(|s, _| {
        s.diff.set_selection(Some(rune_kit::diff::LineRange::line(0, rune_kit::diff::LineRef::new(rune_kit::diff::Side::New, 1))));
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.diff.selection().is_some());

    // First Escape clears the diff selection and keeps the user on Review.
    key(&mut rt, rune::Key::Escape);
    assert_eq!(rt.state.screen, loom_app::state::Screen::Review, "first Escape must not leave Review while lines are selected");
    assert!(rt.state.diff.selection().is_none(), "first Escape must clear the diff selection");

    // Second Escape leaves Review back to Main.
    key(&mut rt, rune::Key::Escape);
    assert_eq!(rt.state.screen, loom_app::state::Screen::Main, "second Escape leaves Review");
}

#[test]
fn focus_recovers_after_answering_one_of_two_permission_cards() {
    let mut rt = scene("queue");
    let slug = rt.state.current.clone().expect("scene has current project");
    // Seed two permission ask cards at the top of the Needs You queue.
    rt.update(move |s, _| {
        let v = s.views.get_mut(&slug).unwrap();
        let base = v.threads[0].clone();
        v.threads.clear();
        v.transcripts.clear();
        for (tid, req, updated) in [("t-p1", "req-p1", 200), ("t-p2", "req-p2", 100)] {
            v.threads.push(loom_core::model::ThreadMeta {
                id: tid.into(),
                title: format!("Perm {tid}"),
                state: loom_core::model::ThreadState::WaitingOnYou(loom_core::model::Wait::Permission { tool: "Bash".into(), ask: "allow Bash".into() }),
                updated,
                ..base.clone()
            });
            v.transcripts.insert(
                tid.into(),
                vec![loom_core::model::TranscriptItem {
                    n: 1,
                    ts: 0,
                    body: loom_core::model::Item::Permission(loom_core::model::PermissionAsk { text: String::new(), id: req.into(), tool: "Bash".into(), detail: "cargo test".into(), status: loom_core::model::ReqStatus::Open, scope: None, review: None }),
                }],
            );
        }
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);

    // Focus Allow on the first permission card.
    assert!(rt.accessibility_action("needs-perm:req-p1:allow", rune::accesskit::Action::Focus, None));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.presented_focus_key(), Some("needs-perm:req-p1:allow"));

    // Answer/remove the first permission card while the second stays open.
    let slug = rt.state.current.clone().unwrap();
    rt.update(move |s, _| {
        let v = s.views.get_mut(&slug).unwrap();
        v.threads.retain(|t| t.id != "t-p1");
        v.transcripts.remove("t-p1");
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.presented_focus_key(), Some("needs-open:t-p2"), "focus must recover to the remaining permission card");
}

#[test]
fn focus_recovers_to_next_sibling_and_fallback_when_focused_item_vanishes() {
    let mut rt = scene("queue");
    // Collect two focusable thread rows in the Needs You queue.
    let slug = rt.state.current.clone().expect("scene has a current project");
    let rows: Vec<String> = snapshot(&rt)
        .into_iter()
        .filter_map(|c| c.key)
        .filter(|k| k.starts_with("needs-line:"))
        .collect();
    assert!(rows.len() >= 2, "queue scene should have at least two thread rows, got {rows:?}");

    let first_key = rows[0].clone();
    let second_key = rows[1].clone();
    let first_tid = first_key.strip_prefix("needs-line:").unwrap().to_owned();

    // Focus the first row and let poll record it.
    assert!(rt.accessibility_action(&first_key, rune::accesskit::Action::Focus, None));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.presented_focus_key(), Some(first_key.as_str()));

    // Remove that thread from the project: view drops the row and focus must recover to the next sibling.
    rt.update(move |s, _| {
        if let Some(v) = s.views.get_mut(&slug) {
            v.threads.retain(|t| t.id != first_tid);
        }
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.presented_focus_key(), Some(second_key.as_str()), "focus should recover to the next surviving queue row");

    // Remove all remaining threads: focus must fall back to the coordinator row instead of dropping to None.
    let slug = rt.state.current.clone().unwrap();
    rt.update(move |s, _| {
        if let Some(v) = s.views.get_mut(&slug) {
            v.threads.clear();
        }
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.presented_focus_key(), Some("needs-coordinator"), "focus should recover to the queue fallback when all items leave");
}

#[test]
fn stacked_undo_toasts_each_name_their_own_undo() {
    let mut rt = scene("delete-check-undo");
    let slug = rt.state.current.clone().unwrap();
    let check = loom_core::checks::Check::new(9, "Another", loom_core::checks::Origin::User, 0);
    rt.update(move |s, _| s.toast_undo("Deleted the prompt \u{201c}Review\u{201d}", loom_core::hub::Command::RestoreCheck { slug, tid: "t-0001".into(), check: Box::new(check) }));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let undos: Vec<Control> = snapshot(&rt).into_iter().filter(|c| c.name.starts_with("Undo")).collect();
    let names: Vec<&str> = undos.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names.len(), 2, "two toasts, two Undo buttons: {names:?}");
    assert!(names.contains(&"Undo: Removed the safeguard"), "{names:?}");
    assert!(names.contains(&"Undo: Deleted the prompt \u{201c}Review\u{201d}"), "{names:?}");
    assert!(clashes(&undos).is_empty(), "{:?}", clashes(&undos));
    // Each is pressed by its own name.
    press(&mut rt, "Undo: Removed the safeguard").unwrap();
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.toasts.len(), 1);
}

#[test]
fn row_icon_buttons_meet_32pt_hit_targets() {
    let cases: &[(&str, &[&str])] = &[
        ("thread-open", &["thread-menu"]),
        ("review-checks", &["review-menu", "check:1:menu"]),
        ("composer-queue-thread", &["tqueue:"]),
        ("new-project", &["np-repo:0-remove"]),
        ("overview-files", &["context-remove:"]),
    ];
    for (name, prefixes) in cases {
        let rt = scene(name);
        let els = rt.elements();
        for prefix in *prefixes {
            let matches: Vec<_> = els
                .iter()
                .filter(|e| {
                    e.key.as_deref().is_some_and(|k| {
                        if *prefix == "tqueue:" {
                            k.starts_with("tqueue:") && k.ends_with(":remove")
                        } else {
                            k == *prefix || k.starts_with(prefix)
                        }
                    })
                })
                .collect();
            assert!(!matches.is_empty(), "{name}: expected row icon button matching {prefix:?}");
            for m in matches {
                assert!(
                    m.rect[2] >= 32.0 - 0.5 && m.rect[3] >= 32.0 - 0.5,
                    "{name}: {:?} hit target {:?} is below 32 pt",
                    m.key,
                    m.rect
                );
            }
        }
    }
}

#[test]
fn question_card_keeps_one_contrast_fill_when_options_picked() {
    let mut rt = scene("thread-open");
    let slug = rt.state.current.clone().unwrap();
    let tid = rt.state.open_thread.clone().unwrap();
    let detail = serde_json::json!([{
        "header": "Checks",
        "question": "Which checks should run?",
        "multiSelect": true,
        "options": [
            {"label": "Lint", "description": "Static checks"},
            {"label": "Unit tests", "description": "Fast tests"},
            {"label": "Scenes", "description": "Headless snapshots"}
        ]
    }])
    .to_string();
    rt.update(move |s, _| {
        let v = s.views.get_mut(&slug).unwrap();
        let items = v.transcripts.get_mut(&tid).unwrap();
        items.clear();
        items.push(loom_core::model::TranscriptItem {
            n: 1,
            ts: 0,
            body: loom_core::model::Item::Permission(loom_core::model::PermissionAsk {
                id: "q-multi".into(),
                tool: "AskUserQuestion".into(),
                detail,
                status: loom_core::model::ReqStatus::Open,
                text: String::new(),
                scope: None,
                review: None,
            }),
        });
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "q:q-multi:0:0");
    click(&mut rt, "q:q-multi:0:1");
    rt.frame(1.0 / 60.0);

    // Picked options carry ARIA toggled ("checked") state and do not share the Answer button's Contrast fill.
    let tree = rt.accessibility_json();
    let opt0 = node(&tree, "q:q-multi:0:0").expect("first option");
    let opt1 = node(&tree, "q:q-multi:0:1").expect("second option");
    let opt2 = node(&tree, "q:q-multi:0:2").expect("third option");
    assert!(has_state(opt0, "checked"), "picked option 0 should expose checked state: {opt0}");
    assert!(has_state(opt1, "checked"), "picked option 1 should expose checked state: {opt1}");
    assert!(!has_state(opt2, "checked"), "unpicked option 2 should not be checked: {opt2}");

    let els = rt.elements();
    let find_el = |k: &str| els.iter().find(|e| e.key.as_deref() == Some(k)).unwrap_or_else(|| panic!("missing {k}"));
    let answer_fill = find_el("q:q-multi:answer").fill;
    let opt0_fill = find_el("q:q-multi:0:0").fill;
    let opt1_fill = find_el("q:q-multi:0:1").fill;
    assert_ne!(opt0_fill, answer_fill, "picked option 0 must not take Contrast fill");
    assert_ne!(opt1_fill, answer_fill, "picked option 1 must not take Contrast fill");
}

/// The terminal's split panes, dividers and header controls as a screen reader meets them: each
/// grid is a `terminal` named by its position, each divider and close control is named, the header
/// controls keep their names, and the status line is a polite live region.
#[test]
fn terminal_panes_dividers_and_header_controls_are_named_and_the_status_is_live() {
    let mut rt = scene("terminal-split");
    let tree = rt.accessibility_json();
    let mut grids = Vec::new();
    nodes_with_role(&tree, "terminal", &mut grids);
    let mut names: Vec<String> = grids.iter().map(|n| n["name"].as_str().unwrap_or_default().to_owned()).collect();
    names.sort();
    let panes: Vec<String> = (1..=names.len() / 2).flat_map(|i| [format!("Terminal pane {i}"), format!("Terminal pane {i} output")]).collect();
    assert!(names.len() >= 4 && names == panes, "each split pane and its text surface are named by position: {names:?}");
    for want in ["Hide terminal", "Clear", "Terminal actions", "Close terminal pane 1", "Close terminal pane 2"] {
        let c = find(&rt, want).unwrap_or_else(|e| panic!("{want}: {e}"));
        assert!(!c.name.is_empty() && c.role == "button", "{}", c.describe());
    }
    let dividers: Vec<Control> = snapshot(&rt).into_iter().filter(|c| c.key.as_deref().is_some_and(|k| k.starts_with("terminal-split:"))).collect();
    assert!(!dividers.is_empty() && dividers.iter().all(|c| c.name.starts_with("Resize ") && c.name.contains("terminal split")), "dividers are named: {dividers:?}");
    let dup = duplicates(&snapshot(&rt));
    assert!(dup.iter().all(|(name, _)| !name.to_lowercase().contains("terminal")), "no two terminal controls share a name: {dup:?}");

    // A busy shell says so, politely.
    rt.update(|s, _| s.terminal.status = loom_app::terminal::Status::Busy("cargo test".into()));
    rt.frame(1.0 / 60.0);
    let tree = rt.accessibility_json();
    let status = node(&tree, "terminal-status").expect("the status line is on screen while a job runs");
    assert!(has_state(status, "live-polite"), "{status}");
}

#[cfg(test)]
fn scene_themed(name: &str, dark: bool, size: (f32, f32)) -> Runtime<UiState> {
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("no scene {name}")).1;
    let mut rt = rune::App::new(loom_app::spec())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s
        })
        .headless_runtime(size, rune::Env::new(dark, 2.0));
    rt.frame(0.0);
    for _ in 0..8 {
        if !rt.frame(0.0) { break; }
    }
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    rt
}

#[cfg(test)]
fn assert_footer_zero_cls(dark: bool, inspector_w: f32) {
    let mut rt = scene_themed("research-decision", dark, loom_app::SIZE);
    rt.update(|s, _| {
        s.decision_picks.clear();
        s.inspector.set_open(true);
        s.inspector.set_width(inspector_w);
    });
    rt.frame(1.0 / 60.0);
    let rect_of = |rt: &Runtime<UiState>, key: &str| -> [f32; 4] {
        rt.elements().iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing key {key} (dark={dark}, insp={inspector_w})")).rect
    };
    let r0 = rect_of(&rt, "decision:t-0020:2:actions");
    // 0 -> 1 selection ("Select an option" -> "Confirm & start", "Stage first" disabled -> enabled).
    click(&mut rt, "decision:t-0020:2:0");
    let r1 = rect_of(&rt, "decision:t-0020:2:actions");
    assert!((r1[1] - r0[1]).abs() < 0.01 && (r1[3] - r0[3]).abs() < 0.01, "0->1 shifted footer (dark={dark}, insp={inspector_w}): {r0:?} -> {r1:?}");
    // 1 -> 2 selection ("Confirm & start" -> "Confirm & start (2)").
    click(&mut rt, "decision:t-0020:2:1");
    let r2 = rect_of(&rt, "decision:t-0020:2:actions");
    assert!((r2[1] - r0[1]).abs() < 0.01 && (r2[3] - r0[3]).abs() < 0.01, "1->2 shifted footer (dark={dark}, insp={inspector_w}): {r0:?} -> {r2:?}");
    // Submit -> pending transition (footer height & y stay identical).
    click(&mut rt, "decision:t-0020:2:confirm");
    let rp = rect_of(&rt, "decision:t-0020:2:pending-row");
    assert!((rp[1] - r0[1]).abs() < 0.01 && (rp[3] - r0[3]).abs() < 0.01, "submit->pending shifted footer (dark={dark}, insp={inspector_w}): {r0:?} -> {rp:?}");
    // Single-choice radio card (t-0021): 0 -> 1 selection -> submit pending.
    rt.update(|s, _| s.open_thread("t-0021"));
    rt.frame(1.0 / 60.0);
    let s0 = rect_of(&rt, "decision:t-0021:1:actions");
    click(&mut rt, "decision:t-0021:1:0");
    let s1 = rect_of(&rt, "decision:t-0021:1:actions");
    assert!((s1[1] - s0[1]).abs() < 0.01 && (s1[3] - s0[3]).abs() < 0.01, "radio 0->1 shifted footer (dark={dark}, insp={inspector_w}): {s0:?} -> {s1:?}");
    click(&mut rt, "decision:t-0021:1:confirm");
    let sp = rect_of(&rt, "decision:t-0021:1:pending-row");
    assert!((sp[1] - s0[1]).abs() < 0.01 && (sp[3] - s0[3]).abs() < 0.01, "radio submit->pending shifted footer (dark={dark}, insp={inspector_w}): {s0:?} -> {sp:?}");
}

#[test]
fn research_decision_card_has_zero_layout_shift_on_toggle_and_unique_controls() {
    for dark in [true, false] {
        for inspector_w in [384.0, 560.0] {
            assert_footer_zero_cls(dark, inspector_w);
        }
    }
    let rt = scene("research-decision");
    let controls = snapshot(&rt);
    assert_eq!(unnamed(&controls), Vec::<String>::new());
    assert_eq!(duplicates(&controls), Vec::<(String, Vec<String>)>::new());
    let decision_controls: Vec<Control> = controls.into_iter().filter(|c| c.key.as_deref().is_some_and(|k| k.starts_with("decision:") || k.starts_with("needs-review-options:"))).collect();
    assert!(decision_controls.len() >= 6, "expected option + action + rail controls: {decision_controls:?}");
    assert_eq!(clashes(&decision_controls), Vec::<String>::new());
}

#[test]
fn decision_parent_breadcrumb_uses_persisted_spawned_from_and_staged_buttons_show_pending() {
    let mut rt = scene("research-decision-staged");
    // Pressing Start thread on a staged follow-up immediately shows pending state, and a paused/freeze refusal toast clears it at once.
    click(&mut rt, "decision:t-0020:2:start:1");
    assert!(has(&rt, "decision:t-0020:2:staged-pending:1"), "staged Start thread must show immediate pending state");
    rt.update(|s, _| { s.apply(loom_core::hub::UiEvent::Toast("This project is paused. Resume it to send messages.".into())); });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "decision:t-0020:2:staged-pending:1"), "paused-project refusal toast must clear staged pending state");
    click(&mut rt, "decision:t-0020:2:start:1");
    assert!(has(&rt, "decision:t-0020:2:staged-pending:1"));
    rt.update(|s, _| { s.apply(loom_core::hub::UiEvent::Toast("New threads are paused for release freeze. Turn off Release freeze in Project Settings to start work.".into())); });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "decision:t-0020:2:staged-pending:1"), "release-freeze refusal toast must clear staged pending state");
    // Back to research breadcrumb works from persisted ThreadMeta.spawned_from even when parent transcript is unloaded.
    rt.update(|s, _| {
        s.decision_parents.clear();
        if let Some(v) = s.view_mut() {
            v.transcripts.remove("t-0020");
            if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0001") {
                t.spawned_from = Some("t-0020".into());
            }
        }
        s.open_thread("t-0001");
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "thread-details");
    assert!(has(&rt, "thread-back-research"), "Back to research provenance row in Details must work from ThreadMeta.spawned_from without loading parent transcript");
}

/// F19 & F24: `sidebar-toggle` sits at the leading position in AX tree order (not the end of
/// AXWindow); collapsed sidebar utility icons preserve `.help()` tooltips with macOS glyph
/// shortcuts; Loom Settings (gear) and Project Settings (sliders + `· ⌘;`) are visually distinct;
/// project rows expose `Action::ShowContextMenu` (`AXShowMenu`) in both Expanded and Collapsed modes.
#[test]
fn f19_and_f24_sidebar_ax_order_collapsed_tooltips_distinct_settings_icons_and_show_menu() {
    use loom_core::model::SidebarMode;

    // Distinct Loom Settings (gear) vs Project Settings (sliders) glyphs.
    assert_ne!(loom_app::theme::GEAR.name, loom_app::theme::SLIDERS.name);
    assert_ne!(loom_app::theme::GEAR.body, loom_app::theme::SLIDERS.body);

    fn flatten_keys(n: &serde_json::Value, out: &mut Vec<String>) {
        if let Some(k) = n.get("key").and_then(|v| v.as_str()) {
            out.push(k.to_owned());
        }
        if let Some(kids) = n.get("children").and_then(|v| v.as_array()) {
            for k in kids {
                flatten_keys(k, out);
            }
        }
    }

    fn find_node<'a>(n: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if n.get("key").and_then(|v| v.as_str()) == Some(key) {
            return Some(n);
        }
        n.get("children").and_then(|v| v.as_array())?.iter().find_map(|c| find_node(c, key))
    }

    for mode in [SidebarMode::Expanded, SidebarMode::Collapsed] {
        let mut rt = scene("sidebar-icons");
        rt.update(|s, _| s.set_sidebar_mode(mode));
        rt.frame(1.0 / 60.0);

        // 1. AX tree order: sidebar-toggle comes BEFORE sidebar-pane, toolbar, and main-pane.
        let ax = rt.accessibility_json();
        let mut keys = Vec::new();
        flatten_keys(&ax, &mut keys);
        let pos_toggle = keys.iter().position(|k| k == "sidebar-toggle").expect("sidebar-toggle in AX tree");
        let pos_sidebar = keys.iter().position(|k| k == "sidebar-pane").expect("sidebar-pane in AX tree");
        let pos_toolbar = keys.iter().position(|k| k == "toolbar").expect("toolbar in AX tree");
        assert!(pos_toggle < pos_sidebar && pos_toggle < pos_toolbar,
            "{mode:?}: sidebar-toggle (idx {pos_toggle}) must precede sidebar-pane ({pos_sidebar}) and toolbar ({pos_toolbar})");

        // 2. Project Settings toolbar tooltip carries macOS glyph shortcut `· ⌘;`.
        let els = rt.elements();
        let tip = |k: &str| els.iter().find(|e| e.key.as_deref() == Some(k)).and_then(|e| e.help.clone());
        assert_eq!(tip("settings-open").as_deref(), Some("Project Settings · ⌘;"));

        // 3. Collapsed action buttons preserve `.help()` tooltips with macOS glyph shortcuts.
        if mode == SidebarMode::Collapsed {
            assert_eq!(tip("sidebar-new").as_deref(), Some("New project · ⌘N"));
            assert_eq!(tip("sidebar-palette").as_deref(), Some("Quick jump · ⌘K"));
            assert_eq!(tip("sidebar-loom-settings").as_deref(), Some("Loom Settings · ⌘,"));
        }

        // 4. Project rows expose AXShowMenu (`context-menu` / `Action::ShowContextMenu`) and open project-menu.
        let first_slug = rt.state.projects[0].slug.clone();
        let row_key = format!("project:{first_slug}");
        let row_ax = find_node(&ax, &row_key).expect("project row in AX tree");
        let actions: Vec<&str> = row_ax.get("actions").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
        assert!(actions.contains(&"context-menu"), "{mode:?}: {row_key} must advertise context-menu (AXShowMenu), got {actions:?}");
        assert!(rt.accessibility_action(&row_key, rune::accesskit::Action::ShowContextMenu, None),
            "{mode:?}: ShowContextMenu action must dispatch on {row_key}");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.project_menu.as_ref().is_some_and(|(sl, _)| sl == &first_slug),
            "{mode:?}: ShowContextMenu on {row_key} must open project context menu");
    }
}
