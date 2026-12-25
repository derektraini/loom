//! A fresh project's home: how Loom works, ways to start that fill the composer (never send), and
//! a first message that becomes the goal when the project has none.

mod common;
use common::*;
use serde_json::json;

#[test]
fn a_fresh_project_shows_how_it_works_and_ways_to_start() {
    let f = Fake::new("home", json!([coord("decide before", "Two things to decide.", json!([]))]));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    let repo = rt.state.project().unwrap().repos[0].name.clone();

    // No goal yet: the home says how Loom works, and the composer asks for the goal.
    pump_until(&mut rt, 5.0, "the home", |rt| has(rt, "conv-how"));
    assert!(has(&rt, "conv-how:say") && has(&rt, "conv-how:threads") && has(&rt, "conv-how:asks"));
    assert!(!has(&rt, "conv-welcome-goal"));
    // With a repository and no goal: the two ways to start that need only the repository.
    assert_eq!(text_under(&rt, "conv-starter:0"), format!("Read {repo} and suggest next steps"));
    assert!(!has(&rt, "conv-starter:2"));

    // A way to start fills the composer and sends nothing.
    let entries = rt.state.view().unwrap().conv.len();
    click(&mut rt, "conv-starter:1");
    pump_until(&mut rt, 2.0, "the composer is filled", |rt| rt.state.draft.text == format!("Start a thread that checks {repo} builds and runs, and reports what it finds."));
    assert_eq!(rt.state.view().unwrap().conv.len(), entries, "nothing was sent");
    // The composer has focus with the caret at the end: typing goes on from there.
    type_text(&mut rt, " Use the staging config.");
    assert!(rt.state.draft.text.ends_with("reports what it finds. Use the staging config."), "{:?}", rt.state.draft.text);

    // The first message becomes the goal; the home now shows it and offers the goal's prompts.
    // Replace the filled text the way a person would: select it all and type over it.
    click(&mut rt, "composer-input");
    rt.key(rune::KeyEvent { key: rune::Key::Command('a'), mods: rune::Mods { cmd: true, ..rune::Mods::default() } });
    type_text(&mut rt, "Ship the new checkout flow. What should we decide before we start?");
    enter(&mut rt);
    pump_until(&mut rt, 10.0, "the message", |rt| rt.state.view().is_some_and(|v| v.conv.iter().any(|e| matches!(e.body, loom_core::model::ConvBody::User { .. }))));
    pump_until(&mut rt, 10.0, "the goal", |rt| rt.state.project().is_some_and(|p| p.goal == "Ship the new checkout flow. What should we decide before we start?"));
    let saved = loom_core::store::Store::new(&f.home).load_project("demo").unwrap();
    assert_eq!(saved.goal, "Ship the new checkout flow. What should we decide before we start?", "on disk too");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[cfg(test)]
fn key_rect(rt: &rune::Runtime<loom_app::state::UiState>, key: &str) -> [f32; 4] {
    rt.elements().into_iter().find(|e| !e.exiting && e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing key {key}")).rect
}

#[test]
fn phase2_tour_guide_strip_zero_cls_dismiss_undo_and_cmd_k_resume() {
    let f = Fake::new("tour-sg1", json!([]));
    let mut rt = f.boot();
    pump_until(&mut rt, 5.0, "empty screen", |rt| has(rt, "empty-tour"));

    // Launch the opt-in Tour sandbox.
    click(&mut rt, "empty-tour");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "tour-guide"), "Guide Strip mounts on Tour launch");
    assert!(has(&rt, "tour-sandbox-pill"), "Persistent Tour sandbox pill mounts");

    // Safeguard 1: advancing through all 8 steps keeps Guide Strip locked at 46 pt and
    // composer eyebrow locked at 20 pt (0 px CLS).
    for step in 0..8 {
        rt.frame(1.0 / 60.0);
        let g = key_rect(&rt, "tour-guide");
        assert!((g[3] - 46.0).abs() < 0.5, "step {step}: guide strip height drifted from 46 pt: {g:?}");
        if has(&rt, "composer-header") {
            let eb = key_rect(&rt, "composer-header");
            assert!((eb[3] - 20.0).abs() < 0.5, "step {step}: composer eyebrow drifted from 20 pt: {eb:?}");
        }
        if has(&rt, "thread-composer-header") {
            let eb = key_rect(&rt, "thread-composer-header");
            assert!((eb[3] - 20.0).abs() < 0.5, "step {step}: thread eyebrow drifted from 20 pt: {eb:?}");
        }
        assert!(!rt.state.overview_open, "step {step}: Guide Strip must never be blocked by a modal Overview sheet");
        if step < 7 {
            click(&mut rt, "tour-guide-next");
        }
    }

    assert!(rt.state.tour_completed.is_empty(), "clicking Next without exercising features must not inflate completion");

    // 1-click dismissal: no confirmation modal, Undo toast appears, prefs persist dismissed flag.
    click(&mut rt, "tour-guide-dismiss");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "tour-guide"), "1-click dismiss hides guide strip immediately");
    assert!(rt.state.confirm.is_none(), "dismissal must never show a confirmation modal");
    assert!(rt.state.toasts.iter().any(|t| t.local_undo == Some(loom_app::state::LocalUndo::ResumeTourGuide)), "Undo toast must appear");
    let prefs = rt.state.prefs();
    assert!(prefs.onboarding_phase2_dismissed);
    let roundtrip: loom_core::model::UiPrefs = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
    assert!(roundtrip.onboarding_phase2_dismissed);
    assert!(roundtrip.last_project.is_none(), "disposable Tour slug must never pollute last_project");

    // Undo restores the Guide Strip immediately.
    click(&mut rt, "undo");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "tour-guide"), "Undo toast restores Guide Strip");

    // Dismiss again, then resume via Cmd+K -> Resume feature guide.
    click(&mut rt, "tour-guide-dismiss");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "tour-guide"));
    rt.key(rune::KeyEvent { key: rune::Key::Command('k'), mods: rune::Mods { cmd: true, ..rune::Mods::default() } });
    rt.frame(1.0 / 60.0);
    type_text(&mut rt, "Resume feature guide");
    rt.frame(1.0 / 60.0);
    enter(&mut rt);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "tour-guide"), "Cmd+K -> Resume feature guide must restore the Guide Strip");

    loom_app::bridge::shutdown(&mut rt.state);
}

