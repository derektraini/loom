//! Driven headless UI tests for composer polish (#9): long-paste chips, Ctrl+S draft stash and
//! restore, and subsequence fuzzy matching in the command palette and `@` thread picker.

mod common;
use common::{click, has};
use loom_app::bridge::{Boot, initial_state};
use loom_app::state::UiState;
use loom_app::compose::Target;
use rune::{App, Env, Key, KeyEvent, Mods, Runtime};

#[cfg(test)]
fn boot_scene(name: &str) -> Runtime<UiState> {
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).expect("named scene").1;
    let mut rt = App::new(loom_app::spec())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s
        })
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

#[test]
fn long_paste_creates_removable_chip_and_stashes_with_ctrl_s() {
    let mut rt = boot_scene("conversation");
    let big = (1..=20).map(|i| format!("log line {i}")).collect::<Vec<_>>().join("\n");
    rt.update(move |s, _| {
        s.draft = rune::TextEdit::new("Look at these logs:");
        s.push_paste(Target::Coordinator, &big);
    });
    rt.frame(1.0 / 60.0);

    assert!(has(&rt, "conv-pastes"));
    assert!(has(&rt, "paste-chip:1"));
    assert!(has(&rt, "paste-chip:1:remove"));

    // Focus the coordinator composer and press Ctrl+S to stash both text and paste chip.
    click(&mut rt, "composer-input");
    rt.key(KeyEvent { key: Key::Text("s".into()), mods: Mods { ctrl: true, ..Mods::default() } });
    rt.frame(1.0 / 60.0);

    assert!(rt.state.draft.text.is_empty(), "draft cleared on stash");
    assert!(rt.state.draft_pastes.is_empty(), "paste chip stashed with draft");
    assert!(!has(&rt, "paste-chip:1"));
    assert!(has(&rt, "conv-stash-restore"), "restore control shows when empty and stashed");

    // Clicking Restore draft brings back both text and paste chip.
    click(&mut rt, "conv-stash-restore");
    assert_eq!(rt.state.draft.text, "Look at these logs:");
    assert_eq!(rt.state.draft_pastes.len(), 1);
    assert!(has(&rt, "paste-chip:1"));
    assert!(!has(&rt, "conv-stash-restore"));

    // Removing the paste chip drops it without clearing the typed draft.
    click(&mut rt, "paste-chip:1:remove");
    assert!(rt.state.draft_pastes.is_empty());
    assert_eq!(rt.state.draft.text, "Look at these logs:");
}

#[test]
fn command_palette_and_thread_mentions_support_subsequence_fuzzy_matching() {
    let mut rt = boot_scene("conversation");

    // Command palette: `lset` matches "Loom Settings" via subsequence fuzzy matching.
    rt.state.palette_open = true;
    rt.state.palette_query = rune::TextEdit::new("lset");
    let hits = loom_app::view::palette::matches(&rt.state);
    assert!(hits.iter().any(|i| i.title == "Loom Settings"), "expected Loom Settings in {hits:?}");

    // Thread mentions: `apb` matches "Add Apple Pay button to cart" via subsequence fuzzy matching.
    let threads = &rt.state.view().unwrap().threads;
    let ranked = loom_app::view::mention::rank("apb", threads);
    assert!(!ranked.is_empty(), "expected fuzzy match for 'apb'");
    assert!(threads[ranked[0]].title.contains("Apple Pay"), "got {:?}", threads[ranked[0]].title);

    // The app never draws a thread's id, so Quick jump finds a thread by it as the fallback.
    let id = threads.iter().find(|t| t.title.contains("Apple Pay")).unwrap().id.clone();
    rt.state.palette_query = rune::TextEdit::new(&id);
    let hits = loom_app::view::palette::matches(&rt.state);
    assert!(hits.first().is_some_and(|i| i.title.contains("Apple Pay")), "{id} finds its thread: {hits:?}");
}

#[cfg(test)]
fn boot_scene_at(name: &str, size: (f32, f32)) -> Runtime<UiState> {
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).expect("named scene").1;
    let mut rt = App::new(loom_app::spec())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s
        })
        .headless_runtime(size, Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

#[cfg(test)]
fn rect_of(rt: &Runtime<UiState>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key}"))
        .rect
}

#[cfg(test)]
fn first_text_rect_under(rt: &Runtime<UiState>, parent_key: &str) -> [f32; 4] {
    let p = rect_of(rt, parent_key);
    rt.elements()
        .into_iter()
        .find(|e| {
            e.text.as_deref().is_some_and(|t| !t.trim().is_empty())
                && e.rect[0] >= p[0] - 0.5
                && e.rect[1] >= p[1] - 0.5
                && e.rect[0] + e.rect[2] <= p[0] + p[2] + 0.5
                && e.rect[1] + e.rect[3] <= p[1] + p[3] + 0.5
        })
        .unwrap_or_else(|| panic!("no text element inside {parent_key} ({p:?})"))
        .rect
}

#[cfg(test)]
fn input_rect_inside(rt: &Runtime<UiState>, parent_key: &str) -> [f32; 4] {
    let p = rect_of(rt, parent_key);
    rt.elements()
        .into_iter()
        .find(|e| {
            e.key.as_deref() == Some("input")
                && e.rect[0] >= p[0] - 0.5
                && e.rect[1] >= p[1] - 0.5
                && e.rect[0] + e.rect[2] <= p[0] + p[2] + 0.5
                && e.rect[1] + e.rect[3] <= p[1] + p[3] + 0.5
        })
        .unwrap_or_else(|| panic!("no input inside {parent_key} ({p:?})"))
        .rect
}

fn assert_eq_pt(actual: f32, expected: f32, what: &str) {
    assert!((actual - expected).abs() <= 0.5, "{what}: expected {expected:.1}, got {actual:.1}");
}

fn assert_permission_and_queue_rails(pad: f32) {
    let rt = boot_scene_at("permission", (1280.0, 800.0));
    let tile = rect_of(&rt, "perm:req-1:tile");
    let detail = rect_of(&rt, "perm:req-1:detail");
    let allow = rect_of(&rt, "perm:req-1:allow");
    let note = rect_of(&rt, "perm:req-1:deny-note");
    assert_eq_pt(detail[0], tile[0], "perm detail aligns with tile");
    assert_eq_pt(allow[0], tile[0], "perm allow button aligns with tile");
    assert_eq_pt(note[0], tile[0], "perm deny-note aligns with tile");
    assert_eq_pt(note[0] + note[2], detail[0] + detail[2], "perm deny-note right aligns with detail");

    let rt = boot_scene_at("queue", (1280.0, 800.0));
    let coord = rect_of(&rt, "needs-coordinator");
    let expected_right = coord[0] + coord[2] - pad;
    for key in ["needs-coordinator-here", "needs-answer:t-0003:0", "needs-ready-toggle:t-0001", "needs-line:t-0002:age"] {
        let r = rect_of(&rt, key);
        assert_eq_pt(r[0] + r[2], expected_right, &format!("{key} right rail"));
    }
}

#[test]
fn shared_vertical_rails_hold_across_composers_cards_and_queue() {
    let pad = loom_app::theme::CARD_PAD;
    for size in [(1280.0, 800.0), (900.0, 600.0)] {
        let mut rt = boot_scene_at("image-composer", size);
        let big = (1..=20).map(|i| format!("log line {i}")).collect::<Vec<_>>().join("\n");
        rt.update(move |s, _| s.push_paste(Target::Coordinator, &big));
        rt.frame(1.0 / 60.0);
        let comp = rect_of(&rt, "composer");
        let target = rect_of(&rt, "composer-target");
        let tile = rect_of(&rt, "composer-tile:0");
        let paste = rect_of(&rt, "paste-chip:1");
        let input = input_rect_inside(&rt, "composer-input");
        let model_txt = first_text_rect_under(&rt, "composer-model");
        let send = rect_of(&rt, "composer-send");
        assert_eq_pt(target[0], comp[0], "composer-target flush with composer left");
        assert_eq_pt(tile[0], comp[0] + pad, "composer-tile:0 left rail");
        assert_eq_pt(paste[0], comp[0] + pad, "paste-chip:1 left rail");
        assert_eq_pt(input[0], comp[0] + pad, "composer input left rail");
        assert_eq_pt(model_txt[0], comp[0] + pad, "composer-model label left rail");
        assert_eq_pt(input[0] + input[2], comp[0] + comp[2] - pad, "composer input right rail");
        assert_eq_pt(send[0] + send[2], comp[0] + comp[2] - pad, "composer-send right rail");
    }
    let rt = boot_scene_at("image-thread", (1280.0, 800.0));
    let comp = rect_of(&rt, "thread-composer");
    let target = rect_of(&rt, "thread-composer-target");
    let tile = rect_of(&rt, "thread-composer-tile:0");
    let input = input_rect_inside(&rt, "thread-composer-input");
    let model_txt = first_text_rect_under(&rt, "thread-composer-model");
    let send = rect_of(&rt, "thread-composer-send");
    assert_eq_pt(target[0], comp[0], "thread-composer-target flush with thread-composer left");
    assert_eq_pt(tile[0], comp[0] + pad, "thread-composer-tile:0 left rail");
    assert_eq_pt(input[0], comp[0] + pad, "thread-composer input left rail");
    assert_eq_pt(model_txt[0], comp[0] + pad, "thread-composer-model label left rail");
    assert_eq_pt(input[0] + input[2], comp[0] + comp[2] - pad, "thread-composer input right rail");
    assert_eq_pt(send[0] + send[2], comp[0] + comp[2] - pad, "thread-composer-send right rail");
    assert_permission_and_queue_rails(pad);
}

