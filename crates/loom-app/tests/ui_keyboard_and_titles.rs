//! Driven UI tests for UX Review PR C (F9 keyboard-first & palette thread verbs, F10 thread title clarity).

mod common;
use common::*;
use loom_app::state::Screen;
use loom_app::view::{mention, palette};
use loom_core::model::{LimitPark, StateKind, ThreadState, Wait};
use rune::{Key, KeyEvent, Mods};
use serde_json::json;

fn press(rt: &mut rune::Runtime<loom_app::state::UiState>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(1.0 / 60.0);
}

fn cmd() -> Mods {
    Mods { cmd: true, ..Mods::default() }
}

fn verb_titles(s: &loom_app::state::UiState) -> Vec<String> {
    palette::all(s).into_iter().filter(|i| i.kind == "Command").map(|i| i.title).collect()
}

fn sample_comment_draft() -> loom_app::state::CommentDraft {
    loom_app::state::CommentDraft {
        path: "checkout.txt".into(),
        side: loom_core::comments::Side::New,
        line: 1,
        end_line: 1,
        line_text: "ok".into(),
    }
}

fn assert_review_and_settings_shortcuts(rt: &mut rune::Runtime<loom_app::state::UiState>, ready_id: &str, research_id: &str) {
    let shift_cmd = Mods { cmd: true, shift: true, ..Mods::default() };

    // Shift+Cmd+D on a branchless research thread must NOT jump to another thread's Review.
    rt.update({ let id = research_id.to_owned(); move |s, _| s.open_thread(&id) });
    rt.frame(1.0 / 60.0);
    press(rt, Key::Command('d'), shift_cmd);
    assert_eq!(rt.state.screen, Screen::Main, "Shift+Cmd+D on branchless thread must not open another thread's Review");

    // From Coordinator, Shift+Cmd+D opens Review for ReadyForReview; Cmd+[ returns and cancels draft.
    press(rt, Key::Command('['), cmd());
    assert!(rt.state.open_thread.is_none());
    press(rt, Key::Command('d'), shift_cmd);
    assert_eq!(rt.state.screen, Screen::Review);
    assert_eq!(rt.state.open_thread.as_deref(), Some(ready_id));
    rt.update(|s, _| s.comment_draft = Some(sample_comment_draft()));
    press(rt, Key::Command('['), cmd());
    assert_eq!(rt.state.screen, Screen::Main);
    assert_eq!(rt.state.open_thread.as_deref(), Some(ready_id));
    assert!(rt.state.comment_draft.is_none(), "Cmd+[ cancels open Review comment draft");

    // Review -> Cmd+, -> Cmd+[ returns to Review; Review -> Cmd+, -> Cmd+] forces Main and clears draft.
    press(rt, Key::Command('d'), shift_cmd);
    assert_eq!(rt.state.screen, Screen::Review);
    pump_until(rt, 10.0, "review loaded", |rt| rt.state.review.is_some());
    rt.update(|s, _| s.comment_draft = Some(sample_comment_draft()));
    press(rt, Key::Command(','), cmd());
    assert_eq!(rt.state.screen, Screen::LoomSettings);
    press(rt, Key::Command('['), cmd());
    assert_eq!(rt.state.screen, Screen::Review);
    press(rt, Key::Command(','), cmd());
    assert_eq!(rt.state.screen, Screen::LoomSettings);
    press(rt, Key::Command(']'), cmd());
    assert_eq!(rt.state.screen, Screen::Main);
    assert!(rt.state.comment_draft.is_none());

    // Cmd+] from Project Settings commits setup edits via leave_settings before jumping.
    press(rt, Key::Command(';'), cmd());
    assert_eq!(rt.state.screen, Screen::Settings);
    rt.update(|s, _| {
        if let Some(ed) = s.setup_edits.get_mut("demo") {
            *ed = rune::TextEdit::new("echo setup-committed");
        }
    });
    press(rt, Key::Command(']'), cmd());
    assert_eq!(rt.state.screen, Screen::Main);
    assert!(rt.state.open_thread.is_some());
    pump_until(rt, 10.0, "setup edit committed via leave_settings", |rt| {
        rt.state.project().is_some_and(|p| p.repos.iter().any(|r| r.setup_cmd == "echo setup-committed"))
    });
}

#[test]
fn f9_palette_exposes_thread_verbs_and_global_shortcuts_walk_daily_rituals() {
    let rules = json!([
        coord("start three", "Started all three.", json!([
            {"type": "start_thread", "title": "Fix checkout", "prompt": "commit work", "repo": "demo", "kind": "code"},
            {"type": "start_thread", "title": "Need approval", "prompt": "ask perm", "repo": "demo", "kind": "code"},
            {"type": "start_thread", "title": "Research notes", "prompt": "research only", "repo": null, "kind": "research"}
        ])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "commit work"}, "script": [{"fs": {"write": "checkout.txt", "content": "ok\n"}}, {"git_commit": "fix checkout"}, {"report": {"status": "ready", "summary": "Fixed checkout"}}]},
        {"when": {"role": "thread", "contains": "ask perm"}, "script": [{"tool": "Bash", "input": {"command": "echo hi"}, "ask_permission": true, "result": "ok"}, {"report": {"status": "done", "summary": "Done"}}]},
        {"when": {"role": "thread", "contains": "research only"}, "script": [{"report": {"status": "done", "summary": "Researched"}}]},
    ]);
    let f = Fake::new("ux-c-f9", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    let slug = rt.state.current.clone().unwrap();
    rt.state.send(loom_core::hub::Command::UpdateProject { slug, edit: loom_core::hub::ProjectEdit::MaxParallelThreads(3) });
    send_message(&mut rt, "start three");
    pump_until(&mut rt, 30.0, "ready, waiting, and research threads", |rt| {
        let Some(v) = rt.state.view() else { return false };
        v.threads.iter().any(|t| t.title == "Fix checkout" && t.state.kind() == StateKind::ReadyForReview)
            && v.threads.iter().any(|t| t.title == "Need approval" && t.state.kind() == StateKind::WaitingOnYou)
            && v.threads.iter().any(|t| t.title == "Research notes" && t.state.kind() == StateKind::Idle)
    });

    let ready_id = rt.state.view().unwrap().threads.iter().find(|t| t.title == "Fix checkout").unwrap().id.clone();
    let wait_id = rt.state.view().unwrap().threads.iter().find(|t| t.title == "Need approval").unwrap().id.clone();
    let research_id = rt.state.view().unwrap().threads.iter().find(|t| t.title == "Research notes").unwrap().id.clone();

    let opt_cmd = Mods { cmd: true, alt: true, ..Mods::default() };
    let shift_cmd = Mods { cmd: true, shift: true, ..Mods::default() };
    press(&mut rt, Key::Command(']'), cmd());
    assert_eq!(rt.state.open_thread.as_deref(), Some(wait_id.as_str()));
    press(&mut rt, Key::Command(']'), cmd());
    assert_eq!(rt.state.open_thread.as_deref(), Some(ready_id.as_str()));
    press(&mut rt, Key::Command(']'), opt_cmd);
    assert_eq!(rt.state.open_thread.as_deref(), Some(wait_id.as_str()));
    press(&mut rt, Key::Command(']'), cmd());
    assert_eq!(rt.state.open_thread.as_deref(), Some(ready_id.as_str()));

    let items = palette::all(&rt.state);
    let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
    for want in ["Back to Coordinator", "Review changes", "Merge locally into main", "Open checkpoints", "Mark thread done", "Next needs you", "Previous needs you"] {
        assert!(titles.contains(&want), "palette missing {want:?}: {titles:?}");
    }
    let ready_row = items.iter().find(|i| i.kind == "Thread" && i.title == "Fix checkout").unwrap();
    assert!(ready_row.detail.contains("Ready for review") && ready_row.detail.contains("Demo"), "{}", ready_row.detail);

    rt.update(|s, _| s.open_menu = Some("thread-menu:t".into()));
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.open_menu.is_none() && rt.state.open_thread.as_deref() == Some(ready_id.as_str()));
    press(&mut rt, Key::Command('h'), shift_cmd);
    assert_eq!(rt.state.checkpoints.as_deref(), Some(ready_id.as_str()));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.checkpoints.is_none() && rt.state.open_thread.as_deref() == Some(ready_id.as_str()));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.open_thread.is_none());

    assert_review_and_settings_shortcuts(&mut rt, &ready_id, &research_id);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[cfg(test)]