#[cfg(test)]
fn assert_tour_steps_5_to_8(rt: &mut rune::Runtime<loom_app::state::UiState>) {
    // Step 5: Review & Land -> blocked before Safeguard confirm, succeeds after confirm.
    rt.update(|s, tx| loom_app::view::tour::go_step(s, 4, tx));
    rt.frame(1.0 / 60.0);
    assert!(has(rt, "tour-sandbox-pill"), "Tour sandbox pill stays visible on Review");
    rt.state.send(loom_core::hub::Command::Merge { slug: loom_core::tour::TOUR_SLUG.into(), tid: loom_core::tour::THREAD_RATE_LIMIT.into(), target: loom_core::hub::MergeTarget::GitHubPr });
    assert!(!rt.state.tour.as_ref().expect("tour active").landed, "Unsettled Advisor safeguard blocks landing");
    rt.state.send(loom_core::hub::Command::UpdateCheck { slug: loom_core::tour::TOUR_SLUG.into(), tid: loom_core::tour::THREAD_RATE_LIMIT.into(), id: 2, patch: loom_core::checks::CheckPatch { text: None, done: Some(true) } });
    rt.state.send(loom_core::hub::Command::Merge { slug: loom_core::tour::TOUR_SLUG.into(), tid: loom_core::tour::THREAD_RATE_LIMIT.into(), target: loom_core::hub::MergeTarget::GitHubPr });
    assert!(rt.state.tour.as_ref().expect("tour active").landed, "Land succeeds once Safeguard is confirmed");

    // Step 7: Simulated Cmd+J bottom terminal uses Replay (zero PTY / zero subprocess PID).
    rt.update(|s, tx| loom_app::view::tour::go_step(s, 6, tx));
    rt.frame(1.0 / 60.0);
    rt.update(|s, tx| {
        let spec = loom_core::runnable::RunSpec { text: "cargo test -p checkout-api rate_limit".into(), stage: false, reason: String::new() };
        loom_app::terminal::run(s, &spec, false, tx);
    });
    rt.frame(1.0 / 60.0);
    let src = rt.state.terminal.source().expect("Tour terminal session mounted");
    assert!(src.pid().is_none(), "Tour terminal must be an in-memory Replay with no live PTY PID");
    assert!(rt.state.tour_completed.contains(&6));

    // Step 6 (Safeguard 9): open Overview via right-rail button, close with Escape, confirm Guide Strip works.
    rt.update(|s, tx| loom_app::view::tour::go_step(s, 5, tx));
    rt.frame(1.0 / 60.0);
    click(rt, "needs-sheet-plan");
    rt.frame(1.0 / 60.0);
    assert!(has(rt, "overview-dialog") && rt.state.tour_completed.contains(&5));
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(rt, "overview-dialog") && has(rt, "tour-guide"));
    click(rt, "tour-guide-next");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.tour.as_ref().expect("tour active").step, 6, "Guide Strip Next works right after closing Overview");

    // Step 8 (Skill/Cite send) completes the remaining step -> full 8/8.
    rt.state.send(loom_core::hub::Command::Send { slug: loom_core::tour::TOUR_SLUG.into(), target: loom_core::model::Target::Coordinator, text: "/second-look check".into(), mode: loom_core::hub::SendMode::Steer });
    assert_eq!(rt.state.tour_completed.len(), 8, "all 8 steps must be completable: {:?}", rt.state.tour_completed);
}