#[test]
fn palette_typo_fallback_drop_word_note_and_frecency_in_tier_tiebreak() {
    use loom_app::view::palette::{Action, match_results};

    // 1. Single-word Tier 6 typo fallback shows quiet status note outside listbox.
    let mut rt = boot_scene_at("palette-fallback", (1280.0, 800.0));
    let res = match_results(&rt.state);
    assert!(
        res.note.as_deref() == Some("No exact match for “settkngs” · closest matches:"),
        "unexpected note: {:?}",
        res.note
    );
    assert!(
        res.items.iter().any(|i| i.title == "Loom Settings" || i.title == "Project Settings"),
        "typo fallback must surface Settings rows: {:?}",
        res.items.iter().map(|i| &i.title).collect::<Vec<_>>()
    );
    assert!(
        rt.elements().iter().any(|e| e.key.as_deref() == Some("palette-fallback-note")),
        "palette-fallback-note must mount in the UI"
    );

    // 2. Multi-word zero-result fallback drops trailing words one at a time.
    rt.update(|s, _| {
        s.palette_query = rune::TextEdit::new("Loom Settings nonexistent");
    });
    rt.frame(1.0 / 60.0);
    let drop_res = match_results(&rt.state);
    assert_eq!(
        drop_res.note.as_deref(),
        Some("No match for “Loom Settings nonexistent” · showing without “nonexistent”:")
    );
    assert_eq!(drop_res.items[0].title, "Loom Settings");

    // 3. Frecency tiebreak breaks ties within a tier without ever crossing a 5,000+ tier gap.
    rt.update(|s, _| {
        s.palette_query = rune::TextEdit::new("settings");
    });
    let before = match_results(&rt.state);
    let loom_idx = before.items.iter().position(|i| i.action == Action::OpenLoomSettings).unwrap();
    let proj_idx = before.items.iter().position(|i| i.action == Action::OpenSettings).unwrap();
    assert!(loom_idx < proj_idx, "shorter title Loom Settings leads Project Settings before frecency");

    // Boost Project Settings repeatedly (spaced > 30s) inside the same Tier 2 ("settings" word match).
    rt.update(|s, _| {
        let now = s.now();
        for k in 0..8 {
            s.frecency.record("cmd:open_settings", now - (10 - k) * 60);
        }
    });
    let after = match_results(&rt.state);
    let loom_after = after.items.iter().position(|i| i.action == Action::OpenLoomSettings).unwrap();
    let proj_after = after.items.iter().position(|i| i.action == Action::OpenSettings).unwrap();
    assert!(proj_after < loom_after, "frecency boost must promote Project Settings inside the same tier");

    // Tier safety: querying "loom" puts Loom Settings in Tier 1 (30_000 prefix), while Project
    // Settings is not even a prefix match — even with max frecency (+40), Tier 1 stays first.
    rt.update(|s, _| {
        s.palette_query = rune::TextEdit::new("loom");
    });
    let tier_check = match_results(&rt.state);
    assert_eq!(tier_check.items[0].action, Action::OpenLoomSettings, "frecency must never cross tier boundaries");

    // 4. Messages scene renders scope control, message rows, and never exposes raw thread ids.
    let msg_rt = boot_scene_at("palette-messages", (1280.0, 800.0));
    assert!(msg_rt.elements().iter().any(|e| e.key.as_deref() == Some("palette-scope")));
    assert!(msg_rt.elements().iter().any(|e| e.key.as_deref() == Some("palette-item:0")));
    let msg_text: String = msg_rt.elements().into_iter().filter_map(|e| e.text).collect::<Vec<_>>().join(" ");
    assert!(msg_text.contains("Add Apple Pay button behind flag"));
    assert!(!msg_text.contains("t-0001"), "message rows must never draw raw thread ids");
}

#[cfg(test)]
fn boot_scrollable_palette() -> Runtime<UiState> {
    let mut rt = boot_scene("conversation");
    let slug = rt.state.current.clone().expect("active project");
    let base_ts = rt.state.now();
    rt.update(move |s, tx| {
        if let Some(v) = s.views.get_mut(&slug)
            && let Some(template) = v.threads.first().cloned()
        {
            for i in 0..20 {
                let mut t = template.clone();
                t.id = format!("t-scroll-{i:02}");
                t.title = format!("Scrollable thread item {i:02}");
                t.updated = base_ts - i as i64;
                v.threads.push(t);
            }
        }
        s.open_palette(tx);
    });
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

fn assert_palette_item_visible(rt: &Runtime<UiState>, idx: usize, ctx: &str) {
    let vp = rect_of(rt, "palette-scroll");
    let item = rect_of(rt, &format!("palette-item:{idx}"));
    assert!(
        item[1] >= vp[1] - 0.5 && item[1] + item[3] <= vp[1] + vp[3] + 0.5,
        "{ctx}: palette-item:{idx} rect={item:?} clipped outside palette-scroll={vp:?}"
    );
}

fn press_palette_key(rt: &mut Runtime<UiState>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::default() });
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn command_palette_scrolls_nearest_edge_with_keyboard_selection() {
    let mut rt = boot_scrollable_palette();
    let n = loom_app::view::palette::matches(&rt.state).len();
    assert!(n >= 20, "expected >= 20 palette items to overflow viewport, got {n}");
    let vp = rect_of(&rt, "palette-scroll");
    let last_initial = rect_of(&rt, &format!("palette-item:{}", n - 1));
    assert!(last_initial[1] + last_initial[3] > vp[1] + vp[3] + 100.0, "last item must start off-screen below viewport");

    // 1. Nearest-edge: moving highlight within the visible viewport does NOT scroll the list.
    let item0_y_initial = rect_of(&rt, "palette-item:0")[1];
    assert_palette_item_visible(&rt, 0, "initial item 0");
    for expected in 1..=2 {
        press_palette_key(&mut rt, Key::Down);
        assert_eq!(rt.state.palette_sel, expected);
        assert!((rect_of(&rt, "palette-item:0")[1] - item0_y_initial).abs() < 0.5, "Down to item {expected} must not scroll while inside viewport");
    }

    // 2. Arrowing past the bottom edge scrolls the list so every selected row stays fully visible.
    for expected in 3..=14 {
        press_palette_key(&mut rt, Key::Down);
        assert_eq!(rt.state.palette_sel, expected);
        assert_palette_item_visible(&rt, expected, "arrow down past viewport");
    }
    assert!(rect_of(&rt, "palette-item:0")[1] < item0_y_initial - 100.0, "list must have scrolled down");

    // 3. Nearest-edge going Up: highlight moves inside viewport first, then scrolls back to top.
    let item14_y = rect_of(&rt, "palette-item:14")[1];
    press_palette_key(&mut rt, Key::Up);
    assert_eq!(rt.state.palette_sel, 13);
    assert!((rect_of(&rt, "palette-item:14")[1] - item14_y).abs() < 0.5, "Up to item 13 must not scroll while inside viewport");
    for expected in (0..13).rev() {
        press_palette_key(&mut rt, Key::Up);
        assert_eq!(rt.state.palette_sel, expected);
        assert_palette_item_visible(&rt, expected, "arrow up back to top");
    }
    assert!((rect_of(&rt, "palette-item:0")[1] - item0_y_initial).abs() < 0.5, "returning to item 0 must restore top scroll");

    // 4. Wrap-around: Up from 0 jumps to last item; Down from last wraps back to 0.
    press_palette_key(&mut rt, Key::Up);
    assert_eq!(rt.state.palette_sel, n - 1);
    assert_palette_item_visible(&rt, n - 1, "wrap Up to last item");
    press_palette_key(&mut rt, Key::Down);
    assert_eq!(rt.state.palette_sel, 0);
    assert_palette_item_visible(&rt, 0, "wrap Down to item 0");
}

#[test]
fn command_palette_wheel_scroll_filter_and_scope_reset_cleanly() {
    use loom_core::search::{SearchHit, SearchSource, SearchSpeaker};

    let mut rt = boot_scrollable_palette();
    let base_ts = rt.state.now();
    let vp = rect_of(&rt, "palette-scroll");
    let item0_y_initial = rect_of(&rt, "palette-item:0")[1];

    // Manual wheel scroll moves freely without fighting, and typing a filter resets scroll to 0.
    rt.wheel(vp[0] + vp[2] * 0.5, vp[1] + vp[3] * 0.5, -240.0);
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rect_of(&rt, "palette-item:0")[1] < item0_y_initial - 50.0, "manual wheel scroll must move list freely");
    rt.key(KeyEvent { key: Key::Text("Scrollable".into()), mods: Mods::default() });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.palette_sel, 0);
    assert_palette_item_visible(&rt, 0, "filter query resets scroll to top");

    // Messages scope: arrowing past the viewport scrolls hits into view; switching back resets scroll.
    press_palette_key(&mut rt, Key::Tab);
    assert_eq!(rt.state.palette_scope, loom_app::state::PaletteScope::Messages);
    rt.update(move |s, _| {
        s.palette_search.hits = (0..18)
            .map(|i| SearchHit {
                source: SearchSource::Coordinator,
                entry_n: i + 1,
                speaker: SearchSpeaker::Coordinator,
                ts: base_ts - i as i64 * 60,
                snippet: format!("Message search result {i:02} about scrollable quick jump"),
                tier: 2,
            })
            .collect();
        s.palette_search.scroll_reset = true;
        s.palette_sel = 0;
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    for expected in 1..=12 {
        press_palette_key(&mut rt, Key::Down);
        assert_eq!(rt.state.palette_sel, expected);
        assert_palette_item_visible(&rt, expected, "Messages scope arrow down");
    }
    press_palette_key(&mut rt, Key::Tab);
    assert_eq!(rt.state.palette_scope, loom_app::state::PaletteScope::All);
    assert_eq!(rt.state.palette_sel, 0);
    assert_palette_item_visible(&rt, 0, "scope switch back to All resets scroll to top");
}

fn press_proactive_shortcut(rt: &mut Runtime<UiState>) {
    rt.key(KeyEvent { key: Key::Command('i'), mods: Mods { cmd: true, shift: true, ..Mods::default() } });
    rt.frame(1.0 / 60.0);
}

#[test]
fn constellation_s2_cold_start_two_phase_cache_reopen_weave_park_discuss_and_zero_token_start() {
    use common::*;
    use loom_core::ideas::SynthMode;
    use serde_json::json;

    let rules = json!([
        {"when": {"role": "coordinator"}, "envelope": {"say": "Seeded.", "actions": [
            {"type": "remember", "title": "Tax rule", "kind": "decision", "content": "Always round half-even."},
            {"type": "update_plan", "markdown": "## Goal\n\nShip checkout cleanly.\n\n## To do\n\n- [ ] Add tax rounding tests\n"}
        ]}},
        {"when": {"role": "proactive_ideas"}, "envelope": {"ideas": [
            {"title": "Add tax rounding tests", "lens": "next_leap", "hook": "Cover half-even edge cases.", "why_now": "Builds on Tax rule decision and t-0001.", "prompt": "Add unit tests for half-even tax rounding.", "signal_ids": ["sig-dec-1"]},
            {"title": "Audit checkout retries", "lens": "friction_killer", "hook": "Harden idempotency keys.", "why_now": "Matches Tax rule decision.", "prompt": "Audit checkout retry idempotency.", "signal_ids": ["sig-dec-1"]},
            {"title": "Verify receipt formatting", "lens": "wild_card", "hook": "Snapshot HTML receipts.", "why_now": "Mentioned in recent chat.", "prompt": "Check receipt formatting.", "signal_ids": ["sig-dec-1"]}
        ]}},
        {"when": {"role": "thread"}, "script": [{"report": {"status": "done", "summary": "Done."}}]},
    ]);
    let f = Fake::new("constellation-s2", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);

    // Strictly manual: 0 proactive_ideas calls before clicking the toolbar Nexus trigger.
    assert!(has(&rt, loom_app::state::CONSTELLATION_TRIGGER));
    let role_count = |role: &str| f.calls().iter().filter(|c| c["env"]["LOOM_ROLE"] == role).count();
    assert_eq!(role_count("proactive_ideas"), 0);

    // 0-thread brand-new project opens ColdStart starter sparks immediately at 0 LLM tokens, with Fresh set refresh visible.
    click(&mut rt, loom_app::state::CONSTELLATION_TRIGGER);
    pump_until(&mut rt, 5.0, "ColdStart starters rendered", |rt| has(rt, "constellation-cold-start") && has(rt, "constellation-starter:starter-arch") && has(rt, "constellation-refresh"));
    assert_eq!(role_count("proactive_ideas"), 0, "ColdStart must cost 0 LLM tokens");

    // Pick a starter spark: invalidates ColdStart cache, closes sheet, and pre-fills composer without sending.
    click(&mut rt, "constellation-starter:starter-arch");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, loom_app::state::CONSTELLATION_SHEET));
    assert!(rt.state.draft.text.contains("Map the repository architecture"), "draft: {}", rt.state.draft.text);

    // Seed project memory + plan via Coordinator so local ProjectSignals exist.
    rt.update(|s, _| { s.draft = rune::TextEdit::new("seed"); s.submit(loom_core::hub::SendMode::Steer); });
    pump_until(&mut rt, 15.0, "seeded memory & plan", |rt| rt.state.view().is_some_and(|v| v.plan.contains("Ship checkout cleanly.")));
    let coord_before = role_count("coordinator");

    // Reopen Constellation naturally via Cmd+Shift+I (no manual phase reset!) -> triggers 1 Effort::Medium synthesis.
    press_proactive_shortcut(&mut rt);
    pump_until(&mut rt, 15.0, "Constellation Ready rendered", |rt| has(rt, loom_app::state::CONSTELLATION_SHEET) && has(rt, "constellation-idea:idea-1") && has(rt, "constellation-sig:sig-dec-1"));
    assert_eq!(role_count("proactive_ideas"), 1);

    // Close via Esc -> returns focus to constellation-trigger; reopen via Cmd+Shift+I -> 0-token cache reopen.
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, loom_app::state::CONSTELLATION_SHEET));
    assert_eq!(common::a11y::focused(&rt).as_deref(), Some(loom_app::state::CONSTELLATION_TRIGGER));
    press_proactive_shortcut(&mut rt);
    assert!(has(&rt, loom_app::state::CONSTELLATION_SHEET) && has(&rt, "constellation-idea:idea-2"));
    assert_eq!(role_count("proactive_ideas"), 1, "reopen must cost 0 tokens");

    verify_constellation_s2_actions(&mut rt, &f, coord_before);
    let _ = SynthMode::Default;
}