fn verbs_in_state(rt: &mut rune::Runtime<loom_app::state::UiState>, tid: &str, st: ThreadState, parked: bool, provider: &str) -> Vec<String> {
    let slug = rt.state.current.clone().expect("current slug");
    let orig = rt.state.views.get(&slug).expect("project view").threads.iter().find(|t| t.id == tid).expect("thread").clone();
    if let Some(t) = rt.state.views.get_mut(&slug).expect("project view").threads.iter_mut().find(|t| t.id == tid) {
        t.state = if parked { ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: 1, resets_at: None, auto: false })) } else { st };
        t.git.ahead = 1;
        t.git.dirty = false;
        t.provider = provider.into();
    }
    let verbs = verb_titles(&rt.state);
    if let Some(t) = rt.state.views.get_mut(&slug).expect("project view").threads.iter_mut().find(|t| t.id == tid) {
        *t = orig;
    }
    verbs
}

#[cfg(test)]
fn offers_merge_after(rt: &mut rune::Runtime<loom_app::state::UiState>, tid: &str, tweak: &dyn Fn(&mut loom_core::model::ThreadMeta, &mut loom_app::state::ProjectView)) -> bool {
    let slug = rt.state.current.clone().expect("current slug");
    let orig_t = rt.state.views.get(&slug).expect("project view").threads.iter().find(|t| t.id == tid).expect("thread").clone();
    let orig_checks = rt.state.views.get(&slug).expect("project view").checks.get(tid).cloned();
    let orig_extra = rt.state.views.get(&slug).expect("project view").threads.len();
    {
        let v = rt.state.views.get_mut(&slug).expect("project view");
        let mut t = orig_t.clone();
        t.state = ThreadState::from(StateKind::ReadyForReview);
        t.git.ahead = 1;
        t.git.dirty = false;
        tweak(&mut t, v);
        if let Some(slot) = v.threads.iter_mut().find(|x| x.id == tid) { *slot = t; }
    }
    let offered = verb_titles(&rt.state).contains(&"Merge locally into main".to_owned());
    {
        let v = rt.state.views.get_mut(&slug).expect("project view");
        v.threads.truncate(orig_extra);
        if let Some(slot) = v.threads.iter_mut().find(|x| x.id == tid) { *slot = orig_t; }
        match orig_checks {
            Some(c) => { v.checks.insert(tid.to_owned(), c); }
            None => { v.checks.remove(tid); }
        }
    }
    offered
}