#[test]
fn phase2_tour_sandbox_strict_isolation_and_full_8_step_interactive_flow() {
    let f = Fake::new("tour-sg2", json!([]));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "RealProject", &f.repo);
    let before_branches = git(&f.repo, &["branch", "--list"]);
    let before_worktrees = git(&f.repo, &["worktree", "list"]);

    pump_until(&mut rt, 5.0, "welcome tour button", |rt| has(rt, "welcome-tour"));
    click(&mut rt, "welcome-tour");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.is_tour_active() && text_under(&rt, "tour-sandbox-pill") == loom_core::tour::TOUR_PILL);

    // Pressing '1' on Step 0 before threads exist must NOT answer a hidden Needs-you card.
    rt.key(rune::KeyEvent { key: rune::Key::Text("1".into()), mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.tour.as_ref().unwrap().needs_choice, None);
    assert!(!rt.state.tour_completed.contains(&2));

    // Step 1 & Step 2: Send pre-filled goal and open a parallel Tour thread.
    click(&mut rt, "composer-send");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.view().unwrap().threads.len(), 2);
    rt.state.open_thread(loom_core::tour::THREAD_RATE_LIMIT);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.tour_completed.contains(&1));

    // Pressing '1' on Step 4 or Step 3 must NOT silently answer Needs-you; clicking does.
    rt.update(|s, tx| loom_app::view::tour::go_step(s, 3, tx));
    rt.frame(1.0 / 60.0);
    rt.key(rune::KeyEvent { key: rune::Key::Text("1".into()), mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.tour.as_ref().unwrap().needs_choice, None);
    rt.update(|s, tx| loom_app::view::tour::go_step(s, 2, tx));
    rt.frame(1.0 / 60.0);
    rt.key(rune::KeyEvent { key: rune::Key::Text("1".into()), mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.tour.as_ref().unwrap().needs_choice, None);
    click(&mut rt, "needs-answer:t-0002:0");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.tour.as_ref().unwrap().needs_choice, Some(0));

    assert_tour_steps_5_to_8(&mut rt);

    // Unhandled project actions give clear sandbox feedback; Delete/Archive cleanly exit Tour.
    rt.state.send(loom_core::hub::Command::Pause { slug: loom_core::tour::TOUR_SLUG.into() });
    assert!(rt.state.toasts.iter().any(|t| t.text.contains("simulated only")));
    rt.state.send(loom_core::hub::Command::Delete { slug: loom_core::tour::TOUR_SLUG.into(), remove_worktrees: false, skip_teardown: false });
    assert!(!rt.state.is_tour_active(), "Delete on Tour project must exit the disposable sandbox");
    assert!(rt.state.toasts.iter().any(|t| t.text.contains("Exited disposable Tour sandbox")));

    // Safeguard 5 & Safeguard 2: reserved slug and zero side effects.
    create_project(&mut rt, loom_core::tour::TOUR_NAME);
    let real_slug = rt.state.project().unwrap().slug.clone();
    assert_ne!(real_slug, loom_core::tour::TOUR_SLUG, "Store::free_slug must reserve TOUR_SLUG");
    assert!(!rt.state.is_tour_slug(&real_slug) && !rt.state.is_tour_slug(loom_core::tour::TOUR_SLUG));
    assert!(f.calls().is_empty(), "Tour sandbox spawned pi processes: {:?}", f.calls());
    assert!(!f.home.join("projects").join(loom_core::tour::TOUR_SLUG).exists());
    assert_eq!(git(&f.repo, &["branch", "--list"]), before_branches);
    assert_eq!(git(&f.repo, &["worktree", "list"]), before_worktrees);

    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn phase2_tour_reduced_motion_and_single_focal_strand() {
    let f = Fake::new("tour-sg3", json!([]));
    let mut rt = f.boot();
    pump_until(&mut rt, 5.0, "empty screen", |rt| has(rt, "empty-tour"));
    click(&mut rt, "empty-tour");
    rt.update(|s, tx| loom_app::view::tour::go_step(s, 1, tx)); // Step 2: Working thread
    rt.frame(1.0 / 60.0);
    assert!(loom_app::scope::animating(&rt.state), "Working thread Strand moves when Reduce Motion is off");

    // Safeguard 3: with Reduce Motion on, scope::animating returns false and clock is None.
    rt.state.motion.force_reduced = true;
    rt.frame(1.0 / 60.0);
    assert!(!loom_app::scope::animating(&rt.state), "Reduce Motion must freeze thread Strand");
    assert!(loom_app::scope::clock(&rt.state).is_none(), "Reduce Motion must freeze scope clock");

    // Also check Coordinator braided Strand under Reduce Motion.
    rt.update(|s, tx| loom_app::view::tour::go_step(s, 2, tx));
    rt.frame(1.0 / 60.0);
    assert!(!loom_app::scope::animating(&rt.state), "Reduce Motion must freeze Coordinator braided Strand");
    // Single Focal Strand: only composer-scope mounts on Coordinator; no thread-composer-scope or sidebar strand.
    assert!(has(&rt, "composer-scope"));
    assert!(!has(&rt, "thread-composer-scope"));

    loom_app::bridge::shutdown(&mut rt.state);
}

fn assert_real_drafts_restored(rt: &rune::Runtime<loom_app::state::UiState>, real_slug: &str) {
    assert_eq!(rt.state.draft.text, "Real unsent coordinator draft");
    assert_eq!(rt.state.draft_pastes.len(), 1);
    assert_eq!(rt.state.draft_images.len(), 1);
    assert_eq!(rt.state.thread_draft.text, "Real thread follow-up", "real thread draft must survive tour round-trip");
    assert_eq!(rt.state.thread_draft_for, Some((real_slug.to_owned(), "t-0001".into())));
    assert_eq!(rt.state.thread_draft_pastes.len(), 1);
    assert_eq!(rt.state.thread_draft_images.len(), 1);
}

#[test]
fn a_late_answer_to_opening_a_project_does_not_close_the_tour() {
    let f = Fake::new("tour-late-open", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    // Pick the project, then start the tour before the hub has answered.
    rt.update(|s, tx| {
        s.select_project("demo");
        loom_app::view::tour::open(s, tx);
    });
    pump_until(&mut rt, 10.0, "the hub's answer", |rt| rt.state.pending_project_opens.is_empty());
    assert!(rt.state.is_tour_active(), "the tour stays open");
    assert_eq!(rt.state.draft.text, loom_core::tour::PREFILL_GOAL);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn phase2_tour_preserves_real_draft_and_never_leaks_prefill() {
    let f = Fake::new("tour-sg6", json!([]));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "RealProject", &f.repo);
    pump_until(&mut rt, 5.0, "welcome tour button", |rt| has(rt, "welcome-tour"));

    // Populate real unsent coordinator AND thread drafts (with pastes and images) and close the rail.
    rt.state.inspector.set_open(false);
    let real_slug = rt.state.current.clone().unwrap();
    rt.state.draft = rune::TextEdit::new("Real unsent coordinator draft");
    rt.state.draft_pastes.push(loom_app::compose::PasteChunk::new(1, "pasted log"));
    rt.state.draft_images.push(std::path::PathBuf::from("/tmp/real-attachment.png"));
    rt.state.thread_draft = rune::TextEdit::new("Real thread follow-up");
    rt.state.thread_draft_for = Some((real_slug.clone(), "t-0001".into()));
    rt.state.thread_draft_pastes.push(loom_app::compose::PasteChunk::new(2, "thread paste"));
    rt.state.thread_draft_images.push(std::path::PathBuf::from("/tmp/thread-shot.png"));
    rt.frame(1.0 / 60.0);

    // Entering Tour stashes both real drafts, fills PREFILL_GOAL in Tour, and never leaks tour text to state.json.
    click(&mut rt, "welcome-tour");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.draft.text, loom_core::tour::PREFILL_GOAL);
    assert!(rt.state.draft_pastes.is_empty() && rt.state.draft_images.is_empty());
    assert!(rt.state.thread_draft.text.is_empty() && rt.state.thread_draft_pastes.is_empty() && rt.state.thread_draft_images.is_empty());
    rt.update(|s, tx| loom_app::view::tour::go_step(s, 1, tx));
    rt.state.thread_draft = rune::TextEdit::new("Tour thread text");
    rt.frame(1.0 / 60.0);
    let mid_prefs = rt.state.prefs();
    assert!(rt.state.inspector.is_open() && !mid_prefs.inspector_open);
    assert_eq!(mid_prefs.drafts.coordinator, "Real unsent coordinator draft");
    assert_eq!(mid_prefs.drafts.threads.get(&real_slug).and_then(|m| m.get("t-0001")).map(String::as_str), Some("Real thread follow-up"));
    assert!(!mid_prefs.drafts.threads.contains_key(loom_core::tour::TOUR_SLUG));

    assert!(!rt.state.terminal.open);
    rt.update(|s, tx| loom_app::view::tour::go_step(s, 6, tx));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.terminal.open && !rt.state.prefs().terminal_open);

    rt.state.select_project(&real_slug);
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.terminal.open && !rt.state.inspector.is_open());
    assert_real_drafts_restored(&rt, &real_slug);
    assert!(!rt.state.thread_drafts.keys().any(|(sl, _)| sl == loom_core::tour::TOUR_SLUG));

    rt.state.select_project(loom_core::tour::TOUR_SLUG);
    rt.update(|s, tx| loom_app::view::tour::go_step(s, 1, tx));
    rt.state.thread_draft = rune::TextEdit::new("Tour thread text 2");
    rt.frame(1.0 / 60.0);
    rt.update(loom_app::view::tour::exit);
    rt.frame(1.0 / 60.0);
    assert_real_drafts_restored(&rt, &real_slug);

    // Empty real draft + Delete / ProjectOpened leaving Tour never leaks PREFILL_GOAL.
    rt.state.draft.clear(); rt.state.draft_pastes.clear(); rt.state.draft_images.clear();
    pump_until(&mut rt, 5.0, "the tour button again", |rt| has(rt, "welcome-tour"));
    click(&mut rt, "welcome-tour");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.draft.text, loom_core::tour::PREFILL_GOAL);
    assert!(rt.state.prefs().drafts.coordinator.is_empty());
    rt.state.send(loom_core::hub::Command::Delete { slug: loom_core::tour::TOUR_SLUG.into(), remove_worktrees: false, skip_teardown: false });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.draft.text.is_empty());
    pump_until(&mut rt, 5.0, "the tour button again", |rt| has(rt, "welcome-tour"));
    click(&mut rt, "welcome-tour");
    rt.frame(1.0 / 60.0);
    create_project(&mut rt, "BrandNew");
    pump_until(&mut rt, 5.0, "brandnew opened", |rt| rt.state.current.as_deref() == Some("brandnew"));
    assert!(rt.state.draft.text.is_empty(), "ProjectOpened leaving Tour must clear PREFILL_GOAL");

    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn phase2_tour_refuses_to_hijack_preexisting_non_tour_project() {
    let f = Fake::new("tour-sg7", json!([]));
    let mut rt = f.boot();
    pump_until(&mut rt, 5.0, "empty screen", |rt| has(rt, "empty-tour"));

    // Simulate a pre-existing real project (is_tour: false) holding TOUR_SLUG.
    let mut real = loom_core::model::Project { id: "p-pre-ui".into(), slug: loom_core::tour::TOUR_SLUG.into(), name: "Pre-existing real".into(), status: loom_core::model::ProjectStatus::Active, is_tour: false, ..Default::default() };
    real.goal = "Real production goal".into();
    rt.state.projects.push(real);
    rt.state.views.entry(loom_core::tour::TOUR_SLUG.into()).or_default().instructions = "keep-me".into();
    rt.state.current = Some(loom_core::tour::TOUR_SLUG.into());
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.is_tour_slug(loom_core::tour::TOUR_SLUG));

    // Attempting to open Tour must refuse rather than clobbering or hijacking the real project.
    rt.update(loom_app::view::tour::open);
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.is_tour_active(), "Tour must refuse to open when a non-tour project holds TOUR_SLUG");
    assert!(!rt.state.is_tour_slug(loom_core::tour::TOUR_SLUG), "real project slug must never flip to is_tour_slug");
    assert_eq!(rt.state.projects.iter().filter(|p| p.slug == loom_core::tour::TOUR_SLUG).count(), 1, "no duplicate project inserted");
    assert_eq!(rt.state.views[loom_core::tour::TOUR_SLUG].instructions, "keep-me", "real ProjectView must stay untouched");
    assert!(rt.state.toasts.iter().any(|t| t.text.contains("Cannot open Tour sandbox")));

    loom_app::bridge::shutdown(&mut rt.state);
}