#[cfg(test)]
fn verify_constellation_s2_actions(rt: &mut Runtime<UiState>, f: &common::Fake, coord_before: usize) {
    use common::*;
    let role_count = |role: &str| f.calls().iter().filter(|c| c["env"]["LOOM_ROLE"] == role).count();
    rt.key(KeyEvent { key: Key::Text("p".into()), mods: Mods::default() });
    pump_until(rt, 5.0, "parked in plan", |rt| rt.state.view().is_some_and(|v| v.plan.contains("Add tax rounding tests")));

    rt.key(KeyEvent { key: Key::Down, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent { key: Key::Text("d".into()), mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(rt, loom_app::state::CONSTELLATION_SHEET));
    assert!(rt.state.draft.text.contains("Audit checkout retries"), "draft: {}", rt.state.draft.text);
    assert_eq!(role_count("coordinator"), coord_before, "Discuss must not auto-send");

    press_proactive_shortcut(rt);
    assert!(has(rt, "constellation-start"));
    click(rt, "constellation-start");
    pump_until(rt, 15.0, "thread created from Constellation", |rt| rt.state.view().is_some_and(|v| !v.threads.is_empty()));
    assert_eq!(role_count("coordinator"), coord_before, "Start thread must cost 0 Coordinator tokens");
    assert_eq!(role_count("proactive_ideas"), 1);

    let tid = rt.state.view().unwrap().threads[0].id.clone();
    rt.update(move |s, _| { s.open_thread = Some(tid); });
    rt.frame(1.0 / 60.0);
    assert!(has(rt, loom_app::state::CONSTELLATION_TRIGGER), "toolbar Nexus pill must be available in Thread view too");
    press_proactive_shortcut(rt);
    assert!(has(rt, loom_app::state::CONSTELLATION_SHEET), "Cmd+Shift+I must open Constellation from Thread view");
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(rt, loom_app::state::CONSTELLATION_SHEET));
}

fn assert_no_spinners(rt: &Runtime<UiState>, label: &str) {
    for el in rt.elements() {
        if let Some(k) = el.key.as_deref() {
            assert!(!k.contains("spinner") && !k.contains("loading-ring"), "unexpected spinner key {k} in {label}");
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct ViewportCase { width: f32, dark: bool, reduced_motion: bool }

#[cfg(test)]
fn verify_constellation_viewport(case: ViewportCase) {
    use loom_app::state::{ConstellationPhase, WeavePick};
    let (width, dark) = (case.width, case.dark);
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "constellation").expect("constellation scene").1;
    let mut rt = App::new(loom_app::spec())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s.motion.force_reduced = case.reduced_motion;
            s.sidebar.toggle();
            s.queue.overlay = false;
            s
        })
        .headless_runtime((width, 800.0), Env::new(dark, 2.0));
    rt.frame(0.0);
    for _ in 0..8 { rt.frame(1.0 / 60.0); }

    assert!(has(&rt, loom_app::state::CONSTELLATION_SHEET));
    assert_no_spinners(&rt, "constellation-ready");

    let narrow = (width - 32.0).clamp(320.0, 860.0) < loom_app::view::constellation::NARROW_BREAKPOINT;
    if narrow {
        assert!(has(&rt, "constellation-narrow-stack"), "narrow viewport {width} must use linear lineage stack");
        assert!(!has(&rt, "constellation-canvas"), "narrow viewport {width} must hide 3-column Bezier canvas");
    } else {
        assert!(has(&rt, "constellation-canvas") && has(&rt, "constellation-filaments"), "desktop/compact viewport {width} must render 3-column Bezier canvas");
    }

    // A11y cleanliness: zero unnamed controls, zero duplicate names, zero structural errors.
    let controls = common::a11y::snapshot(&rt);
    assert_eq!(common::a11y::unnamed(&controls), Vec::<String>::new(), "unnamed controls (width={width}, dark={dark})");
    assert_eq!(common::a11y::clashes(&controls), Vec::<String>::new(), "duplicate control names (width={width}, dark={dark})");
    assert_eq!(common::a11y::structure(&rt.accessibility_json()), Vec::<String>::new(), "a11y structure errors (width={width}, dark={dark})");

    // V2 Anchored Quiet Inspector invariant: advisory routing hint renders and switching strands produces 0 px Y-jump!
    assert!(has(&rt, "constellation-routing-hint") && common::text_under(&rt, "constellation-routing-hint").contains("ui-frontend"));
    let (idea1_before, idea2_before, sig1_before) = (rect_of(&rt, "constellation-idea:idea-1"), rect_of(&rt, "constellation-idea:idea-2"), rect_of(&rt, "constellation-sig:sig-dec-1"));
    rt.key(KeyEvent { key: Key::Down, mods: Mods::default() });
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    let hint_after = common::text_under(&rt, "constellation-routing-hint");
    assert!(hint_after.contains("multi-file-core") || hint_after.contains("ui-frontend"), "idea-2 calibration hint: {hint_after}");
    assert_eq!(rect_of(&rt, "constellation-idea:idea-1"), idea1_before, "V2 strand 1 must not jump (width={width}, dark={dark})");
    assert_eq!(rect_of(&rt, "constellation-idea:idea-2"), idea2_before, "V2 strand 2 must not jump (width={width}, dark={dark})");
    assert_eq!(rect_of(&rt, "constellation-sig:sig-dec-1"), sig1_before, "V2 signal 1 must not jump (width={width}, dark={dark})");

    // Collapsible prompt preview toggles inside the dock cleanly.
    assert!(!has(&rt, "constellation-prompt-preview"));
    click(&mut rt, "constellation-toggle-prompt");
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    assert!(has(&rt, "constellation-prompt-preview"));

    // Keys 1 and 2 pick 2 signals -> 1st Esc clears weave pick WITHOUT closing; 2nd Esc closes with focus return!
    rt.key(KeyEvent { key: Key::Text("1".into()), mods: Mods::default() });
    rt.key(KeyEvent { key: Key::Text("2".into()), mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(matches!(
        &rt.state.view().unwrap().constellation.phase,
        Some(ConstellationPhase::Ready { weave_pick: WeavePick::Two(_, _), .. })
    ));
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, loom_app::state::CONSTELLATION_SHEET), "1st Esc must clear weave pick before closing");
    assert!(matches!(
        &rt.state.view().unwrap().constellation.phase,
        Some(ConstellationPhase::Ready { weave_pick: WeavePick::Empty, .. })
    ));
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, loom_app::state::CONSTELLATION_SHEET), "2nd Esc must close Constellation");
    assert_eq!(common::a11y::focused(&rt).as_deref(), Some(loom_app::state::CONSTELLATION_TRIGGER), "Esc must restore focus to trigger");
}

#[test]
fn constellation_s3_v2_anchored_zero_jump_narrow_fallback_dark_light_and_reduce_motion() {
    for dark in [true, false] {
        for width in [480.0_f32, 760.0_f32, 1280.0_f32] {
            verify_constellation_viewport(ViewportCase { width, dark, reduced_motion: false });
        }
    }
    // Verify Reduce Motion parity.
    verify_constellation_viewport(ViewportCase { width: 1280.0, dark: true, reduced_motion: true });
}