#[test]
fn f9_palette_verbs_gate_correctly_by_thread_state_and_resume_parked_threads() {
    let rules = json!([
        coord("start park", "Started.", json!([{"type": "start_thread", "title": "Parked worker", "prompt": "hit limit", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "turn": 1}, "script": [{"rate_limit": {"status": "rejected", "no_reset": true}}]},
        {"when": {"role": "thread", "turn": 2}, "script": [{"report": {"status": "done", "summary": "Resumed after limit"}}]},
    ]);
    let f = Fake::new("ux-c-verbs", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "start park");
    pump_until(&mut rt, 25.0, "thread parked on usage limit", |rt| {
        rt.state.view().is_some_and(|v| v.threads.iter().any(|t| t.title == "Parked worker" && t.state.park().is_some()))
    });
    let tid = rt.state.view().unwrap().threads.iter().find(|t| t.title == "Parked worker").unwrap().id.clone();
    rt.update({ let id = tid.clone(); move |s, _| s.open_thread(&id) });
    rt.frame(1.0 / 60.0);

    for bad in [ThreadState::from(StateKind::Failed), ThreadState::from(StateKind::Stopped), ThreadState::from(StateKind::Queued), ThreadState::Working, ThreadState::from(StateKind::WaitingOnYou), ThreadState::from(StateKind::Idle), ThreadState::from(StateKind::Resolved)] {
        assert!(!verbs_in_state(&mut rt, &tid, bad.clone(), false, "pi").contains(&"Merge locally into main".to_owned()), "Merge must not be offered in {bad:?}");
    }
    assert!(verbs_in_state(&mut rt, &tid, ThreadState::from(StateKind::ReadyForReview), false, "pi").contains(&"Merge locally into main".to_owned()));
    assert!(!offers_merge_after(&mut rt, &tid, &|t, _| t.git.dirty = true));
    assert!(!offers_merge_after(&mut rt, &tid, &|t, _| t.git.ahead = 0));
    assert!(!offers_merge_after(&mut rt, &tid, &|t, _| {
        t.pr = Some(loom_core::pr::PullRequest { comments: Vec::new(), number: 9, url: "u".into(), state: loom_core::pr::PrState::Draft, review: None, head: None, checked: 0, mergeable: None, base_ref: None, head_ref: None, failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0 });
    }));
    assert!(!offers_merge_after(&mut rt, &tid, &|t, v| {
        v.checks.insert(t.id.clone(), vec![loom_core::checks::Check::new(1, "Run gate", loom_core::checks::Origin::User, 0)]);
    }));
    assert!(!offers_merge_after(&mut rt, &tid, &|t, v| {
        let mut prereq = t.clone();
        prereq.id = "t-9999".into(); prereq.title = "Prereq".into(); prereq.state = ThreadState::Working;
        v.threads.push(prereq);
        t.after.push(loom_core::model::AfterLink { on: "t-9999".into(), title: "Prereq".into(), branch: None, source: loom_core::model::LinkSource::User, added: 0 });
    }));
    assert!(!verbs_in_state(&mut rt, &tid, ThreadState::Working, false, "pi").contains(&"Resume thread".to_owned()));
    assert!(verbs_in_state(&mut rt, &tid, ThreadState::from(StateKind::Failed), false, "pi").contains(&"Resume thread".to_owned()));
    assert!(!verbs_in_state(&mut rt, &tid, ThreadState::from(StateKind::Failed), false, "claude").contains(&"Resume thread".to_owned()));
    assert!(verbs_in_state(&mut rt, &tid, ThreadState::from(StateKind::WaitingOnYou), true, "pi").contains(&"Resume thread".to_owned()));

    press(&mut rt, Key::Command('k'), cmd());
    pump_until(&mut rt, 5.0, "palette open", |rt| rt.state.palette_open);
    type_text(&mut rt, "Resume thread");
    press(&mut rt, Key::Enter, Mods::default());
    pump_until(&mut rt, 25.0, "parked thread resumed and finished", |rt| {
        rt.state.thread(&tid).is_some_and(|t| t.state.park().is_none() && t.last_report.contains("Resumed after limit"))
    });
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn f10_space_promotes_id_to_chip_undo_restores_raw_id_and_active_threads_rank_first() {
    let rules = json!([
        coord("start two", "Started.", json!([
            {"type": "start_thread", "title": "Bump upstream Rune", "prompt": "job 1", "repo": "demo", "kind": "code"},
            {"type": "start_thread", "title": "Audit 0.6.0 release prep", "prompt": "job 2", "repo": "demo", "kind": "code"}
        ])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "job 1"}, "script": [{"report": {"status": "done", "summary": "done 1"}}]},
        {"when": {"role": "thread", "contains": "job 2"}, "script": [{"report": {"status": "done", "summary": "done 2"}}]},
    ]);
    let f = Fake::new("ux-c-f10", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "start two");
    pump_until(&mut rt, 20.0, "two threads exist", |rt| {
        rt.state.view().is_some_and(|v| v.threads.len() == 2)
    });

    // Typing `@t-0001` then pressing Space promotes into a title pill chip immediately.
    click(&mut rt, "composer-input");
    type_text(&mut rt, "pause @t-0001");
    type_text(&mut rt, " ");
    assert!(rt.state.draft.text.contains("Bump upstream Rune"), "draft should display thread title immediately: {:?}", rt.state.draft.text);
    assert!(!rt.state.draft.text.contains("@t-0001"), "raw id should be replaced by title chip: {:?}", rt.state.draft.text);
    assert_eq!(mention::wire(&rt.state.draft), "pause @t-0001 ");

    // Cmd+Z undoes the promotion without re-promoting it.
    press(&mut rt, Key::Command('z'), cmd());
    press(&mut rt, Key::Command('z'), cmd());
    assert!(rt.state.draft.text.contains("@t-0001") && !rt.state.draft.text.contains("Bump upstream Rune"), "Cmd+Z must restore raw id without re-promoting: {:?}", rt.state.draft.text);

    // Backspacing onto `@t-0001 ` does NOT re-promote it, and multi-char paste does not promote.
    rt.update(|s, _| {
        s.draft = rune::TextEdit::new("pause @t-0001 x");
        s.draft.set_caret(s.draft.text.len());
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "composer-input");
    press(&mut rt, Key::End, Mods::default());
    press(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(rt.state.draft.text, "pause @t-0001 ", "backspacing onto '@t-0001 ' must not re-promote");
    type_text(&mut rt, "check @t-0001 ");
    assert!(rt.state.draft.text.ends_with("check @t-0001 "), "multi-char paste must not silently promote: {:?}", rt.state.draft.text);

    // Space with an active text selection (anchor != focus) must NOT promote `@t-0001`.
    rt.update(|s, _| s.draft = rune::TextEdit::new("@t-0001"));
    rt.frame(1.0 / 60.0);
    click(&mut rt, "composer-input");
    rt.update(|s, _| {
        s.draft.anchor = 0;
        s.draft.focus = s.draft.text.len();
    });
    rt.frame(1.0 / 60.0);
    type_text(&mut rt, " ");
    assert_eq!(rt.state.draft.text, " ", "Space over a selection replaces selection instead of promoting");

    // Empty `@` query ranks non-resolved threads ahead of resolved ones even if resolved is newer.
    let mut threads = rt.state.view().unwrap().threads.clone();
    threads[0].state = ThreadState::from(StateKind::Resolved);
    threads[0].updated = 9_999;
    threads[1].state = ThreadState::Working;
    threads[1].updated = 100;
    let ranked = mention::rank("", &threads);
    assert_eq!(ranked[0], 1, "active thread must rank ahead of resolved thread on empty @ query");

    loom_app::bridge::shutdown(&mut rt.state);
}

#[cfg(test)]
fn boot_scene_sized(name: &str, size: (f32, f32)) -> rune::Runtime<loom_app::state::UiState> {
    let setup = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("unknown scene {name}")).1;
    let mut rt = rune::App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            setup(&mut s);
            s
        })
        .headless_runtime(size, rune::Env::new(false, 2.0));
    rt.frame(0.0);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

fn rect_of(rt: &rune::Runtime<loom_app::state::UiState>, key: &str) -> Option<[f32; 4]> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.rect)
}

fn text_key(rt: &mut rune::Runtime<loom_app::state::UiState>, ch: &str) {
    press(rt, Key::Text(ch.into()), Mods::default());
    rt.frame(1.0 / 60.0);
}

#[test]
fn away_summary_zero_cls_fold_persistence_and_progressive_disclosure() {
    for size in [(1280.0, 800.0), (2560.0, 1440.0)] {
        let mut rt = boot_scene_sized("away-summary", size);
        // Borderless lifted card in 760 pt column with Mix 2 semantic tile and urgency-ranked counts.
        let card = rect_of(&rt, "away-summary:10").expect("away summary card mounted");
        assert!(card[2] <= loom_app::theme::COLUMN + 1.0, "{size:?}: card width {} > 760", card[2]);
        assert!(has(&rt, "away-summary:10:tile"), "{size:?}: Mix 2 semantic tile mounted");
        let counts = text_under(&rt, "away-summary:10:counts");
        let i_needs = counts.find("needs you").expect("needs you count");
        let i_failed = counts.find("failed").expect("failed count");
        let i_ready = counts.find("ready for review").expect("ready count");
        let i_done = counts.find("done").expect("done count");
        assert!(i_needs < i_failed && i_failed < i_ready && i_ready < i_done, "urgency order violated: {counts:?}");

        // Record and Queue Rule: no duplicate live permission buttons inside the transcript card.
        let card_text = text_under(&rt, "away-summary:10");
        assert!(!card_text.contains("Allow once") && !card_text.contains("Allow for this thread"), "no duplicate live permission buttons in transcript: {card_text:?}");
        assert!(!rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("perm:"))), "no thread perm buttons mounted in coordinator transcript");

        // Top-5 progressive disclosure (+2 more updates for 7 items).
        for i in 0..5 {
            assert!(has(&rt, &format!("away-summary:10:row:{i}")), "row {i} visible");
        }
        assert!(!has(&rt, "away-summary:10:row:5"), "row 5 hidden behind disclosure");
        assert!(text_under(&rt, "away-summary:10:more").contains("+2 more updates"));

        // Expand past top 5 -> rows 5 and 6 show without shifting composer or rail.
        let comp_before = rect_of(&rt, "composer").unwrap();
        let rail_before = rect_of(&rt, "needs-rail").unwrap();
        let foot_before = rect_of(&rt, "needs-foot").unwrap();
        assert!(!has(&rt, "needs-triage-bar"), "{size:?}: triage hint bar is removed");
        click(&mut rt, "away-summary:10:more");
        assert!(has(&rt, "away-summary:10:row:5") && has(&rt, "away-summary:10:row:6"), "expanded rows visible");
        assert!(text_under(&rt, "away-summary:10:more").contains("Show top 5 only"));
        assert!((rect_of(&rt, "composer").unwrap()[1] - comp_before[1]).abs() < 0.5, "0 px composer shift on expand");
        assert!((rect_of(&rt, "needs-foot").unwrap()[1] - foot_before[1]).abs() < 0.5, "0 px rail footer shift on expand");

        // "Got it" folds into a quiet 32 pt divider, persisted in UiPrefs, with 0 px composer/rail shift.
        click(&mut rt, "away-summary:10:fold");
        let folded = rect_of(&rt, "away-summary:10").expect("folded divider mounted");
        assert!((folded[3] - loom_app::view::conversation::AWAY_FOLDED_HEIGHT).abs() < 0.5, "{size:?}: folded height {} != 32", folded[3]);
        assert!(has(&rt, "away-summary:10:folded") && has(&rt, "away-summary:10:show"));
        assert!((rect_of(&rt, "composer").unwrap()[1] - comp_before[1]).abs() < 0.5, "{size:?}: 0 px composer shift on fold");
        assert!((rect_of(&rt, "needs-rail").unwrap()[1] - rail_before[1]).abs() < 0.5, "{size:?}: 0 px rail shift on fold");
        assert!((rect_of(&rt, "needs-foot").unwrap()[1] - foot_before[1]).abs() < 0.5, "{size:?}: 0 px rail footer shift on fold");

        // UiPrefs persistence round-trip preserves folded state.
        let prefs = rt.state.prefs();
        let slug = rt.state.current.clone().unwrap();
        assert_eq!(prefs.away_folded.get(&slug), Some(&vec![10]), "UiPrefs records folded catch_up entry");
        let encoded = serde_json::to_string(&prefs).unwrap();
        let decoded: loom_core::model::UiPrefs = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.away_folded, prefs.away_folded);

        // "Show" unfolds back with 0 px composer/rail shift.
        click(&mut rt, "away-summary:10:show");
        assert!(has(&rt, "away-summary:10:counts") && !has(&rt, "away-summary:10:folded"));
        assert!((rect_of(&rt, "composer").unwrap()[1] - comp_before[1]).abs() < 0.5, "{size:?}: 0 px composer shift on unfold");
    }

    // Empty / Quiet return renders directly as a calm single-line summary card.
    let quiet = boot_scene_sized("away-summary-quiet", (1280.0, 800.0));
    let txt = text_under(&quiet, "away-summary:2");
    assert!(txt.contains("All quiet while you were away") && txt.contains("Nothing needs you"), "{txt:?}");
}

#[test]
fn needs_you_rail_clean_footer_and_away_jump_without_single_key_triage() {
    for size in [(1280.0, 800.0), (2560.0, 1440.0)] {
        let mut rt = boot_scene_sized("away-summary", size);
        let head_before = rect_of(&rt, "needs-head").expect("needs-head");
        let body_before = rect_of(&rt, "needs-body").expect("needs-body");
        let foot_before = rect_of(&rt, "needs-foot").expect("needs-foot");
        assert!(!has(&rt, "needs-triage-bar"), "{size:?}: triage hint bar must not be mounted");
        assert!((head_before[3] - loom_app::view::queue::RAIL_HEAD_HEIGHT).abs() < 0.5, "{size:?}: fixed 40 pt rail header");
        // No orphaned space between needs-body and needs-foot.
        let gap = (foot_before[1] - (body_before[1] + body_before[3])).abs();
        assert!(gap < 0.5, "{size:?}: needs-body should sit flush above needs-foot, got gap {gap}");

        // Jump from Away Summary row into Needs-you rail: focuses card WITHOUT moving chat anchor.
        click(&mut rt, "away-summary:10:row:0");
        rt.frame(1.0 / 60.0);
        assert!(rt.state.open_thread.is_none(), "{size:?}: jumping to rail preserves Coordinator chat anchor");
        assert_eq!(common::a11y::focused(&rt).as_deref(), Some("needs-open:t-0011"));
        assert!((rect_of(&rt, "needs-body").unwrap()[3] - body_before[3]).abs() < 0.5, "{size:?}: 0 px rail viewport height shift on focus");
        assert!((rect_of(&rt, "needs-foot").unwrap()[1] - foot_before[1]).abs() < 0.5, "{size:?}: 0 px rail footer shift on focus");

        // Single-key triage keys do nothing when focused on a Needs-you card.
        for ch in ["j", "k", "a", "s", "d", "1", "r", "z"] {
            text_key(&mut rt, ch);
        }
        assert!(has(&rt, "needs-ask:t-0011") && has(&rt, "needs-ask:t-0012") && has(&rt, "needs-ask:t-0013") && has(&rt, "needs-ask:t-0014"));
        assert_eq!(common::a11y::focused(&rt).as_deref(), Some("needs-open:t-0011"));
    }
}

fn sg2_rules() -> serde_json::Value {
    let dec_card = json!({
        "status": "needs_input",
        "summary": "Benchmarked reconnect backoff.",
        "question": "Which retry ceiling?",
        "options": [
            {"label": "Cap at 30s", "consequence": "Fast recovery"},
            {"label": "Cap at 120s", "consequence": "Less load"}
        ],
        "recommended": 0
    });
    json!([
        coord("alpha work", "Started Alpha thread.", json!([
            {"type": "start_thread", "title": "Alpha active work", "prompt": "alpha perm", "repo": "demo", "kind": "code"}
        ])),
        coord("beta work", "Started Beta threads.", json!([
            {"type": "start_thread", "title": "Beta allow task", "prompt": "beta allow", "repo": "demo", "kind": "code"},
            {"type": "start_thread", "title": "Beta deny task", "prompt": "beta deny", "repo": "demo", "kind": "code"},
            {"type": "start_thread", "title": "Beta decision task", "prompt": "beta dec", "repo": "demo", "kind": "code"},
            {"type": "start_thread", "title": "Beta ready task", "prompt": "beta ready", "repo": "demo", "kind": "code"}
        ])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "alpha perm"}, "script": [{"tool": "Bash", "input": {"command": "echo alpha"}, "ask_permission": true, "result": "ok"}, {"report": {"status": "done", "summary": "Alpha done"}}]},
        {"when": {"role": "thread", "contains": "beta allow"}, "script": [{"tool": "Bash", "input": {"command": "echo beta-allow"}, "ask_permission": true, "result": "ok"}, {"report": {"status": "done", "summary": "Beta allow done"}}]},
        {"when": {"role": "thread", "contains": "beta deny"}, "script": [{"tool": "Bash", "input": {"command": "echo beta-deny"}, "ask_permission": true, "result": "denied"}, {"report": {"status": "done", "summary": "Beta deny done"}}]},
        {"when": {"role": "thread", "contains": "beta dec"}, "script": [{"report": dec_card}]},
        {"when": {"role": "thread", "contains": "beta ready"}, "script": [{"fs": {"write": "beta_ready.txt", "content": "ready\n"}}, {"git_commit": "beta ready commit"}, {"report": {"status": "ready", "summary": "Beta ready"}}]}
    ])
}

#[cfg(test)]
fn sg2_open_perm_id(rt: &rune::Runtime<loom_app::state::UiState>, slug: &str, tid: &str) -> String {
    rt.state
        .views
        .get(slug)
        .and_then(|v| v.transcripts.get(tid))
        .and_then(|ts| ts.iter().filter_map(loom_core::model::TranscriptItem::permission).find(|p| p.status == loom_core::model::ReqStatus::Open))
        .map(|p| p.id.clone())
        .expect("missing open permission ask")
}