#[test]
fn constellation_dismiss_undo_toast_restores_strand_and_persists() {
    use common::*;
    use serde_json::json;

    let rules = json!([
        {"when": {"role": "coordinator"}, "envelope": {"say": "Seeded.", "actions": [
            {"type": "remember", "title": "Shortcut rule", "kind": "decision", "content": "Keep shortcuts instant."}
        ]}},
        {"when": {"role": "proactive_ideas"}, "envelope": {"ideas": [
            {"title": "Add keyboard shortcut cheatsheet", "lens": "unfinished", "hook": "Show shortcuts.", "why_now": "Open step.", "prompt": "Add cheatsheet.", "signal_ids": ["sig-dec-1"]}
        ]}},
    ]);
    let f = Fake::new("constellation-dismiss-undo-ui", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);

    // Seed 1 decision so local signal exists and synthesis runs.
    rt.update(|s, _| { s.draft = rune::TextEdit::new("seed"); s.submit(loom_core::hub::SendMode::Steer); });
    pump_until(&mut rt, 15.0, "seeded", |rt| rt.state.view().is_some_and(|v| v.conv.len() >= 2));

    // Open Constellation and receive 1 strand.
    click(&mut rt, loom_app::state::CONSTELLATION_TRIGGER);
    pump_until(&mut rt, 15.0, "strand rendered", |rt| has(rt, loom_app::state::CONSTELLATION_SHEET) && has(rt, "constellation-dismiss"));

    // Dismiss the strand: closes sheet, shows Undo toast, and persists to ideas_dismissed.json.
    click(&mut rt, "constellation-dismiss");
    pump_until(&mut rt, 5.0, "dismiss toast shown", |rt| !has(rt, loom_app::state::CONSTELLATION_SHEET) && has(rt, "undo"));
    let store = loom_core::store::Store::new(f.home.clone());
    pump_until(&mut rt, 5.0, "dismiss persisted", |_| !store.ideas_dismissed("demo").is_empty());
    assert_eq!(store.ideas_dismissed("demo"), vec!["Add keyboard shortcut cheatsheet".to_owned()]);

    // Click Undo on the toast: restores the strand, reopens the sheet, and removes persisted dismissal.
    click(&mut rt, "undo");
    pump_until(&mut rt, 5.0, "strand restored", |rt| has(rt, loom_app::state::CONSTELLATION_SHEET) && has(rt, "constellation-dismiss") && store.ideas_dismissed("demo").is_empty());
}

#[test]
fn constellation_modal_isolates_clicks_from_underlying_links() {
    use loom_core::model::{ConvBody, ConvEntry};
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "constellation").expect("constellation scene").1;
    let mut rt = App::new(loom_app::spec())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            let slug = s.current.clone().unwrap();
            let v = s.views.entry(slug).or_default();
            let tid = v.threads[0].id.clone();
            let dense = std::iter::repeat_n(format!("@{tid}"), 80).collect::<Vec<_>>().join(" ");
            v.conv = vec![ConvEntry {
                n: 1,
                ts: 1,
                body: ConvBody::Coordinator { text: dense, turn: 1, event: "reply".into(), ui: Vec::new() },
            }];
            s
        })
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..8 { rt.frame(1.0 / 60.0); }

    let sheet = rect_of(&rt, loom_app::state::CONSTELLATION_SHEET);
    let px = sheet[0] + 12.0;
    let py = sheet[1] + sheet[3] * 0.5;
    rt.pointer_move(px, py);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(px, py);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(px, py);
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    assert!(rt.state.open_thread.is_none(), "clicking inside Constellation must not click through to underlying thread links");
    assert!(rt.state.constellation_open(), "clicking inside Constellation must keep sheet open");
}

#[test]
fn constellation_empty_or_deduped_weave_and_remix_clears_in_flight_keeps_ready_and_toasts() {
    use loom_app::state::{ConstellationPhase, WeavePick};
    use loom_core::hub::UiEvent;
    use loom_core::ideas::SynthMode;

    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "constellation").expect("constellation scene").1;
    let mut rt = App::new(loom_app::spec())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s
        })
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..4 { rt.frame(1.0 / 60.0); }

    // Simulate a 0-thread project that reached Ready via Memory/Plan signals.
    let slug = rt.state.current.clone().unwrap();
    rt.update(|s, _| { if let Some(v) = s.view_mut() { v.threads.clear(); } });
    let orig_ideas = match &rt.state.view().unwrap().constellation.phase {
        Some(ConstellationPhase::Ready { ideas, .. }) => ideas.len(),
        other => panic!("expected Ready phase, got {other:?}"),
    };
    let sparks = loom_core::ideas::starter_sparks("Demo", "", true);

    // Pick 2 signals and trigger WeaveCrossover -> empty/deduped reply WITH starters attached must stay Ready (never jump to ColdStart!).
    rt.key(KeyEvent { key: Key::Text("1".into()), mods: Mods::default() });
    rt.key(KeyEvent { key: Key::Text("2".into()), mods: Mods::default() });
    rt.key(KeyEvent { key: Key::Text("w".into()), mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.view().unwrap().constellation.is_pending(), "Weave should enter in_flight");

    let (sl, sp_w) = (slug.clone(), sparks.clone());
    rt.update(move |s, _| {
        s.apply(UiEvent::ProactiveIdeas { slug: sl, mode: SynthMode::WeaveCrossover(["sig-dec-1".into(), "sig-fri-1".into()]), pending: false, signals: Vec::new(), ideas: Some(Vec::new()), starters: sp_w, error: None });
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.view().unwrap().constellation.is_pending(), "empty weave reply must clear in_flight");
    assert!(matches!(&rt.state.view().unwrap().constellation.phase, Some(ConstellationPhase::Ready { ideas, weave_pick: WeavePick::Empty, in_flight: None, .. }) if ideas.len() == orig_ideas));
    assert!(rt.state.toasts.iter().any(|t| t.text.contains("No new crossover strand")), "missing empty-weave toast");

    // Same for RemixIdea returning empty WITH starters attached: clears in_flight, keeps Ready, and toasts.
    rt.key(KeyEvent { key: Key::Text("r".into()), mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.view().unwrap().constellation.is_pending(), "Remix should enter in_flight");
    rt.update(move |s, _| {
        s.apply(UiEvent::ProactiveIdeas { slug, mode: SynthMode::RemixIdea("Bring Quiet Core".into()), pending: false, signals: Vec::new(), ideas: Some(Vec::new()), starters: sparks, error: None });
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.view().unwrap().constellation.is_pending(), "empty remix reply must clear in_flight");
    assert!(matches!(&rt.state.view().unwrap().constellation.phase, Some(ConstellationPhase::Ready { ideas, in_flight: None, .. }) if ideas.len() == orig_ideas));
    assert!(rt.state.toasts.iter().any(|t| t.text.contains("No new remix angle")), "missing empty-remix toast");

    // Also verify cached ColdStart auto-invalidates when project history arrives even without picking a starter.
    rt.update(|s, _| {
        let slug = s.current.clone().unwrap();
        let v = s.views.entry(slug).or_default();
        v.constellation.open = false;
        v.constellation.phase = Some(ConstellationPhase::ColdStart { starters: loom_core::ideas::starter_sparks("Demo", "", true) });
        s.toggle_constellation();
    });
    assert!(matches!(&rt.state.view().unwrap().constellation.phase, Some(ConstellationPhase::Synthesizing { .. })), "ColdStart must auto-invalidate once project has history");
}

#[cfg(test)]
fn verify_nexus_pill_scene(scene_name: &str, expected_text: &str, case: ViewportCase) {
    use loom_app::state::CONSTELLATION_TRIGGER;
    let (dark, reduced) = (case.dark, case.reduced_motion);
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == scene_name).expect(scene_name).1;
    let mut rt = App::new(loom_app::spec())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s.motion.force_reduced = reduced;
            s
        })
        .headless_runtime((case.width, 800.0), Env::new(dark, 2.0));
    rt.frame(0.0);
    for _ in 0..4 { rt.frame(1.0 / 60.0); }

    assert!(has(&rt, CONSTELLATION_TRIGGER), "{scene_name} (dark={dark}, reduced={reduced}) missing trigger");
    assert!(!has(&rt, "composer-proactive-ideas"), "old Coordinator eyebrow trigger must be removed");
    assert_no_spinners(&rt, scene_name);
    let pill_text = common::text_under(&rt, CONSTELLATION_TRIGGER);
    assert!(pill_text.contains(expected_text), "{scene_name}: expected {expected_text:?} in {pill_text:?}");
    let r = rect_of(&rt, CONSTELLATION_TRIGGER);
    assert!((r[3] - 24.0).abs() <= 0.5, "{scene_name} trigger height must be 24pt, got {}", r[3]);

    if scene_name == "constellation-bg-weaving" {
        assert!(has(&rt, "constellation-trigger-dot"));
        if reduced {
            assert_eq!(loom_app::scope::clock(&rt.state), None, "Reduce Motion must keep dot static");
            assert!(!loom_app::scope::animating(&rt.state), "Reduce Motion must not animate");
        } else {
            assert!(loom_app::scope::animating(&rt.state), "Weaving pill must tick live dot when motion enabled");
        }
    }

    let controls = common::a11y::snapshot(&rt);
    assert_eq!(common::a11y::unnamed(&controls), Vec::<String>::new(), "unnamed controls in {scene_name} (dark={dark})");
    assert_eq!(common::a11y::clashes(&controls), Vec::<String>::new(), "duplicate control names in {scene_name} (dark={dark})");
    assert_eq!(common::a11y::structure(&rt.accessibility_json()), Vec::<String>::new(), "a11y structure in {scene_name} (dark={dark})");
}