fn sg2_assert_in_place_asks(rt: &mut rune::Runtime<loom_app::state::UiState>, alpha: (&str, &str), beta: &str, tids: (&str, &str, &str)) {
    let (alpha_slug, alpha_tid) = alpha;
    let (b_allow, b_deny, b_dec) = tids;

    // 1) In-place Allow once on background project Beta + automatic focus advance.
    let allow_btn = format!("needs-perm:{beta}:{}:allow", sg2_open_perm_id(rt, beta, b_allow));
    assert!(has(rt, &allow_btn), "background Beta permission card mounted in All mode");
    rt.update({ let (k, row) = (allow_btn.clone(), format!("needs-all-urgent:{beta}:{b_allow}")); move |_, tx| { tx.instant(); tx.scroll_into_view(row); tx.focus(k, true); } });
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    click(rt, &allow_btn);
    pump_until(rt, 20.0, "Beta allow cleared in place", |rt| !has(rt, &format!("needs-ask:{beta}:{b_allow}")));
    assert_eq!(rt.state.current.as_deref(), Some(alpha_slug), "Allow once must not switch current project");
    assert_eq!(rt.state.open_thread.as_deref(), Some(alpha_tid), "Allow once must not change open_thread");
    rt.frame(1.0 / 60.0);
    let focused_after = common::a11y::focused(rt);
    assert!(focused_after.as_deref().is_some_and(|k| k.starts_with("needs-")), "focus must auto-advance after self-clear, got {focused_after:?}");

    // 2) In-place Deny on background project Beta.
    let deny_btn = format!("needs-perm:{beta}:{}:deny", sg2_open_perm_id(rt, beta, b_deny));
    rt.update({ let row = format!("needs-all-urgent:{beta}:{b_deny}"); move |_, tx| { tx.instant(); tx.scroll_into_view(row); } });
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    click(rt, &deny_btn);
    pump_until(rt, 20.0, "Beta deny cleared in place", |rt| !has(rt, &format!("needs-ask:{beta}:{b_deny}")));
    assert_eq!((rt.state.current.as_deref(), rt.state.open_thread.as_deref()), (Some(alpha_slug), Some(alpha_tid)));

    // 3) In-place Decision option on background project Beta.
    let dec_btn = format!("needs-answer:{beta}:{b_dec}:0");
    rt.update({ let row = format!("needs-all-urgent:{beta}:{b_dec}"); move |_, tx| { tx.instant(); tx.scroll_into_view(row); } });
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    assert!(has(rt, &dec_btn), "background Beta decision option mounted");
    click(rt, &dec_btn);
    pump_until(rt, 20.0, "Beta decision cleared in place", |rt| !has(rt, &format!("needs-ask:{beta}:{b_dec}")));
    assert_eq!((rt.state.current.as_deref(), rt.state.open_thread.as_deref()), (Some(alpha_slug), Some(alpha_tid)));
}

fn sg2_assert_nav_land_resume_and_head_jump(rt: &mut rune::Runtime<loom_app::state::UiState>, alpha: (&str, &str), beta: &str, tids: (&str, &str, &str, &str)) {
    let (alpha_slug, alpha_tid) = alpha;
    let (b_allow, b_deny, b_dec, b_ready) = tids;

    // 4) Cross-project Cmd+] / Opt+Cmd+] steps into Beta with toast, and Opt+Cmd+] steps back.
    press(rt, Key::Command(']'), cmd());
    assert_eq!((rt.state.current.as_deref(), rt.state.open_thread.as_deref()), (Some(beta), Some(b_ready)));
    assert!(rt.state.toasts.iter().any(|t| t.text == "Switched to Beta"));
    press(rt, Key::Command(']'), Mods { cmd: true, alt: true, ..Mods::default() });
    assert_eq!((rt.state.current.as_deref(), rt.state.open_thread.as_deref()), (Some(alpha_slug), Some(alpha_tid)));
    assert!(rt.state.toasts.iter().any(|t| t.text == "Switched to Alpha"));

    // 5) In-place Land on background project Beta's Ready to land card.
    rt.update({ let row = format!("needs-all-ready:{beta}:{b_ready}"); move |_, tx| { tx.instant(); tx.scroll_into_view(row); } });
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    let land_btn = format!("needs-land:{beta}:{b_ready}");
    assert!(has(rt, &land_btn), "background Beta Land button mounted in Ready Green section");
    click(rt, &land_btn);
    pump_until(rt, 20.0, "Beta ready thread landed in place", |rt| {
        rt.state.views.get(beta).and_then(|v| v.threads.iter().find(|t| t.id == b_ready)).is_some_and(|t| t.state.kind() == StateKind::Resolved)
    });
    assert_eq!((rt.state.current.as_deref(), rt.state.open_thread.as_deref()), (Some(alpha_slug), Some(alpha_tid)));

    // 6) In-place Resume (Failed) & Resume now (Manual Park) + click card head to jump to Beta.
    for (row_tid, target) in [
        (b_allow, format!("needs-resume:{beta}:{b_allow}")),
        (b_deny, format!("needs-continue:{beta}:{b_deny}")),
    ] {
        sg2_click_stopped_card(rt, beta, (b_allow, b_deny, b_dec), row_tid, &target);
        assert_eq!((rt.state.current.as_deref(), rt.state.open_thread.as_deref()), (Some(alpha_slug), Some(alpha_tid)));
    }
    // A hub update can take the card away between the press and its frame, so press again then.
    let place = |rt: &rune::Runtime<loom_app::state::UiState>| (rt.state.current.clone().unwrap_or_default(), rt.state.open_thread.clone().unwrap_or_default());
    let (start, jumped) = ((alpha_slug.to_owned(), alpha_tid.to_owned()), (beta.to_owned(), b_dec.to_owned()));
    for _ in 0..5 {
        if place(rt) != start {
            break;
        }
        sg2_click_stopped_card(rt, beta, (b_allow, b_deny, b_dec), b_dec, &format!("needs-open:{beta}:{b_dec}"));
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(place(rt), jumped, "the card head opens Beta's thread");
}

/// Show Beta's threads as failed, parked and failed, then click `target` on `row_tid`'s card.
/// The hub knows nothing of these states and puts its own back with each update, so set them
/// again until the card shows. No frame runs between the last look and the click.
fn sg2_click_stopped_card(rt: &mut rune::Runtime<loom_app::state::UiState>, beta: &str, (failed, parked, exited): (&str, &str, &str), row_tid: &str, target: &str) {
    pump_until(rt, 10.0, target, |rt| {
        let (bs, tf, tp, tj, row) = (beta.to_owned(), failed.to_owned(), parked.to_owned(), exited.to_owned(), format!("needs-all-urgent:{beta}:{row_tid}"));
        rt.update(move |s, tx| {
            if let Some(v) = s.views.get_mut(&bs) {
                if let Some(t) = v.threads.iter_mut().find(|t| t.id == tf) { t.state = ThreadState::from_old(StateKind::Failed, "API Error: 529 overloaded"); }
                if let Some(t) = v.threads.iter_mut().find(|t| t.id == tp) { t.state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: 1, resets_at: None, auto: false })); }
                if let Some(t) = v.threads.iter_mut().find(|t| t.id == tj) { t.state = ThreadState::from_old(StateKind::Failed, "exit 1"); }
            }
            tx.instant();
            tx.scroll_into_view(row);
        });
        rt.settle_all();
        rt.elements().iter().any(|e| e.key.as_deref() == Some(target) && !e.moving && (e.rect[0] - e.target[0]).abs() < 0.5 && (e.rect[1] - e.target[1]).abs() < 0.5)
    });
    click(rt, target);
}

/// SG-2 (Zero Context-Switch Tax): Answering background project cards in place in Right Rail `All`
/// mode (`Allow once`, `Deny`, Decision option, `Resume`, `Resume now`, `Land`) dispatches to that
/// card's project without changing `UiState::current` or `open_thread`, self-clears immediately,
/// and auto-advances keyboard focus. Clicking a card's head jumps to that project & thread.
#[test]
fn sg2_all_mode_in_place_triage_keeps_context_advances_focus_and_cross_project_nav() {
    let f = Fake::new("sg2-cross-project", sg2_rules());
    let mut rt = f.boot();

    create_project_with_repo(&mut rt, "Beta", &f.repo);
    let beta_slug = rt.state.current.clone().expect("beta slug");
    rt.state.send(loom_core::hub::Command::UpdateProject { slug: beta_slug.clone(), edit: loom_core::hub::ProjectEdit::MaxParallelThreads(4) });
    send_message(&mut rt, "beta work");
    pump_until(&mut rt, 30.0, "beta threads settled into waiting + ready", |rt| {
        let Some(v) = rt.state.views.get(&beta_slug) else { return false };
        v.threads.iter().filter(|t| t.state.kind() == StateKind::WaitingOnYou).count() == 3
            && v.threads.iter().any(|t| t.title == "Beta ready task" && t.state.kind() == StateKind::ReadyForReview)
    });

    create_project_with_repo(&mut rt, "Alpha", &f.repo);
    pump_until(&mut rt, 10.0, "Alpha created and selected", |rt| rt.state.projects.len() == 2 && rt.state.current.as_deref() != Some(beta_slug.as_str()));
    let alpha_slug = rt.state.current.clone().expect("alpha slug");
    send_message(&mut rt, "alpha work");
    pump_until(&mut rt, 25.0, "alpha waiting thread", |rt| rt.state.views.get(&alpha_slug).is_some_and(|v| v.threads.iter().any(|t| t.state.kind() == StateKind::WaitingOnYou)));
    let alpha_tid = rt.state.views.get(&alpha_slug).unwrap().threads[0].id.clone();
    rt.update({ let tid = alpha_tid.clone(); move |s, _| { s.open_thread(&tid); s.inspector.set_open(true); } });
    rt.settle_all();
    rt.frame(1.0 / 60.0);

    assert!(has(&rt, "needs-scope"), "multi-project must mount needs-scope toggle");
    rt.update(|s, _| s.queue.scope = loom_app::view::queue::QueueScope::All);
    rt.settle_all();
    rt.frame(1.0 / 60.0);

    let b_tid = |title: &str| rt.state.views.get(&beta_slug).unwrap().threads.iter().find(|t| t.title == title).unwrap().id.clone();
    let (b_allow, b_deny, b_dec, b_ready) = (b_tid("Beta allow task"), b_tid("Beta deny task"), b_tid("Beta decision task"), b_tid("Beta ready task"));
    sg2_assert_in_place_asks(&mut rt, (&alpha_slug, &alpha_tid), &beta_slug, (&b_allow, &b_deny, &b_dec));
    sg2_assert_nav_land_resume_and_head_jump(&mut rt, (&alpha_slug, &alpha_tid), &beta_slug, (&b_allow, &b_deny, &b_dec, &b_ready));
    loom_app::bridge::shutdown(&mut rt.state);
}

fn assert_all_mode_contrast_and_palette() {
    let pal = boot_scene_sized("cross-project-palette", (1280.0, 800.0));
    assert!(has(&pal, "palette-urgent-head"), "Cmd+K must mount Needs you across projects header");
    assert!(has(&pal, "palette-commands-head"), "Cmd+K must mount Commands header below pinned group");
    let matched = palette::matches(&pal.state);
    let pinned_n = matched.iter().take_while(|it| it.urgent.is_some()).count();
    assert!((1..=5).contains(&pinned_n), "expected 1..=5 pinned urgent items, got {pinned_n}");

    for dark in [true, false] {
        let k = loom_app::theme::kit(dark);
        let (card, rail) = (k.c.layer_01, loom_app::theme::rail(&k));
        for (name, fg, bg) in [
            ("muted stamp on card", k.c.text_muted, card),
            ("waiting ink on card", loom_app::theme::state_color(&k, loom_core::model::DisplayState::WaitingOnYou), card),
            ("failed ink on card", loom_app::theme::state_color(&k, loom_core::model::DisplayState::Failed), card),
            ("ready ink on card", loom_app::theme::state_color(&k, loom_core::model::DisplayState::ReadyForReview), card),
            ("waiting header on rail", loom_app::theme::state_color(&k, loom_core::model::DisplayState::WaitingOnYou), rail),
            ("ready header on rail", loom_app::theme::state_color(&k, loom_core::model::DisplayState::ReadyForReview), rail),
            ("faint secondary count on frame", k.c.text_faint, k.c.bg_base),
        ] {
            let r = loom_app::theme::contrast(fg, bg);
            assert!(r >= 4.5, "dark={dark} {name} contrast {r:.2}:1 < 4.5:1");
        }
    }
}

/// SG-3 (Progressive Disclosure & Stability): single-project hides `This project | All`, narrow
/// floating panel inherits the toggle for 2+ projects, hovering `All` freezes reorder behind
/// `"N new"`, away strip dismisses cleanly without folding Coordinator Away Summary cards, `⌘K`
/// pins up to 5 live urgent items above Commands, zero-state uses the inline `"All clear"` header
/// with truthful Tech summary (zero `"Nothing needs you"` echo, zero CLS on `0 -> 1` urgent item),
/// and Dark + Light inks hold >= 4.5:1 WCAG contrast with zero 6th ink.
#[test]
fn sg3_progressive_disclosure_hover_freeze_away_strip_palette_and_contrast() {
    let mut single = boot_scene_sized("conversation", (1280.0, 800.0));
    single.update(|s, _| { s.projects.truncate(1); s.inspector.set_open(true); });
    single.frame(1.0 / 60.0);
    assert!(!has(&single, "needs-scope"), "single project must not mount scope toggle");

    let mut rt = boot_scene_sized("cross-project-all", (1280.0, 800.0));
    assert!(has(&rt, "needs-scope") && has(&rt, "needs-all-away"));
    assert!(text_under(&rt, "needs-all-away").contains("While you were away") && text_under(&rt, "needs-all-away").contains("2 projects"));
    assert_eq!(text_under(&rt, "project:gateway:secondary"), "+1 failed · +1 ready");
    click(&mut rt, "needs-all-away-dismiss");
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "needs-all-away") && !rt.state.is_away_folded("checkout-redesign", 21) && !rt.state.is_away_folded("gateway", 2));

    let mut narrow = boot_scene_sized("cross-project-all", (920.0, 700.0));
    narrow.update(|s, _| s.queue.overlay = true);
    narrow.frame(1.0 / 60.0);
    assert!(has(&narrow, "needs-float") && has(&narrow, "needs-scope"), "narrow floating panel must inherit needs-scope");

    let perm_key = "needs-ask:gateway:t-0001";
    let before_rect = rect_of(&rt, perm_key).expect("gateway perm card rect");
    rt.update(|s, _| {
        let t = loom_app::urgency::select(s);
        s.queue.all_hold = Some(t.urgent.iter().map(|u| u.key.clone()).collect());
        s.queue.all_ready_hold = Some(t.ready.iter().map(|r| r.key.clone()).collect());
        let mut arrived = s.views.get("gateway").unwrap().threads[0].clone();
        arrived.id = "t-9999".into();
        arrived.title = "Newly arrived ask".into();
        arrived.updated = s.now() + 100;
        s.views.get_mut("image-pipeline").unwrap().threads.push(arrived);
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "needs-ask:image-pipeline:t-9999") && text_under(&rt, "needs-new").contains("1 new"));
    assert!((rect_of(&rt, perm_key).unwrap()[1] - before_rect[1]).abs() < 0.5, "hovered card must not shift vertically");
    click(&mut rt, "needs-new");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "needs-ask:image-pipeline:t-9999"), "clicking 1 new reveals held card");

    rt.update(|s, _| {
        for v in s.views.values_mut() {
            for t in &mut v.threads { t.state = ThreadState::from(StateKind::Resolved); }
            v.checks.clear();
            v.stalls.clear();
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "needs-empty"), "All mode with threads must not mount a redundant empty row");
    assert_eq!(text_under(&rt, "needs-all-clear"), "All clear");
    assert_eq!(text_under(&rt, "needs-summary"), "3 done");
    assert_all_mode_contrast_and_palette();
}