#[test]
fn constellation_toolbar_nexus_pill_all_4_states_dark_light_and_reduce_motion() {
    use loom_app::state::{CONSTELLATION_TRIGGER, ConstellationPhase};
    for (scene_name, expected_text) in [
        ("constellation-bg-weaving", "Weaving…"),
        ("constellation-bg-arrived", "Crossover ready"),
        ("constellation-bg-error", "Synthesis failed"),
    ] {
        for dark in [true, false] {
            for reduced_motion in [false, true] {
                verify_nexus_pill_scene(scene_name, expected_text, ViewportCase { width: 1280.0, dark, reduced_motion });
            }
        }
    }

    for scene_name in ["conversation", "thread-quiet"] {
        let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == scene_name).expect(scene_name).1;
        let mut rt = App::new(loom_app::spec())
            .init(move || { let mut s = initial_state(Boot { home: None, providers: None, hub: false }); f(&mut s); s })
            .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
        rt.frame(0.0);
        for _ in 0..4 { rt.frame(1.0 / 60.0); }
        assert!(has(&rt, CONSTELLATION_TRIGGER) && !has(&rt, "constellation-cached-count"));
        rt.update(|s, _| {
            let slug = s.current.clone().unwrap();
            s.views.entry(slug).or_default().constellation.phase = Some(ConstellationPhase::ColdStart {
                starters: loom_core::ideas::starter_sparks("Checkout", "Keep checkout fast", true),
            });
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(common::text_under(&rt, "constellation-cached-count").trim(), "3");
    }
}

#[cfg(test)]
fn verify_toolbar_zero_cls(base_scene: &str, w: f32, h: f32) {
    use loom_app::state::{
        CONSTELLATION_TRIGGER, ConstellationArrival, ConstellationArrivalKind, ConstellationPhase, WeavePick,
    };
    use loom_core::ideas::SynthMode;

    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == base_scene).expect(base_scene).1;
    let mut rt = App::new(loom_app::spec())
        .init(move || { let mut s = initial_state(Boot { home: None, providers: None, hub: false }); f(&mut s); s })
        .headless_runtime((w, h), Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..4 { rt.frame(1.0 / 60.0); }

    let (term_base, gear_base) = (rect_of(&rt, "terminal-toggle"), rect_of(&rt, "settings-open"));
    let needs_base = has(&rt, "needs-toggle").then(|| rect_of(&rt, "needs-toggle"));
    type PillMutator = fn(&mut loom_app::state::ConstellationState);
    let cases: [(&str, PillMutator); 4] = [
        ("cached", |st| { st.unseen_arrival = None; st.phase = Some(ConstellationPhase::ColdStart { starters: loom_core::ideas::starter_sparks("Checkout", "Keep checkout fast", true) }); }),
        ("weaving", |st| { st.unseen_arrival = None; st.phase = Some(ConstellationPhase::Synthesizing { signals: Vec::new(), mode: SynthMode::WeaveCrossover(["a".into(), "b".into()]) }); }),
        ("arrived", |st| {
            st.phase = Some(ConstellationPhase::Ready { signals: Vec::new(), ideas: Vec::new(), focus_idea_id: "woven-1".into(), weave_pick: WeavePick::Empty, prompt_expanded: false, in_flight: None });
            st.unseen_arrival = Some(ConstellationArrival { kind: ConstellationArrivalKind::Woven, idea_id: "woven-1".into(), title: "Crossover strand".into() });
        }),
        ("error", |st| { st.unseen_arrival = None; st.phase = Some(ConstellationPhase::Error { signals: Vec::new(), message: "Timed out".into(), retry: SynthMode::Default }); }),
    ];

    for (label, mutate) in cases {
        rt.update(move |s, _| { let slug = s.current.clone().unwrap(); let st = &mut s.views.entry(slug).or_default().constellation; st.open = false; mutate(st); });
        for _ in 0..3 { rt.frame(1.0 / 60.0); }
        let (trig, term, gear) = (rect_of(&rt, CONSTELLATION_TRIGGER), rect_of(&rt, "terminal-toggle"), rect_of(&rt, "settings-open"));
        assert_eq!(term, term_base, "0px CLS violated on terminal-toggle ({base_scene} {w}x{h} state={label})");
        assert_eq!(gear, gear_base, "0px CLS violated on settings-open ({base_scene} {w}x{h} state={label})");
        if let Some(nb) = needs_base { assert_eq!(rect_of(&rt, "needs-toggle"), nb, "0px CLS violated on needs-toggle ({base_scene} {w}x{h} state={label})"); }
        assert!(trig[0] + trig[2] <= term[0] + 0.5 && (trig[3] - 24.0).abs() <= 0.5, "trigger geometry ({base_scene} {w}x{h} state={label}): {trig:?}");
        if has(&rt, "toolbar-path") { let path = rect_of(&rt, "toolbar-path"); assert!(path[0] + path[2] <= trig[0] + 0.5, "toolbar-path overlap ({base_scene} {w}x{h} state={label})"); }
    }
}

#[test]
fn constellation_toolbar_nexus_pill_zero_cls_at_1280x800_and_900x560() {
    for (w, h) in [(1280.0_f32, 800.0_f32), (900.0_f32, 560.0_f32)] {
        for base_scene in ["conversation", "thread-quiet"] {
            verify_toolbar_zero_cls(base_scene, w, h);
        }
    }
}

#[test]
fn constellation_bg_completion_no_toast_thread_jump_back_and_error_retry() {
    use loom_app::state::{CONSTELLATION_SHEET, CONSTELLATION_TRIGGER, ConstellationArrivalKind, ConstellationPhase};
    use loom_core::hub::UiEvent;
    use loom_core::ideas::{IdeaLens, ProactiveIdea, SynthMode};

    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "constellation").expect("constellation scene").1;
    let mut rt = App::new(loom_app::spec())
        .init(move || { let mut s = initial_state(Boot { home: None, providers: None, hub: false }); f(&mut s); s })
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..4 { rt.frame(1.0 / 60.0); }

    let slug = rt.state.current.clone().unwrap();
    let tid = rt.state.view().unwrap().threads[0].id.clone();

    rt.key(KeyEvent { key: Key::Text("1".into()), mods: Mods::default() });
    rt.key(KeyEvent { key: Key::Text("2".into()), mods: Mods::default() });
    rt.key(KeyEvent { key: Key::Text("w".into()), mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    rt.update(move |s, _| { s.close_constellation(); s.open_thread = Some(tid); s.toasts.clear(); });
    for _ in 0..3 { rt.frame(1.0 / 60.0); }
    assert!(common::text_under(&rt, CONSTELLATION_TRIGGER).contains("Weaving…"));

    let woven = ProactiveIdea {
        id: "new-woven".into(), title: "Unify Review and Quiet Core strips".into(), lens: IdeaLens::WildCard,
        source: "Wild Card".into(), hook: "One 4-slot grammar everywhere.".into(), why_now: "Combines both signals.".into(),
        prompt: "Unify Review strip with Quiet Core.".into(), signal_ids: vec!["sig-dec-1".into(), "sig-fri-1".into()], is_woven: true,
    };
    let sl = slug.clone();
    rt.update(move |s, _| {
        s.apply(UiEvent::ProactiveIdeas { slug: sl, mode: SynthMode::WeaveCrossover(["sig-dec-1".into(), "sig-fri-1".into()]), pending: false, signals: Vec::new(), ideas: Some(vec![woven]), starters: Vec::new(), error: None });
    });
    for _ in 0..3 { rt.frame(1.0 / 60.0); }

    assert!(rt.state.toasts.is_empty(), "No generic completion toast may fire while closed");
    let arrival = rt.state.view().unwrap().constellation.unseen_arrival.clone().expect("unseen_arrival must be set");
    assert_eq!(arrival.kind, ConstellationArrivalKind::Woven);
    assert!(common::text_under(&rt, CONSTELLATION_TRIGGER).contains("Crossover ready"));

    click(&mut rt, CONSTELLATION_TRIGGER);
    for _ in 0..3 { rt.frame(1.0 / 60.0); }
    assert!(has(&rt, CONSTELLATION_SHEET) && rt.state.view().unwrap().constellation.unseen_arrival.is_none());
    assert_eq!(rt.state.view().unwrap().constellation.active_idea().map(|i| i.id.as_str()), Some(arrival.idea_id.as_str()));

    rt.update(|s, _| { s.close_constellation(); s.toasts.clear(); });
    rt.update(move |s, _| {
        s.apply(UiEvent::ProactiveIdeas { slug, mode: SynthMode::Default, pending: false, signals: Vec::new(), ideas: None, starters: Vec::new(), error: Some("Upstream 503".into()) });
    });
    for _ in 0..3 { rt.frame(1.0 / 60.0); }
    assert!(rt.state.toasts.is_empty() && common::text_under(&rt, CONSTELLATION_TRIGGER).contains("Synthesis failed"));
    click(&mut rt, CONSTELLATION_TRIGGER);
    for _ in 0..3 { rt.frame(1.0 / 60.0); }
    assert!(has(&rt, "constellation-error") && has(&rt, "constellation-retry"));
    assert!(matches!(&rt.state.view().unwrap().constellation.phase, Some(ConstellationPhase::Error { signals, .. }) if !signals.is_empty()));
}

#[test]
fn audit_fix_5_coordinator_escaping_land_card_memory_and_ax_cap() {
    use common::*;
    use loom_core::model::{ConvBody, ConvEntry};
    use loom_core::pr::{PrState, PullRequest};
    use loom_core::remote::RemoteOpRecord;

    let mut rt = boot_scene_at("conversation", (1280.0, 800.0));
    let slug = rt.state.current.clone().unwrap();
    let k = loom_app::theme::kit(true);
    rt.update(move |s, _| {
        let v = s.views.get_mut(&slug).unwrap();
        if let Some(t) = v.threads.first_mut() {
            t.title = "Implement Toolbar Nexus (Option A)".into();
            t.state = loom_core::model::ThreadState::Resolved { at: Some(9_000), why: "Merged PR #406 on GitHub".into() };
            t.git.landed = true;
            t.pr = Some(PullRequest {
                comments: Vec::new(),
                number: 406, url: "https://github.example.com/p/406".into(), state: PrState::Merged,
                review: None, head: None, checked: 0, mergeable: None, base_ref: None, head_ref: None,
                failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0,
            });
        }
        let op: RemoteOpRecord = serde_json::from_value(serde_json::json!({
            "id": "op-land-406", "op": "land", "repo": "loom", "base": "main",
            "branch": "loom/t-0001", "head": "2064519deadbeef", "thread": "t-0001",
            "thread_title": "Implement Toolbar Nexus (Option A)", "status": "stale",
            "result": "Merged PR #406 on GitHub.",
            "pr": { "number": 406, "url": "https://github.example.com/p/406", "state": "open" },
            "previewed_at": 9000
        })).unwrap();
        v.remote_ops.push(op);
        let n = v.conv.iter().map(|e| e.n).max().unwrap_or(0) + 1;
        v.conv.push(ConvEntry { n, ts: 9_000, body: ConvBody::Coordinator { text: "Shipped @t-0001 cleanly.".into(), turn: 9, event: "thread_reports".into(), ui: Vec::new() } });
        v.conv.push(ConvEntry { n: n + 1, ts: 9_001, body: ConvBody::RemoteOp { op_id: "op-land-406".into(), text: "Land".into() } });
        v.conv.push(ConvEntry { n: n + 2, ts: 9_002, body: ConvBody::System { text: "Memory was tidied (2 changes across 1 file). Undo it in Settings > Memory.".into(), interrupted: None, memory_diff: None } });
        v.conv.push(ConvEntry { n: n + 3, ts: 9_003, body: ConvBody::ThreadCard { text: "Long prompt thread".into(), thread: "t-0002".into(), asked: "word ".repeat(650) } });
    });
    for _ in 0..8 { rt.frame(1.0 / 60.0); }

    let all_text: String = rt.elements().into_iter().filter_map(|e| e.text).collect::<Vec<_>>().join(" ");
    assert!(all_text.contains("Implement Toolbar Nexus (Option A)") && !all_text.contains("\\(Option A\\)"));
    assert!(all_text.contains("Project Settings › General › Memory"));
    let op_n = rt.state.view().unwrap().conv.iter().find(|e| matches!(&e.body, ConvBody::RemoteOp { op_id, .. } if op_id == "op-land-406")).unwrap().n;
    let pills = text_under(&rt, &format!("remote-op:{op_n}:pills"));
    assert!(pills.contains("PR #406 merged") && !pills.contains("PR #406 open") && !pills.contains("Irreversible"), "{pills}");
    let receipt = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(&format!("remote-op:{op_n}:receipt"))).unwrap();
    assert_eq!((receipt.text.as_deref(), receipt.text_color), (Some("Merged PR #406 on GitHub."), Some(k.c.success.icon)));
    let asked = rt.elements().into_iter().rev().find(|e| e.key.as_deref() == Some("thread-card:t-0002:asked")).unwrap();
    assert!(asked.text.as_deref().unwrap_or("").chars().count() <= 245 && asked.text_cut);
}

#[test]
fn audit_fix_5_composer_popovers_and_context_model_name() {
    use common::*;
    use loom_core::model::UsageRow;

    let mut rt = boot_scene_at("conversation", (1280.0, 800.0));
    let slug = rt.state.current.clone().unwrap();
    rt.update(move |s, _| {
        if let Some(p) = s.projects.iter_mut().find(|p| p.slug == slug) { p.autopilot = Some(true); }
        s.views.get_mut(&slug).unwrap().usage.push(UsageRow {
            ts: 9_010, scope: "thread".into(), thread: Some("t-0001".into()),
            provider: "pi".into(), model: "gemini-4-argon".into(),
            input: 10_000, output: 1_200, cache_read: 80_000, cache_write: 5_000,
            cost_usd: Some(0.12), effort: Some("medium".into()), duration_ms: Some(1_000),
            routed_by: None, context_tokens: Some(95_000), context_window: Some(1_000_000), phase: None,
        });
    });
    for _ in 0..4 { rt.frame(1.0 / 60.0); }

    let input_rect = rect_of(&rt, "composer-input");
    for (trigger, popover) in [("composer-model", "model-deck-popover"), ("composer-effort", "effort-deck-popover"), ("composer-advisor", "advisor-popover"), ("composer-autopilot", "autopilot-popover")] {
        click(&mut rt, trigger);
        for _ in 0..4 { rt.frame(1.0 / 60.0); }
        let pop = rect_of(&rt, popover);
        assert!(pop[1] + pop[3] <= input_rect[1] + 0.5, "F08 {popover} overlaps composer-input");
        if popover == "advisor-popover" {
            assert!(rect_of(&rt, "advisor-popover-policy")[2] < pop[2] - 40.0);
            let el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("advisor-popover-settings")).unwrap();
            assert_eq!(el.help.as_deref(), Some("Open Project Settings › Workflow · ⌘;"));
        }
        if popover == "autopilot-popover" {
            let chip = rect_of(&rt, "composer-autopilot");
            assert!(((pop[0] + pop[2]) - (chip[0] + chip[2])).abs() <= 2.0);
            assert!(rect_of(&rt, "autopilot-popover-threshold")[2] < pop[2] - 40.0);
            assert_eq!(text_under(&rt, "autopilot-popover-pause-all").trim(), "Pause all");
        }
    }
    rt.update(|s, _| {
        if let Some(v) = s.view_mut() {
            for t in &mut v.threads { t.state = loom_core::model::ThreadState::Resolved { at: Some(9_000), why: "Done".into() }; t.autopilot_state = Default::default(); }
        }
    });
    for _ in 0..3 { rt.frame(1.0 / 60.0); }
    assert_eq!(text_under(&rt, "autopilot-popover-pause-all").trim(), "Turn off");

    rt.update(|s, _| { s.open_menu = None; s.open_thread("t-0001"); });
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    click(&mut rt, "thread-context");
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    let (ctx_pop, ctx_chip, t_input) = (rect_of(&rt, "thread-context-popover"), rect_of(&rt, "thread-context"), rect_of(&rt, "thread-composer-input"));
    assert!(ctx_pop[1] + ctx_pop[3] <= t_input[1] + 0.5 && ((ctx_pop[0] + ctx_pop[2]) - (ctx_chip[0] + ctx_chip[2])).abs() <= 2.0);
    let ctx_txt = text_under(&rt, "thread-context-popover");
    assert!(ctx_txt.contains("Gemini 4 Argon") && !ctx_txt.contains("gemini-4-argon"), "{ctx_txt}");
}

#[test]
fn audit_fix_5_quick_jump_messages_zero_jump_and_ranking() {
    use common::*;
    use loom_core::search::{SearchHit, SearchSource, SearchSpeaker};

    let mut rt = boot_scene_at("conversation", (1280.0, 800.0));
    let active_slug = rt.state.current.clone().unwrap();
    rt.update(move |s, tx| {
        let mut other = s.projects[0].clone();
        other.slug = "other-proj".into();
        other.name = "Alpha Other".into();
        s.projects.insert(0, other);
        let mut other_t = s.views.get(&active_slug).unwrap().threads[0].clone();
        other_t.id = "t-9001".into();
        other_t.title = "Old Done Other Thread".into();
        other_t.state = loom_core::model::ThreadState::Resolved { at: Some(9_999_999), why: "Done".into() };
        other_t.updated = 9_999_999;
        let mut ov = loom_app::state::ProjectView::default();
        ov.threads.push(other_t);
        s.views.insert("other-proj".into(), ov);
        s.open_palette(tx);
    });
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    let all_items = loom_app::view::palette::match_results(&rt.state).items;
    let active_pos = all_items.iter().position(|it| matches!(&it.action, loom_app::view::palette::Action::Thread(sl, _) if sl != "other-proj")).unwrap();
    let other_done_pos = all_items.iter().position(|it| it.title == "Old Done Other Thread").unwrap();
    assert!(active_pos < other_done_pos);

    press_palette_key(&mut rt, Key::Tab);
    let h_empty = rect_of(&rt, "palette")[3];
    assert!(!has(&rt, "palette-count"));

    rt.update(|s, _| { s.palette_query = rune::TextEdit::new("Needs you"); s.palette_search.pending = true; s.palette_search.hits.clear(); });
    for _ in 0..3 { rt.frame(1.0 / 60.0); }
    let h_loading = rect_of(&rt, "palette")[3];
    assert!((h_loading - h_empty).abs() < 0.5 && text_under(&rt, "palette-count").trim() == "Searching…");
    assert!(text_under(&rt, "palette-empty").contains("Searching messages…"));

    let ts = rt.state.now();
    rt.update(move |s, _| {
        s.palette_search.pending = false;
        s.palette_search.dispatched_for = "Needs you".into();
        s.palette_search.hits = vec![SearchHit { source: SearchSource::Coordinator, entry_n: 1, ts, speaker: SearchSpeaker::Coordinator, snippet: "**Question:** [[Recommended]] @t-0001 shipped `signal_ids`.".into(), tier: 2 }];
    });
    for _ in 0..3 { rt.frame(1.0 / 60.0); }
    assert!((rect_of(&rt, "palette")[3] - h_loading).abs() < 0.5);
    let row0 = text_under(&rt, "palette-item:0");
    assert!(!row0.contains("Message") && !row0.contains("@t-0001") && !row0.contains("**") && !row0.contains('`') && !row0.contains("[["), "{row0}");
}

#[test]
fn audit_fix_5_constellation_scrim_titles_backticks_and_weave_chrome() {
    use common::*;
    use loom_core::ideas::{IdeaLens, ProactiveIdea, ProjectSignal, SignalKind};

    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "constellation").unwrap().1;
    let mut crt = App::new(loom_app::spec())
        .init(move || { let mut s = initial_state(Boot { home: None, providers: None, hub: false }); f(&mut s); s })
        .headless_runtime((1280.0, 800.0), Env::new(true, 2.0));
    crt.update(|s, _| {
        let v = s.view_mut().unwrap();
        let mut t = v.threads[0].clone();
        t.id = "t-0371".into();
        t.title = "Forward-Looking Ideas Engine".into();
        v.threads.push(t);
        if let Some(loom_app::state::ConstellationPhase::Ready { signals, ideas, .. }) = &mut v.constellation.phase {
            signals.clear();
            for i in 1..=12 {
                signals.push(ProjectSignal {
                    id: format!("sig-{i}"),
                    kind: if i == 5 { SignalKind::RecentArc } else { SignalKind::Decision },
                    ref_label: if i == 5 { "t-0371".into() } else { format!("decisions-{i}.md") },
                    title: format!("Signal title {i} with `backticks`"),
                    evidence: "Uses @t-0371 and `signal_ids`".into(),
                    rejected_alternatives: Vec::new(),
                });
            }
            ideas[0] = ProactiveIdea {
                id: "idea-clean".into(), title: "Clickable Signal Drill-Downs".into(), lens: IdeaLens::NextLeap,
                source: "Next Leap".into(), hook: "Grounded `signal_ids` from @t-0371.".into(),
                why_now: "@t-0371 shipped `signal_ids` cleanly.".into(), prompt: "Implement drill-downs.".into(),
                signal_ids: vec!["sig-1".into()], is_woven: false,
            };
        }
    });
    for _ in 0..4 { crt.frame(1.0 / 60.0); }
    let scrim = crt.elements().into_iter().find(|e| e.key.as_deref() == Some("constellation-scrim")).unwrap();
    assert_eq!(scrim.fill, loom_app::theme::kit(true).c.scrim);
    let sheet_txt = text_under(&crt, loom_app::state::CONSTELLATION_SHEET);
    assert!(!sheet_txt.contains("t-0371") && !sheet_txt.contains('`') && sheet_txt.contains("Forward-Looking Ideas Engine") && sheet_txt.contains("12 signals"), "{sheet_txt}");
    let weave_el = crt.elements().into_iter().find(|e| e.key.as_deref() == Some("constellation-weave")).unwrap();
    assert!(weave_el.fill.a > 0.0);
}