#[test]
fn inline_all_clear_header_has_zero_echo_and_zero_cls_on_zero_to_one_urgent() {
    // All scope: 0 urgent -> 1 urgent keeps fixed 40 pt header and 0 px scroll shift.
    let mut all_rt = boot_scene_sized("cross-project-all", (1280.0, 800.0));
    all_rt.update(|s, _| {
        for v in s.views.values_mut() {
            for t in &mut v.threads { t.state = ThreadState::from(StateKind::Resolved); }
            v.checks.clear();
            v.stalls.clear();
        }
    });
    all_rt.frame(1.0 / 60.0);
    assert!(!has(&all_rt, "needs-empty") && text_under(&all_rt, "needs-all-clear") == "All clear" && text_under(&all_rt, "needs-summary") == "3 done");
    assert!(!text_under(&all_rt, "needs-you").contains("Nothing needs you"));
    let (h0, s0) = (rect_of(&all_rt, "needs-head").unwrap(), rect_of(&all_rt, "needs-scroll").unwrap());
    assert!((h0[3] - loom_app::view::queue::RAIL_HEAD_HEIGHT).abs() < 0.5);
    all_rt.update(|s, _| {
        if let Some(t) = s.views.get_mut("gateway").and_then(|v| v.threads.first_mut()) {
            t.state = ThreadState::from_old(StateKind::WaitingOnYou, "Approve migration?");
        }
    });
    all_rt.frame(1.0 / 60.0);
    assert!(!has(&all_rt, "needs-all-clear") && text_under(&all_rt, "needs-count") == "1");
    assert!((rect_of(&all_rt, "needs-head").unwrap()[3] - h0[3]).abs() < 0.5, "0 px header shift in All");
    assert!((rect_of(&all_rt, "needs-scroll").unwrap()[1] - s0[1]).abs() < 0.5, "0 px scroll shift in All");

    // This project scope: inline 'All clear' header with truthful live Tech summary and zero CLS.
    let mut quiet = boot_scene_sized("away-summary-quiet", (1280.0, 800.0));
    assert!(!has(&quiet, "needs-empty") && text_under(&quiet, "needs-all-clear") == "All clear");
    assert!(text_under(&quiet, "needs-summary").contains("working"), "{:?}", text_under(&quiet, "needs-summary"));
    assert!(!text_under(&quiet, "needs-you").contains("Nothing needs you"));
    let (qh0, qs0) = (rect_of(&quiet, "needs-head").unwrap(), rect_of(&quiet, "needs-scroll").unwrap());
    assert!((qh0[3] - loom_app::view::queue::RAIL_HEAD_HEIGHT).abs() < 0.5);
    quiet.update(|s, _| {
        if let Some(t) = s.view_mut().and_then(|v| v.threads.first_mut()) {
            t.state = ThreadState::from_old(StateKind::WaitingOnYou, "Confirm release?");
        }
    });
    quiet.frame(1.0 / 60.0);
    assert!(!has(&quiet, "needs-all-clear") && text_under(&quiet, "needs-count") == "1");
    assert!((rect_of(&quiet, "needs-head").unwrap()[3] - qh0[3]).abs() < 0.5, "0 px header shift in This project");
    assert!((rect_of(&quiet, "needs-scroll").unwrap()[1] - qs0[1]).abs() < 0.5, "0 px scroll shift in This project");
}

/// SG-4 (Slug-Scoped Decision Keys): Answering a background project's decision card in Right Rail
/// `All` mode keys pending state by `(slug, tid, n)`, so another project's open decision with the
/// exact same `tid` and transcript `n` stays live in both the `All` rail and its thread view.
#[test]
fn sg4_decision_answer_key_is_slug_scoped_across_projects_sharing_tid_and_n() {
    let mut rt = boot_scene_sized("cross-project-all", (1280.0, 800.0));
    rt.update(|s, _| {
        s.open_thread = None;
        let hyp_dec = s.views.get("gateway").and_then(|v| v.transcripts.get("t-0002")).cloned().unwrap_or_default();
        if let Some(v0) = s.views.get_mut("checkout-redesign") {
            if let Some(t) = v0.threads.iter_mut().find(|t| t.id == "t-0002") {
                t.state = ThreadState::from_old(StateKind::WaitingOnYou, "Which retry ceiling?");
            }
            v0.transcripts.insert("t-0002".into(), hyp_dec);
        }
    });
    rt.settle_all();
    rt.frame(1.0 / 60.0);

    // Both projects have live decision buttons for the exact same (tid="t-0002", n=1).
    assert!(has(&rt, "needs-answer:gateway:t-0002:0"), "gateway t-0002 decision live");
    assert!(has(&rt, "needs-answer:checkout-redesign:t-0002:0"), "checkout-redesign t-0002 decision live");

    // Answer Gateway's card in place; only Gateway enters pending state.
    click(&mut rt, "needs-answer:gateway:t-0002:0");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "needs-answer:gateway:t-0002:1:pending"), "gateway t-0002 must show pending");
    assert!(!has(&rt, "needs-answer:checkout-redesign:t-0002:1:pending"), "checkout-redesign t-0002 must not become pending");
    assert!(has(&rt, "needs-answer:checkout-redesign:t-0002:0"), "checkout-redesign t-0002 options must remain live");

    // Open checkout-redesign's t-0002 in the thread view: its decision card must also remain live.
    rt.update(|s, _| s.open_thread("t-0002"));
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "decision:t-0002:1:0"), "thread view for checkout-redesign t-0002 must keep live options");
    assert!(!has(&rt, "decision:t-0002:1:pending"), "thread view for checkout-redesign t-0002 must not show gateway pending state");
}

/// Option A Safeguard 1: `rect_of(&rt, "needs-scope")` has Δx=0, Δy=0, Δw=0 across
/// `ThisProject <-> All` in both docked (1280×800) and floating (920×700) layouts, and across
/// `all_urgent` 0 vs 3 (inline badge inside All's fixed half never shifts control geometry).
#[test]
fn sg_needs_scope_zero_shift_across_scopes_layouts_and_urgent_counts() {
    use loom_app::view::queue::{QueueScope, all_urgent_count};

    let assert_same = |label: &str, a: [f32; 4], b: [f32; 4]| {
        let (dx, dy, dw) = ((a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs());
        assert!(dx < 0.01 && dy < 0.01 && dw < 0.01, "{label}: expected Δx=0, Δy=0, Δw=0, got a={a:?} b={b:?} (Δx={dx:.3}, Δy={dy:.3}, Δw={dw:.3})");
    };

    for (name, size, floating) in [("docked 1280x800", (1280.0, 800.0), false), ("floating 920x700", (920.0, 700.0), true)] {
        let mut rt = boot_scene_sized("cross-project-all", size);
        rt.update(|s, _| {
            s.queue.overlay = floating;
            s.queue.scope = QueueScope::ThisProject;
        });
        rt.frame(1.0 / 60.0);
        let head_r = rect_of(&rt, "needs-scope-head").expect("pinned scope header");
        let body_r = rect_of(&rt, "needs-body").expect("needs-body");
        let anchor_r = rect_of(&rt, "needs-anchor").expect("needs-anchor");
        assert!((head_r[1] - body_r[1]).abs() < 0.01, "{name}: scope header pinned at y=0 of rail body");
        assert!((head_r[3] - 40.0).abs() < 0.01, "{name}: scope header fixed at 40 pt, got {}", head_r[3]);
        assert!(head_r[1] + head_r[3] <= anchor_r[1] + 0.01, "{name}: scope header sits above anchor card");

        let this_r = rect_of(&rt, "needs-scope").expect("needs-scope in ThisProject");
        rt.update(|s, _| s.queue.scope = QueueScope::All);
        rt.frame(1.0 / 60.0);
        let all_r = rect_of(&rt, "needs-scope").expect("needs-scope in All");
        assert_same(&format!("{name} ThisProject<->All"), this_r, all_r);

        // Trim urgent items to exactly 3, then clear to 0, verifying Δx=0, Δy=0, Δw=0.
        rt.update(|s, _| {
            for v in s.views.values_mut() {
                for t in &mut v.threads { t.state = ThreadState::from(StateKind::Resolved); }
                v.checks.clear();
                v.stalls.clear();
            }
            for (slug, idx) in [("checkout-redesign", 0), ("gateway", 0), ("image-pipeline", 0)] {
                if let Some(t) = s.views.get_mut(slug).and_then(|v| v.threads.get_mut(idx)) {
                    t.state = ThreadState::from_old(StateKind::WaitingOnYou, "Needs decision");
                }
            }
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(all_urgent_count(&rt.state), 3, "{name}: expected 3 urgent items");
        assert!(has(&rt, "needs-scope-urgent-badge"), "{name}: inline urgent badge shown when urgent=3");
        let urgent3_r = rect_of(&rt, "needs-scope").expect("needs-scope at urgent=3");
        assert_same(&format!("{name} urgent=3"), this_r, urgent3_r);

        rt.update(|s, _| {
            for v in s.views.values_mut() {
                for t in &mut v.threads { t.state = ThreadState::from(StateKind::Resolved); }
            }
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(all_urgent_count(&rt.state), 0, "{name}: expected 0 urgent items");
        assert!(!has(&rt, "needs-scope-urgent-badge"), "{name}: inline urgent badge hidden when urgent=0");
        let urgent0_r = rect_of(&rt, "needs-scope").expect("needs-scope at urgent=0");
        assert_same(&format!("{name} urgent=3<->0"), urgent3_r, urgent0_r);
    }
}

/// Option A Safeguard 3: `All` mode renders the All-Projects Pulse anchor card (project count,
/// active/urgent summary, project mark dots), cross-project `In progress`, cross-project `Recent
/// done` (top 3 with project tag), and persistent bottom footer; single-project hides `needs-scope`.
#[test]
fn sg_all_mode_pulse_anchor_cross_project_spine_and_single_project_hide() {
    let mut rt = boot_scene_sized("cross-project-all", (1280.0, 800.0));
    rt.update(|s, _| {
        let now = s.now();
        for v in s.views.values_mut() {
            v.checks.clear();
            v.stalls.clear();
            for t in &mut v.threads { t.state = ThreadState::from(StateKind::Resolved); t.updated = now - 5000; }
        }
        let mk = |base: &loom_core::model::ThreadMeta, id: &str, title: &str, state: ThreadState, updated: i64| {
            let mut t = base.clone();
            t.id = id.into(); t.title = title.into(); t.state = state; t.updated = updated;
            t
        };
        if let Some(v) = s.views.get_mut("gateway") {
            let base = v.threads[0].clone();
            v.threads.push(mk(&base, "t-work-hyp", "Reconnect backoff sweep", ThreadState::Working, now - 5));
            for (id, title, age) in [("t-done-1", "Done one", 10), ("t-done-2", "Done two", 20), ("t-done-3", "Done three", 30), ("t-done-4", "Done four oldest", 4000)] {
                v.threads.push(mk(&base, id, title, ThreadState::from(StateKind::Resolved), now - age));
            }
        }
        if let Some(v) = s.views.get_mut("image-pipeline") {
            let base = v.threads[0].clone();
            v.threads.push(mk(&base, "t-done-img", "Image Pipeline done newest", ThreadState::from(StateKind::Resolved), now - 2));
        }
    });
    rt.frame(1.0 / 60.0);

    assert!(has(&rt, "needs-all-pulse") && has(&rt, "needs-all-pulse-dots") && has(&rt, "needs-foot"), "All mode mounts Pulse anchor, dots, and footer");
    let pulse_text = text_under(&rt, "needs-all-pulse");
    assert!(pulse_text.contains("3 projects") && pulse_text.contains("1 active"), "Pulse summary: {pulse_text:?}");

    assert!(has(&rt, "needs-progress") && has(&rt, "needs-line:gateway:t-work-hyp") && has(&rt, "needs-line:gateway:t-work-hyp:project"), "cross-project In progress + project tag");
    assert!(has(&rt, "needs-done") && text_under(&rt, "needs-done").contains("Recent done"), "Recent done header");
    assert!(has(&rt, "needs-line:image-pipeline:t-done-img") && has(&rt, "needs-line:image-pipeline:t-done-img:project"), "newest done + tag");
    assert!(has(&rt, "needs-line:gateway:t-done-1") && has(&rt, "needs-line:gateway:t-done-2"), "2nd and 3rd newest done");
    assert!(!has(&rt, "needs-line:gateway:t-done-4"), "Recent done capped at top 3 across projects");

    for (size, floating) in [((1280.0, 800.0), false), ((920.0, 700.0), true)] {
        let mut single = boot_scene_sized("conversation", size);
        single.update(|s, _| { s.projects.truncate(1); s.inspector.set_open(!floating); s.queue.overlay = floating; });
        single.frame(1.0 / 60.0);
        assert!(!has(&single, "needs-scope") && !has(&single, "needs-scope-head"), "single-project hides needs-scope (floating={floating})");
        if floating { assert!(has(&single, "needs-float-close"), "single-project floating keeps close button"); }
    }
}