#[test]
fn f18_quick_jump_messages_holds_steady_height_drops_pill_and_ranks_active_project_threads() {
    use loom_app::state::PaletteScope;
    use loom_core::model::{Project, ThreadMeta, ThreadOrigin, ThreadState};

    // 1. Steady modal height across empty, searching (pending), hits, and no-match states, plus
    //    hiding "0 results" while searching and dropping redundant "Message" pills.
    let mut rt = boot_scene_at("palette-messages", (1280.0, 800.0));
    let h_hits = rect_of(&rt, "palette")[3];
    let item0_text = common::text_under(&rt, "palette-item:0");
    assert!(!item0_text.contains("Message"), "redundant Message pill must be absent in Messages scope: {item0_text}");

    rt.update(|s, _| {
        s.palette_search.hits.clear();
        s.palette_search.pending = true;
    });
    rt.frame(1.0 / 60.0);
    let h_searching = rect_of(&rt, "palette")[3];
    assert!((h_hits - h_searching).abs() < 0.5, "Messages modal height shifted while searching: {h_hits} -> {h_searching}");
    assert!(common::text_under(&rt, "palette-empty").contains("Searching messages\u{2026}"), "typographic ellipsis required");
    assert_eq!(common::text_under(&rt, "palette-count").trim(), "Searching\u{2026}", "0 results count must be replaced with Searching… while searching");

    rt.update(|s, _| {
        s.palette_search.pending = false;
        s.palette_query = rune::TextEdit::new("");
    });
    rt.frame(1.0 / 60.0);
    let h_empty = rect_of(&rt, "palette")[3];
    assert!((h_hits - h_empty).abs() < 0.5, "Messages modal height shifted on empty query: {h_hits} -> {h_empty}");
    assert!(!has(&rt, "palette-count"), "0 results count must be hidden on empty Messages query");

    // 2. Empty-query All scope ranks active-project threads above other projects' Done threads.
    let mut s = initial_state(Boot { home: None, providers: None, hub: false });
    let mk_proj = |slug: &str, name: &str| -> Project {
        serde_json::from_value(serde_json::json!({ "id": slug, "slug": slug, "name": name, "goal": name, "created": 1 })).expect("project json")
    };
    s.projects = vec![mk_proj("other", "Other"), mk_proj("active", "Active")];
    s.current = Some("active".into());
    let mut other_done = ThreadMeta::new("t-0001", "Other Done Thread", ThreadOrigin::User, 100);
    other_done.state = ThreadState::Resolved { at: Some(9_999), why: "Merged".into() };
    other_done.updated = 9_999;
    let mut active_open = ThreadMeta::new("t-0002", "Active Open Thread", ThreadOrigin::User, 50);
    active_open.state = ThreadState::Working;
    active_open.updated = 50;
    let mut active_done = ThreadMeta::new("t-0003", "Active Done Thread", ThreadOrigin::User, 40);
    active_done.state = ThreadState::Resolved { at: Some(40), why: "Merged".into() };
    active_done.updated = 40;
    s.views.entry("other".into()).or_default().threads = vec![other_done];
    s.views.entry("active".into()).or_default().threads = vec![active_open, active_done];
    s.palette_open = true;
    s.palette_scope = PaletteScope::All;
    let thread_titles: Vec<String> = loom_app::view::palette::match_results(&s)
        .items
        .into_iter()
        .filter(|it| it.kind == "Thread")
        .map(|it| it.title)
        .collect();
    let pos = |name: &str| thread_titles.iter().position(|t| t == name).unwrap_or_else(|| panic!("missing {name}: {thread_titles:?}"));
    assert!(pos("Active Open Thread") < pos("Other Done Thread"), "active open thread must outrank other Done thread: {thread_titles:?}");
    assert!(pos("Active Done Thread") < pos("Other Done Thread"), "active Done thread must outrank other Done thread: {thread_titles:?}");
}

#[test]
fn f22_constellation_scrim_signals_scrollbar_12_signal_hint_and_disabled_weave_chrome() {
    use loom_app::state::ConstellationPhase;
    use loom_core::ideas::{ProjectSignal, SignalKind};

    for dark in [true, false] {
        let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "constellation").expect("constellation scene").1;
        let mut rt = App::new(loom_app::spec())
            .init(move || {
                let mut s = initial_state(Boot { home: None, providers: None, hub: false });
                f(&mut s);
                if let Some(ConstellationPhase::Ready { signals, .. }) = s.view_mut().and_then(|v| v.constellation.phase.as_mut()) {
                    for i in signals.len()..12 {
                        signals.push(ProjectSignal {
                            id: format!("sig-extra-{i}"),
                            kind: SignalKind::Decision,
                            title: format!("Extra signal {}", i + 1),
                            ref_label: format!("t-03{:02}", i),
                            evidence: "Extra lineage evidence".into(),
                            rejected_alternatives: vec![],
                        });
                    }
                }
                s
            })
            .headless_runtime((1280.0, 800.0), Env::new(dark, 2.0));
        rt.frame(0.0);
        for _ in 0..8 { rt.frame(1.0 / 60.0); }

        let k = loom_app::theme::kit(dark);
        let scrim = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("constellation-scrim")).expect("constellation-scrim");
        assert_eq!(scrim.fill, k.c.scrim, "dark={dark}: constellation must use standard Overlay modal scrim");
        assert!(has(&rt, "constellation-sig-scroll"), "signals scroll viewport mounted");
        let inspector = common::text_under(&rt, "constellation-inspector");
        assert!(inspector.contains("12 signals") && inspector.contains("keys 1–6"), "12-signal hint must align with list: {inspector}");
        let weave = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("constellation-weave")).expect("constellation-weave");
        assert!(weave.fill.a > 0.0, "dark={dark}: disabled Weave Crossover must have visible Outline button chrome");
    }
}

#[test]
fn transcript_polish_long_user_bubble_collapse() {
    use common::*;
    use loom_core::model::{ConvBody, ConvEntry};

    let long_msg = (1..=14).map(|i| format!("Locale check line {i}: SENTINEL_LINE_{i}")).collect::<Vec<_>>().join("\n");
    let mut rt = boot_scene_at("conversation", (1280.0, 800.0));
    let slug = rt.state.current.clone().unwrap();
    let long_n: u64 = 900;
    rt.update(move |s, _| {
        let v = s.views.get_mut(&slug).unwrap();
        v.conv.push(ConvEntry { n: long_n, ts: 9_100, body: ConvBody::User { text: long_msg, attachments: Vec::new() } });
        v.conv.push(ConvEntry { n: long_n + 1, ts: 9_101, body: ConvBody::Coordinator { text: "Acknowledged all 14 locales.\n\nChecking each one now.".into(), turn: 10, event: String::new(), ui: Vec::new() } });
    });
    for _ in 0..8 { rt.frame(1.0 / 60.0); }

    assert!(!has(&rt, "entry:1:toggle"), "short user bubble must not show Show more toggle");
    let (long_bubble, long_toggle) = (format!("entry:{long_n}:bubble"), format!("entry:{long_n}:toggle"));
    let scroll_rect = rect_of(&rt, "conv");
    let collapsed_h = rect_of(&rt, &long_bubble)[3];
    let toggle_y_before = rect_of(&rt, &long_toggle)[1];
    let toggle_el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(long_toggle.as_str())).expect("long user bubble toggle");
    assert_eq!((toggle_el.role, toggle_el.expanded, text_under(&rt, &long_toggle).trim()), ("button", Some(false), "Show more"));

    click(&mut rt, &long_toggle);
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    let expanded_h = rect_of(&rt, &long_bubble)[3];
    let toggle_rect_exp = rect_of(&rt, &long_toggle);
    let toggle_el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(long_toggle.as_str())).expect("expanded toggle");
    assert_eq!((toggle_el.expanded, text_under(&rt, &long_toggle).trim()), (Some(true), "Show less"));
    assert!(expanded_h > collapsed_h + 40.0, "collapsed bubble must clip at 10 lines: collapsed={collapsed_h} expanded={expanded_h}");
    assert!(
        toggle_rect_exp[1] >= scroll_rect[1] && toggle_rect_exp[1] + toggle_rect_exp[3] <= scroll_rect[1] + scroll_rect[3],
        "keep_on_screen must keep toggle inside scroll viewport on expand: toggle={toggle_rect_exp:?} scroll={scroll_rect:?}"
    );

    click(&mut rt, &long_toggle);
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    let recollapsed_h = rect_of(&rt, &long_bubble)[3];
    let toggle_y_after = rect_of(&rt, &long_toggle)[1];
    let toggle_el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(long_toggle.as_str())).expect("re-collapsed toggle");
    assert_eq!(toggle_el.expanded, Some(false));
    assert!((recollapsed_h - collapsed_h).abs() <= 1.0, "re-collapsed height must match initial collapsed height");
    assert!((toggle_y_after - toggle_y_before).abs() <= 1.0, "collapse must return toggle to exact original Y: before={toggle_y_before} after={toggle_y_after}");
}

#[test]
fn transcript_polish_memory_diffs_and_inline_pr_chips() {
    use common::*;
    use loom_core::model::{ConvBody, ConvEntry, MemoryDiff};
    use loom_core::pr::{PrState, PullRequest};

    let mut rt = boot_scene_at("conversation", (1280.0, 800.0));
    let slug = rt.state.current.clone().unwrap();
    let (mem_n, pr_n) = (901_u64, 902_u64);
    rt.update(move |s, _| {
        let v = s.views.get_mut(&slug).unwrap();
        if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0001") {
            t.pr = Some(PullRequest {
                number: 42, url: "https://github.example.com/derektraini/loom/pull/42".into(), state: PrState::Merged,
                review: None, head: None, checked: 100, mergeable: None, base_ref: None, head_ref: None,
                failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 3, unresolved_threads: 0, comments: Vec::new(),
            });
        }
        v.conv.push(ConvEntry {
            n: mem_n, ts: 9_101,
            body: ConvBody::System {
                text: "Saved to memory: Checkout TZ rule".into(), interrupted: None,
                memory_diff: Some(MemoryDiff {
                    file: "pitfalls.md".into(), title: "Checkout TZ rule".into(),
                    added: vec!["Require TZ=UTC in checkout tests.".into()],
                    removed: vec!["Run tests in local timezone.".into()],
                }),
            },
        });
        v.conv.push(ConvEntry {
            n: pr_n, ts: 9_102,
            body: ConvBody::Coordinator { text: "Merged PR #42 cleanly; unknown PR #999 stays plain.".into(), turn: 12, event: String::new(), ui: Vec::new() },
        });
    });
    for _ in 0..8 { rt.frame(1.0 / 60.0); }

    let (mem_toggle, mem_diff) = (format!("entry:{mem_n}:toggle"), format!("entry:{mem_n}:diff"));
    assert!(has(&rt, &mem_toggle) && !has(&rt, &mem_diff));
    assert!(text_under(&rt, &mem_toggle).contains("Updated project memory"));
    click(&mut rt, &mem_toggle);
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    assert!(has(&rt, &mem_diff));
    let diff_text = text_under(&rt, &mem_diff);
    assert!(diff_text.contains("− Run tests in local timezone.") && diff_text.contains("+ Require TZ=UTC in checkout tests."), "{diff_text}");

    let pr_chip_el = rt.elements().into_iter().find(|e| e.key.as_deref().is_some_and(|k| k.starts_with(&format!("entry:{pr_n}:pr:42:")))).expect("PR #42 chip");
    assert_eq!(text_under(&rt, pr_chip_el.key.as_deref().unwrap()).trim(), "PR #42");
    assert!(pr_chip_el.label.as_deref().unwrap_or("").to_ascii_lowercase().contains("merged"));
    assert!(!rt.elements().into_iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with(&format!("entry:{pr_n}:pr:999:")))));
}

#[test]
fn collapsed_user_bubbles_copy_full_message_on_cmd_a_cmd_c() {
    use common::*;
    use loom_core::model::{ConvBody, ConvEntry};
    use rune::{Key, KeyEvent, Mods};

    let wrapped = format!("{} WRAP_SENTINEL_END", "long wrapped sentence without newlines ".repeat(35));
    let newlines = (1..=14).map(|i| format!("Explicit line {i}: NL_SENTINEL_{i}")).collect::<Vec<_>>().join("\n");
    let with_mention = format!("Check @t-0001 first.\n{}", (2..=14).map(|i| format!("Follow-up {i}: MENTION_SENTINEL_{i}")).collect::<Vec<_>>().join("\n"));

    let cmd = Mods { cmd: true, ..Mods::default() };
    for (label, raw, expect_tail) in [
        ("wrapped paragraph", wrapped.as_str(), "WRAP_SENTINEL_END"),
        ("explicit newlines", newlines.as_str(), "NL_SENTINEL_14"),
        ("thread mention", with_mention.as_str(), "MENTION_SENTINEL_14"),
    ] {
        let mut rt = boot_scene_at("conversation", (1280.0, 800.0));
        let clip = rune::clipboard::memory();
        rt.use_clipboard(&clip);
        let slug = rt.state.current.clone().unwrap();
        let expected_mention_title = rt.state.views.get(&slug).unwrap().threads.iter().find(|t| t.id == "t-0001").unwrap().title.clone();
        rt.update({
            let slug = slug.clone();
            let raw = raw.to_owned();
            move |s, _| {
                let v = s.views.get_mut(&slug).unwrap();
                v.conv.clear();
                v.conv.push(ConvEntry { n: 50, ts: 9_100, body: ConvBody::User { text: raw, attachments: Vec::new() } });
            }
        });
        for _ in 0..6 { rt.frame(1.0 / 60.0); }
        assert!(has(&rt, "entry:50:toggle"), "{label}: expected collapsed bubble toggle");

        // Click inside the bubble text (above the toggle), then Cmd+A and Cmd+C.
        let r = rect_of(&rt, "entry:50:bubble");
        rt.pointer_down(r[0] + 24.0, r[1] + 20.0);
        rt.pointer_up(r[0] + 24.0, r[1] + 20.0);
        rt.key(KeyEvent { key: Key::Text("a".into()), mods: cmd });
        rt.key(KeyEvent { key: Key::Text("c".into()), mods: cmd });
        rt.frame(1.0 / 60.0);
        let got = clip.text().map(|t| t.to_string()).unwrap_or_default();
        let expected_full = raw.replace("@t-0001", &expected_mention_title);
        assert_eq!(got, expected_full, "{label}: Cmd+A/Cmd+C must copy the full rendered message verbatim (including {expect_tail})");
    }
}

#[test]
fn user_bubble_collapse_measures_mention_expansion_and_actual_bubble_width() {
    use common::*;
    use loom_core::model::{ConvBody, ConvEntry};

    // 1. Mention expansion: raw text is 14x "@t-0001 " (~112 chars, <=2 lines raw), but after
    // substituting a long thread title it wraps well past 10 lines and must auto-collapse.
    let mut rt = boot_scene_at("conversation", (1280.0, 800.0));
    let slug = rt.state.current.clone().unwrap();
    rt.update({
        let slug = slug.clone();
        move |s, _| {
            let v = s.views.get_mut(&slug).unwrap();
            if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0001") {
                t.title = "Implement transcript polish with Show more bubbles and live PR chips".into();
            }
            v.conv.clear();
            v.conv.push(ConvEntry { n: 60, ts: 9_200, body: ConvBody::User { text: "@t-0001 ".repeat(14), attachments: Vec::new() } });
        }
    });
    for _ in 0..6 { rt.frame(1.0 / 60.0); }
    assert!(has(&rt, "entry:60:toggle"), "mention-substituted message crossing 10 lines must auto-collapse");

    // 2. Narrow-width layout: a ~7-line paragraph at wide width (1400pt) stays uncollapsed,
    // while at a narrow window (780pt, where actual bubble width shrinks) it crosses 10 lines.
    let medium = "narrow width wrapping check sentence ".repeat(14);
    let check_at = |size: (f32, f32)| -> bool {
        let mut rt = boot_scene_at("conversation", size);
        let slug = rt.state.current.clone().unwrap();
        rt.update({
            let medium = medium.clone();
            move |s, _| {
                let v = s.views.get_mut(&slug).unwrap();
                v.conv.clear();
                v.conv.push(ConvEntry { n: 61, ts: 9_201, body: ConvBody::User { text: medium, attachments: Vec::new() } });
            }
        });
        for _ in 0..6 { rt.frame(1.0 / 60.0); }
        has(&rt, "entry:61:toggle")
    };
    assert!(!check_at((1400.0, 800.0)), "medium paragraph should fit within 10 lines at wide width");
    assert!(check_at((780.0, 800.0)), "medium paragraph must auto-collapse when narrow window shrinks bubble width past 10 lines");
}

#[test]
fn mid_transcript_toggle_y_stays_pinned_on_expand_for_bubble_and_memory() {
    use common::*;
    use loom_core::model::{ConvBody, ConvEntry, MemoryDiff};

    let long_msg = (1..=16).map(|i| format!("Mid-transcript line {i}: PIN_SENTINEL_{i}")).collect::<Vec<_>>().join("\n");
    let mut rt = boot_scene_at("conversation", (1280.0, 800.0));
    let slug = rt.state.current.clone().unwrap();
    rt.update(move |s, _| {
        let v = s.views.get_mut(&slug).unwrap();
        v.conv.clear();
        for i in 1..=12_u64 {
            v.conv.push(ConvEntry { n: i, ts: i as i64, body: ConvBody::Coordinator { text: format!("Earlier reply #{i}\n\nFilling transcript height above targets."), turn: i, event: String::new(), ui: Vec::new() } });
        }
        v.conv.push(ConvEntry { n: 500, ts: 500, body: ConvBody::User { text: long_msg, attachments: Vec::new() } });
        v.conv.push(ConvEntry {
            n: 501, ts: 501,
            body: ConvBody::System {
                text: "Saved to memory: Pin test".into(), interrupted: None,
                memory_diff: Some(MemoryDiff {
                    file: "pitfalls.md".into(), title: "Pin test".into(),
                    added: vec!["Added line 1.".into(), "Added line 2.".into(), "Added line 3.".into()],
                    removed: vec!["Removed old line.".into()],
                }),
            },
        });
        for i in 600..=615_u64 {
            v.conv.push(ConvEntry { n: i, ts: i as i64, body: ConvBody::Coordinator { text: format!("Later reply #{i}\n\nFilling transcript height below targets."), turn: i, event: String::new(), ui: Vec::new() } });
        }
    });
    for _ in 0..8 { rt.frame(1.0 / 60.0); }

    // Scroll up away from tail-follow until both mid-transcript toggles are visible inside "conv".
    let scroll_rect = rect_of(&rt, "conv");
    let (sx, sy) = (scroll_rect[0] + scroll_rect[2] * 0.5, scroll_rect[1] + scroll_rect[3] * 0.5);
    for _ in 0..60 {
        if has(&rt, "entry:500:toggle") && has(&rt, "entry:501:toggle") {
            let b = rect_of(&rt, "entry:500:toggle");
            let m = rect_of(&rt, "entry:501:toggle");
            if b[1] > scroll_rect[1] + 120.0 && m[1] + m[3] < scroll_rect[1] + scroll_rect[3] - 120.0 {
                break;
            }
        }
        rt.wheel(sx, sy, 120.0);
        rt.frame(1.0 / 60.0);
    }
    // Let any scroll inertia settle before measuring before/after toggle Y.
    for _ in 0..30 { rt.frame(1.0 / 60.0); }
    assert!(!rt.state.follow.conv, "test must be scrolled away from tail-follow");
    assert!(has(&rt, "entry:500:toggle") && has(&rt, "entry:501:toggle"), "both mid-transcript toggles must be mounted");

    let bubble_y_before = rect_of(&rt, "entry:500:toggle")[1];
    click(&mut rt, "entry:500:toggle");
    for _ in 0..30 { rt.frame(1.0 / 60.0); }
    let bubble_y_after = rect_of(&rt, "entry:500:toggle")[1];
    assert!((bubble_y_after - bubble_y_before).abs() <= 1.0, "bubble toggle Y must stay pinned: before={bubble_y_before} after={bubble_y_after}");

    let mem_y_before = rect_of(&rt, "entry:501:toggle")[1];
    click(&mut rt, "entry:501:toggle");
    for _ in 0..30 { rt.frame(1.0 / 60.0); }
    assert!(has(&rt, "entry:501:diff"), "memory disclosure should expand");
    let mem_y_after = rect_of(&rt, "entry:501:toggle")[1];
    assert!((mem_y_after - mem_y_before).abs() <= 1.0, "memory toggle Y must stay pinned: before={mem_y_before} after={mem_y_after}");
}
