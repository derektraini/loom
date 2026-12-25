//! Phase 3 lane B driven flows: the real app, headless, with a real hub and the fake CLI.
//! Review safeguards and merge gates, diff comments, Advisor, Auto-pilot, and PRs.

mod common;
use common::*;
use loom_app::state::{OverviewTab, Screen, SettingsTab, UiState};
use loom_core::hub::Command;
use loom_core::model::{StateKind, ThreadState};
use rune::Runtime;
use serde_json::json;

fn build_rules() -> serde_json::Value {
    json!([
        coord("build", "Started **Build it**.", json!([{"type": "start_thread", "title": "Build it", "prompt": "turn one", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "turn one"}, "script": [{"fs": {"write": "a.txt", "content": "one\ntwo\nthree\n"}}, {"git_commit": "one"}, {"report": {"status": "done", "summary": "Did turn one"}}]},
    ])
}

/// Open t-0001's Review page from its card.
fn open_review(rt: &mut Runtime<UiState>) {
    click(rt, "thread-card:t-0001");
    pump_until(rt, 5.0, "the thread", |rt| has(rt, "thread-review"));
    click(rt, "thread-review");
    pump_until(rt, 10.0, "the review page", |rt| has(rt, "review-merge") && has(rt, "review-diff"));
}

#[cfg(test)]
fn rect_of(rt: &Runtime<UiState>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key}"))
        .rect
}

fn btn_disabled(rt: &Runtime<UiState>, key: &str) -> bool {
    rt.elements().iter().any(|e| e.key.as_deref() == Some(key) && !e.focusable)
}

fn click_check_menu(rt: &mut Runtime<UiState>, id: u32, action: &str) {
    let menu = format!("check:{id}:menu");
    let item = format!("check:{id}:menu-{action}");
    click(rt, &menu);
    pump_until(rt, 5.0, "row menu open", |rt| has(rt, &item));
    click(rt, &item);
}

#[test]
fn the_review_page_holds_the_merge_until_every_check_is_done_and_the_context_tab_has_no_list() {
    let f = Fake::new("q4-guard-ui", build_rules());
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "ready", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::ReadyForReview));

    rt.update(|s, _| s.open_overview(OverviewTab::Context));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "context") && !has(&rt, "todos") && !has(&rt, "review-checks"));
    rt.update(|s, _| s.overview_open = false);
    pump_until(&mut rt, 5.0, "the Overview sheet closed", |rt| !has(rt, "overview-dialog"));

    open_review(&mut rt);
    assert!(!has(&rt, "review-checks") && has(&rt, "review-safeguards") && !btn_disabled(&rt, "review-merge"));
    click(&mut rt, "review-safeguards");
    pump_until(&mut rt, 5.0, "safeguards popover", |rt| has(rt, "review-safeguards-popover") && has(rt, "review-checks-empty"));
    assert_eq!(text_under(&rt, "review-checks-count"), "No safeguards");

    click(&mut rt, "review-check-input");
    type_text(&mut rt, "Add a regression test");
    click(&mut rt, "review-check-add");
    pump_until(&mut rt, 5.0, "the first safeguard inline", |rt| has(rt, "review-checks") && has(rt, "check:1"));
    click(&mut rt, "review-check-input");
    type_text(&mut rt, "Update the changelog");
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "the second safeguard", |rt| has(rt, "check:2"));
    assert_eq!(text_under(&rt, "review-checks-count"), "0 of 2 verified");
    assert!(inside(&rt, "review-checks", "review-check-list") && has(&rt, "review-ask-verify"));

    click_check_menu(&mut rt, 2, "confirm");
    pump_until(&mut rt, 5.0, "one verified", |rt| text_under(rt, "review-checks-count") == "1 of 2 verified");
    assert!(btn_disabled(&rt, "review-merge"));
    let base_before = git(&f.repo, &["rev-parse", "main"]);
    click(&mut rt, "review-merge");
    rt.state.send(Command::Merge { slug: "demo".into(), tid: "t-0001".into(), target: loom_core::hub::MergeTarget::LocalOnly });
    pump_until(&mut rt, 5.0, "the hub's refusal", |rt| rt.state.toasts.iter().any(|t| t.text == "Merge waits for 1 safeguard: \"Add a regression test\"."));
    assert_eq!(git(&f.repo, &["rev-parse", "main"]), base_before);
    assert_eq!(rt.state.thread("t-0001").unwrap().state.kind(), StateKind::ReadyForReview);

    click_check_menu(&mut rt, 2, "remove");
    assert!(rt.state.confirm.is_none());
    pump_until(&mut rt, 5.0, "removed, with Undo", |rt| !has(rt, "check:2") && has(rt, "undo"));
    assert_eq!(text_under(&rt, "review-checks-count"), "0 of 1 verified");
    click(&mut rt, "undo");
    pump_until(&mut rt, 5.0, "put back, still confirmed", |rt| has(rt, "check:2") && text_under(rt, "review-checks-count") == "1 of 2 verified");
    click_check_menu(&mut rt, 2, "remove");
    pump_until(&mut rt, 5.0, "removed", |rt| !has(rt, "check:2"));
    click_check_menu(&mut rt, 1, "confirm");
    pump_until(&mut rt, 5.0, "unblocked", |rt| !btn_disabled(rt, "review-merge"));
    assert!(!has(&rt, "review-ask-verify") && !has(&rt, "review-checks") && text_under(&rt, "review-safeguards-count") == "1/1" && rt.state.screen == Screen::Review);
    click(&mut rt, "review-merge");
    pump_until(&mut rt, 15.0, "merged", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Resolved));
    assert!(f.repo.join("a.txt").exists());
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn add_as_merge_check_on_a_diff_comment_links_to_it_and_keeps_the_comment() {
    let f = Fake::new("q4-makecheck", build_rules());
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "ready", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::ReadyForReview));
    rt.state.send(Command::Comment { slug: "demo".into(), tid: "t-0001".into(), op: loom_core::comments::CommentOp::Add { path: "a.txt".into(), side: loom_core::comments::Side::New, line: 2, end_line: 3, line_text: "two".into(), text: "Explain why two comes after one.".into() } });
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "the thread", |rt| has(rt, "thread-review"));
    click(&mut rt, "thread-review");
    pump_until(&mut rt, 10.0, "the comment", |rt| has(rt, "comment:1:check"));
    assert_eq!(text_under(&rt, "comment:1:check"), "Add as safeguard");
    click(&mut rt, "comment:1:check");
    pump_until(&mut rt, 5.0, "the safeguard", |rt| rt.state.checks("t-0001").len() == 1 && has(rt, "check:1:ref"));
    assert!(rt.state.toasts.iter().any(|t| t.text == "Added a merge check from the comment on a.txt:2-3."));
    let check = rt.state.checks("t-0001")[0].clone();
    assert_eq!(check.text, "Explain why two comes after one.");
    assert_eq!(check.source.as_ref().unwrap().reference(), "a.txt:2-3");
    assert_eq!(text_under(&rt, "check:1:ref"), "from the comment on a.txt:2-3");
    // The comment stays, and its button now says it is linked.
    assert!(has(&rt, "comment:1"), "the comment is kept");
    pump_until(&mut rt, 5.0, "linked", |rt| text_under(rt, "comment:1:check") == "Safeguard added");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_coordinators_add_safeguards_adds_directly_with_a_receipt_and_undo() {
    let mut rules = build_rules();
    rules.as_array_mut().unwrap().push(coord("before merging", "Added three safeguards.", json!([{"type": "add_safeguards", "thread": "t-0001", "safeguards": [
        {"text": "Add a regression test"},
        {"text": "Update the changelog"},
        {"text": "Ask design about the empty state"}
    ]}])));
    let f = Fake::new("q4-suggest-ui", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "ready", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::ReadyForReview));
    send_message(&mut rt, "What should we do before merging?");
    pump_until(&mut rt, 20.0, "the receipt", |rt| rt.state.view().is_some_and(|v| v.conv.iter().any(|e| matches!(e.body, loom_core::model::ConvBody::SafeguardsReceipt(_)))));
    let n = rt.state.view().unwrap().conv.iter().find(|e| matches!(e.body, loom_core::model::ConvBody::SafeguardsReceipt(_))).unwrap().n;
    pump_until(&mut rt, 5.0, "the receipt on screen", |rt| has(rt, &format!("safeguards-receipt:{n}:undo")));
    let row_text = text_under(&rt, &format!("entry:{n}"));
    assert!(row_text.contains("Added 3 safeguards to") && row_text.contains("Build it"), "the receipt names the thread by its title: {row_text}");
    assert!(!row_text.contains("t-0001"), "{row_text}");
    assert_eq!(rt.state.checks("t-0001").len(), 3, "safeguards are added directly without an accept card");

    click(&mut rt, &format!("safeguards-receipt:{n}:undo"));
    pump_until(&mut rt, 5.0, "undone", |rt| rt.state.checks("t-0001").is_empty() && has(rt, &format!("safeguards-receipt:{n}:undone")));
    assert!(!has(&rt, &format!("safeguards-receipt:{n}:undo")), "Undo disappears once undone");
    loom_app::bridge::shutdown(&mut rt.state);
}

// ---- Q5: project icons and the notification path -------------------------------------------

/// The drawn icon under `ancestor`, by its name (the canvas is labelled, hidden from AT).
fn icon_under(rt: &Runtime<UiState>, ancestor: &str) -> Option<String> {
    let els = rt.elements();
    let a = els.iter().find(|e| e.key.as_deref() == Some(ancestor))?;
    let prefix = a.path.clone();
    els.iter()
        .filter(|e| e.path.starts_with(&prefix))
        .filter_map(|e| e.label.clone())
        .find(|l| loom_core::icons::SYMBOLS.iter().any(|s| l.starts_with(&format!("{}, ", s.name))))
}

fn open_settings(rt: &mut Runtime<UiState>) {
    click(rt, "settings-open");
    pump_until(rt, 5.0, "settings", |rt| rt.state.screen == Screen::Settings && has(rt, "settings-icon"));
}

/// Open Loom Settings (app-wide) from the sidebar, on General, where the notification test is.
fn open_loom_settings(rt: &mut Runtime<UiState>) {
    click(rt, "sidebar-loom-settings");
    pump_until(rt, 5.0, "Loom Settings", |rt| rt.state.screen == Screen::LoomSettings && has(rt, "settings-notify-test"));
}

/// Open the Overview sheet on its Plan tab and wait for its project icon.
fn show_overview_icon(rt: &mut Runtime<UiState>) {
    rt.update(|s, _| s.open_overview(OverviewTab::Plan));
    pump_until(rt, 5.0, "the Overview sheet", |rt| has(rt, "overview-icon"));
}

/// Close the Overview sheet.
fn hide_overview(rt: &mut Runtime<UiState>) {
    rt.update(|s, _| s.overview_open = false);
    pump_until(rt, 5.0, "the Overview sheet closed", |rt| !has(rt, "overview-icon"));
}

#[test]
fn the_icon_picker_sets_a_project_icon_shown_in_the_sidebar_and_overview_and_kept_across_a_relaunch() {
    let f = Fake::new("q5-icons", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    // Never chosen: the default symbol + tint, in the sidebar row and the Overview.
    assert_eq!(rt.state.project().unwrap().icon, "");
    assert_eq!(icon_under(&rt, "project-icon:demo").as_deref(), Some("Layers, Indigo"));
    assert!(inside(&rt, "project:demo", "project-icon:demo"), "the icon sits in the project's own row");
    let row_h = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("project:demo")).unwrap().rect[3];
    // The Overview is a sheet: open it on its Threads tab to read its icon, then close it.
    show_overview_icon(&mut rt);
    assert_eq!(icon_under(&rt, "overview-icon").as_deref(), Some("Layers, Indigo"));
    hide_overview(&mut rt);

    open_settings(&mut rt);
    assert!(text_under(&rt, "settings-icon-current").contains("Layers, Indigo"));

    // Open the Claude Duet-style Customize Project modal from Project Settings > General.
    click(&mut rt, "settings-icon-customize");
    pump_until(&mut rt, 5.0, "customize modal open", |rt| has(rt, "customize-symbols") && has(rt, "customize-colors"));

    // Every one of the 32 curated symbols and 10 curated OKLCH tints is offered (no Letter/Dither tabs).
    for sym in loom_core::icons::SYMBOLS {
        let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(&format!("customize-symbol:{}", sym.id))).unwrap_or_else(|| panic!("no symbol for {}", sym.id));
        assert_eq!(e.label.as_deref(), Some(sym.name));
        assert_eq!(e.role, "radio");
    }
    for tint in loom_core::icons::TINTS {
        let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(&format!("customize-color:{}", tint.id))).unwrap_or_else(|| panic!("no color for {}", tint.id));
        assert_eq!(e.label.as_deref(), Some(tint.name));
        assert_eq!(e.role, "radio");
    }

    // Choose Terminal + Teal and Save.
    click(&mut rt, "customize-symbol:terminal");
    click(&mut rt, "customize-color:teal");
    click(&mut rt, "customize-save");
    pump_until(&mut rt, 5.0, "terminal teal stored", |rt| rt.state.project().is_some_and(|p| p.icon == "glyph-terminal:teal") && f.home.join("projects/demo/project.json").exists() && std::fs::read_to_string(f.home.join("projects/demo/project.json")).unwrap().contains("\"glyph-terminal:teal\""));
    assert!(text_under(&rt, "settings-icon-current").contains("Terminal, Teal"));
    click(&mut rt, "settings-back");
    pump_until(&mut rt, 5.0, "main screen", |rt| rt.state.screen == Screen::Main && has(rt, "project-icon:demo"));
    assert_eq!(icon_under(&rt, "project-icon:demo").as_deref(), Some("Terminal, Teal"));
    show_overview_icon(&mut rt);
    assert_eq!(icon_under(&rt, "overview-icon").as_deref(), Some("Terminal, Teal"));
    let ov = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("overview-icon")).unwrap();
    assert_eq!(ov.label.as_deref(), Some("Demo icon: Terminal, Teal"));
    let row_after = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("project:demo")).unwrap().rect[3];
    assert_eq!(row_h, row_after, "the icon never changes the row's height");
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);

    // Relaunch: the choice is still there, read back from project.json.
    let mut rt = f.boot();
    pump_until(&mut rt, 10.0, "the project after relaunch", |rt| has(rt, "project-icon:demo"));
    assert_eq!(rt.state.projects.iter().find(|p| p.slug == "demo").unwrap().icon, "glyph-terminal:teal");
    assert_eq!(icon_under(&rt, "project-icon:demo").as_deref(), Some("Terminal, Teal"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn send_test_notification_posts_one_labelled_test_whatever_the_focus_or_says_it_cannot() {
    use loom_app::notify::{Recorder, TEST_TITLE};
    use std::sync::Arc;
    let f = Fake::new("q5-notify", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    open_loom_settings(&mut rt);

    // This test binary is not the bundled app: the real path says so in place and posts nothing.
    reveal(&mut rt, "settings-notify-test");
    assert!(!has(&rt, "settings-notify-result"));
    click(&mut rt, "settings-notify-test");
    pump_until(&mut rt, 2.0, "the result", |rt| has(rt, "settings-notify-result"));
    assert!(text_under(&rt, "settings-notify-result").starts_with("Notifications are not available in this build."), "{}", text_under(&rt, "settings-notify-result"));

    // Unavailable through the seam: the same words, nothing recorded.
    let off = Arc::new(Recorder::new(false));
    rt.state.poster = off.clone();
    rt.state.notify_test = None;
    click(&mut rt, "settings-notify-test");
    pump_until(&mut rt, 2.0, "the result", |rt| has(rt, "settings-notify-result"));
    assert!(text_under(&rt, "settings-notify-result").contains("Only the bundled Loom.app can post them"));
    assert!(off.posted().is_empty());

    // Available, with Loom in front: the test still posts, exactly once, clearly labelled.
    let on = Arc::new(Recorder::new(true));
    assert!(on.focused);
    rt.state.poster = on.clone();
    click(&mut rt, "settings-notify-test");
    pump_until(&mut rt, 2.0, "sent", |rt| text_under(rt, "settings-notify-result").starts_with("Sent."));
    let posted = on.posted();
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].title, TEST_TITLE);
    assert!(posted[0].body.starts_with("This is only a test."));
    assert!(text_under(&rt, "settings-notify-result").contains("choose Allow"));

    // A real notification keeps today's rule: skipped while Loom is in front, posted when not.
    let slug = rt.state.current.clone().unwrap();
    loom_app::bridge::notify(&mut rt.state, &slug, loom_core::model::NotifyKind::Parked, "Fix tests", "Parked on a usage limit.");
    assert_eq!(on.posted().len(), 1, "nothing while focused");
    let away = Arc::new(Recorder { focused: false, ..Recorder::new(true) });
    rt.state.poster = away.clone();
    loom_app::bridge::notify(&mut rt.state, &slug, loom_core::model::NotifyKind::Parked, "Fix tests", "Parked on a usage limit.");
    loom_app::bridge::notify(&mut rt.state, &slug, loom_core::model::NotifyKind::Turn, "Fix tests", "Did a turn.");
    let p = away.posted();
    assert_eq!(p.len(), 1, "a park posts; an ordinary turn does not by default");
    assert_eq!((p[0].title.as_str(), p[0].body.as_str()), ("Fix tests", "Parked on a usage limit."));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn settings_shows_the_notification_permission_and_follows_a_change() {
    use loom_app::notify::{Permission, Recorder};
    use std::sync::Arc;
    let f = Fake::new("notify-permission", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");

    // Nothing is read before Settings opens.
    let denied = Arc::new(Recorder { permission: Permission::Denied, ..Recorder::new(true) });
    rt.state.poster = denied.clone();
    pump_until(&mut rt, 1.0, "a few frames", |rt| rt.state.clock > 0.2);
    assert_eq!(rt.state.notify_permission, None, "read only while Settings shows");

    // Opening Loom Settings reads it once, without posting, and says it is off with the way out.
    open_loom_settings(&mut rt);
    reveal(&mut rt, "settings-notify-test");
    pump_until(&mut rt, 2.0, "the permission", |rt| has(rt, "settings-notify-permission"));
    assert!(text_under(&rt, "settings-notify-permission").starts_with("Notifications from Loom are off."), "{}", text_under(&rt, "settings-notify-permission"));
    assert!(denied.posted().is_empty(), "reading the permission posts nothing");
    reveal(&mut rt, "settings-notify-open-system");
    click(&mut rt, "settings-notify-open-system");
    pump_until(&mut rt, 2.0, "the toast", |rt| rt.state.toasts.iter().any(|t| t.text.contains("Opening Notifications in System Settings")));

    // Turned on in System Settings: Settings follows within the recheck, and the button goes.
    let allowed = Arc::new(Recorder { permission: Permission::Allowed, ..Recorder::new(true) });
    rt.state.poster = allowed;
    pump_until(&mut rt, 10.0, "allowed", |rt| text_under(rt, "settings-notify-permission") == "macOS lets Loom send notifications.");
    assert!(!has(&rt, "settings-notify-open-system"));

    // Not asked yet: the line says what to do; a build that cannot post says that.
    rt.state.poster = Arc::new(Recorder::new(true));
    rt.state.permission_checked_at = None;
    pump_until(&mut rt, 2.0, "not asked", |rt| text_under(rt, "settings-notify-permission").starts_with("macOS has not asked yet."));
    rt.state.poster = Arc::new(Recorder::new(false));
    rt.state.permission_checked_at = None;
    pump_until(&mut rt, 2.0, "unavailable", |rt| text_under(rt, "settings-notify-permission").starts_with("This build cannot send notifications."));
    loom_app::bridge::shutdown(&mut rt.state);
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
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

#[cfg(test)]
/// The Merge button as the user meets it: its words, its tooltip, and whether it can be pressed.
fn merge_button(rt: &Runtime<UiState>) -> (String, String, bool) {
    let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("review-merge") && !e.exiting).expect("the Merge button");
    (text_under(rt, "review-merge").trim().to_owned(), e.help.unwrap_or_default(), e.focusable)
}

#[test]
fn merge_names_the_open_pull_request_and_is_held_for_a_draft_or_uncommitted_changes() {
    // No pull request: explicit local merge beside Open PR (Option B).
    let rt = scene("review-pr");
    let (label, help, live) = merge_button(&rt);
    assert_eq!((label.as_str(), live), ("Merge locally", true));
    assert!(help.contains("locally"), "{help}");
    assert_eq!(text_under(&rt, "review-open-pr").trim(), "Open PR");

    // An open PR: the same button merges it on GitHub, and the main checkout's state
    // (the local merge's blocker) neither holds it nor shows its banner.
    let mut rt = scene("review-pr-merge");
    let (label, help, live) = merge_button(&rt);
    assert_eq!((label.as_str(), live), ("Merge PR #42", true));
    assert!(help.contains("on GitHub") && help.contains("fast-forward"), "{help}");
    rt.update(|s, _| s.review.as_mut().unwrap().blocker = Some("The repository is on `feature`, not `main`.".into()));
    rt.frame(1.0 / 60.0);
    assert!(merge_button(&rt).2 && !has(&rt, "review-blocker"), "the checkout's branch does not hold a remote merge");

    // Uncommitted changes in the thread hold it, said in the tooltip.
    rt.update(|s, _| s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap().git.dirty = true);
    rt.frame(1.0 / 60.0);
    let (_, help, live) = merge_button(&rt);
    assert!(!live && help.contains("uncommitted changes"), "{help}");

    // Pull requests turned off: back to the local merge, held by the blocker again.
    rt.update(|s, _| {
        s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap().git.dirty = false;
        let slug = s.current.clone().unwrap();
        s.projects.iter_mut().find(|p| p.slug == slug).unwrap().pull_requests = Some(false);
    });
    rt.frame(1.0 / 60.0);
    let (label, _, live) = merge_button(&rt);
    assert_eq!((label.as_str(), live), ("Merge locally", false));
    assert!(has(&rt, "review-blocker"));

    // A draft: named, and held until it is ready for review.
    let rt = scene("review-pr-draft");
    let (label, help, live) = merge_button(&rt);
    assert_eq!((label.as_str(), live), ("Merge PR #42", false));
    assert!(help.contains("is a draft"), "{help}");
}

#[test]
fn a_pull_request_merged_on_github_turns_merge_into_mark_merged_and_never_a_local_merge() {
    // GitHub already merged it: the button only marks the thread merged and fast-forwards the
    // base (the hub never merges it again), so it says so, and the main checkout's state neither
    // holds it nor shows the local merge's banner.
    let mut rt = scene("review-pr-merged");
    let (label, help, live) = merge_button(&rt);
    assert_eq!((label.as_str(), live), ("Mark merged", true));
    assert_eq!(help, "Pull request #42 is already merged on GitHub. Mark this thread merged and fast-forward your local main when it is clean. Nothing is merged again.");
    assert!(text_under(&rt, "review-pr").contains("PR #42 merged"));
    assert!(!has(&rt, "review-open-pr"), "there is nothing to push to a merged pull request");
    // Copying a local merge command (in the overflow menu) would merge it a second time by hand.
    click(&mut rt, "review-menu");
    pump_until(&mut rt, 5.0, "overflow menu", |rt| has(rt, "review-copy"));
    let copy = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("review-copy") && !e.exiting).expect("Copy merge command");
    assert!(!copy.focusable && copy.help.as_deref().unwrap_or("").contains("Pull request #42 is already merged on GitHub. A local merge would merge it again."));
    rt.update(|s, _| s.open_menu = None);
    rt.frame(1.0 / 60.0);
    rt.update(|s, _| s.review.as_mut().unwrap().blocker = Some("The repository has uncommitted changes.".into()));
    rt.frame(1.0 / 60.0);
    assert!(merge_button(&rt).2 && !has(&rt, "review-blocker"), "the checkout's state does not hold it");

    // Uncommitted changes in the thread hold it: GitHub does not have them.
    rt.update(|s, _| s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap().git.dirty = true);
    rt.frame(1.0 / 60.0);
    let (label, help, live) = merge_button(&rt);
    assert!(label == "Mark merged" && !live && help.contains("uncommitted changes"), "{label}: {help}");

    // Pull requests turned off: Loom asks nothing of GitHub, so the button waits for them, and
    // the local merge is not offered in its place.
    rt.update(|s, _| {
        s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap().git.dirty = false;
        let slug = s.current.clone().unwrap();
        s.projects.iter_mut().find(|p| p.slug == slug).unwrap().pull_requests = Some(false);
    });
    rt.frame(1.0 / 60.0);
    let (label, help, live) = merge_button(&rt);
    assert_eq!((label.as_str(), live), ("Mark merged", false));
    assert_eq!(help, "Pull request #42 is already merged on GitHub. Turn on Pull requests in Settings to mark this thread merged.");
    assert!(!has(&rt, "review-blocker"));
}

#[test]
fn review_lists_skipped_tests_without_holding_the_merge_and_hides_the_card_when_there_are_none() {
    let mut rt = scene("review-silenced");
    assert!(has(&rt, "review-silenced") && inside(&rt, "review", "review-silenced"));
    assert_eq!(text_under(&rt, "review-silenced-title"), "3 existing tests skipped");
    assert!(text_under(&rt, "review-silenced").contains("It does not hold the merge."));
    for (i, want) in ["src/cart/total.test.ts: it.skip(", "src/cart/total.test.ts: xit(", "tests/test_checkout.py: @pytest.mark.xfail("].iter().enumerate() {
        let key = format!("review-silenced:{i}");
        assert!(inside(&rt, "review-silenced-list", &key), "{key} is in the list");
        assert!(text_under(&rt, &key).starts_with(want), "{key}: {}", text_under(&rt, &key));
    }
    // A screen reader hears a named group and list, with each entry as a list item.
    let tree = rt.accessibility_json();
    let group = common::a11y::node(&tree, "review-silenced").expect("the group in the tree");
    assert_eq!((group["role"].as_str(), group["name"].as_str()), (Some("group"), Some("3 existing tests skipped")));
    let list = common::a11y::node(&tree, "review-silenced-list").expect("the list in the tree");
    assert_eq!((list["role"].as_str(), list["name"].as_str()), (Some("list"), Some("Skipped tests")));
    // Informational: the merge stays live.
    assert!(merge_button(&rt).2, "skipped tests do not hold the merge");

    // One finding reads in the singular; none removes the card.
    rt.update(|s, _| s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap().silenced_tests.truncate(1));
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(text_under(&rt, "review-silenced-title"), "1 existing test skipped");
    rt.update(|s, _| s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap().silenced_tests.clear());
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!rt.elements().iter().any(|e| e.key.as_deref() == Some("review-silenced") && !e.exiting), "no findings, no card");
    // The plain review scene never shows it.
    assert!(!has(&scene("review"), "review-silenced"));
}

#[test]
fn review_highlights_modified_existing_tests_collapsible_without_holding_merge() {
    let mut rt = scene("review-modified-tests");
    assert!(has(&rt, "review-modified-tests") && inside(&rt, "review", "review-modified-tests"));
    assert!(text_under(&rt, "review-modified-tests-toggle").contains("Modified existing tests: 3 files"));
    for (i, want) in [
        "tests/checkout_test.py:42 (-3/+1)",
        "crates/loom-core/src/advisor.rs:648 (#[cfg(test)], -4/+2)",
        "src/cart/legacy.spec.ts (deleted test file, -28)",
    ]
    .iter()
    .enumerate()
    {
        let key = format!("review-modified-tests:{i}");
        assert!(inside(&rt, "review-modified-tests-list", &key), "{key} is in the list");
        assert!(text_under(&rt, &key).starts_with(want), "{key}: {}", text_under(&rt, &key));
    }
    // Screen reader hears a named group, toggle button, and list.
    let tree = rt.accessibility_json();
    let group = common::a11y::node(&tree, "review-modified-tests").expect("group in a11y tree");
    assert_eq!((group["role"].as_str(), group["name"].as_str()), (Some("group"), Some("Modified existing tests: 3 files")));
    let list = common::a11y::node(&tree, "review-modified-tests-list").expect("list in a11y tree");
    assert_eq!((list["role"].as_str(), list["name"].as_str()), (Some("list"), Some("Modified existing tests")));
    // Informational: the merge stays live.
    assert!(merge_button(&rt).2, "modified existing tests do not hold the merge");

    // Clicking the toggle collapses the list, and clicking again re-expands it.
    click(&mut rt, "review-modified-tests-toggle");
    assert!(!has(&rt, "review-modified-tests-list"), "toggle collapses details");
    click(&mut rt, "review-modified-tests-toggle");
    assert!(has(&rt, "review-modified-tests-list"), "second toggle re-expands details");

    // Plain review scene never shows the card.
    assert!(!has(&scene("review"), "review-modified-tests"));
}

#[test]
fn review_safeguards_show_status_glyphs_evidence_inline_confirm_and_ask_to_verify() {
    // Mixed scene: 1 verified at head + 1 stale + 1 needs you + 1 failed.
    let mut rt = scene("review-checks");
    assert_eq!(text_under(&rt, "review-checks-count"), "1 of 4 verified");
    assert!(has(&rt, "review-ask-verify"));
    let (label, help, live) = merge_button(&rt);
    assert_eq!((label.as_str(), live), ("Merge locally", false));
    assert!(help.starts_with("Merge waits for 3 safeguards:"), "{help}");
    // Verified row has no inline Confirm; Stale, Needs you, and Failed rows each have inline Confirm.
    assert!(!has(&rt, "check:1:confirm"));
    assert!(has(&rt, "check:2:confirm") && has(&rt, "check:3:confirm") && has(&rt, "check:4:confirm"));
    assert!(text_under(&rt, "check:1:summary").contains("Verified") && text_under(&rt, "check:1:summary").contains("Ran in turn 2") && text_under(&rt, "check:1:ref").contains("src/cart/total.ts:15-16"));
    assert!(text_under(&rt, "check:2:summary").contains("Stale") && text_under(&rt, "check:2:summary").contains("Added by agent"));
    assert!(text_under(&rt, "check:4:summary").contains("Failed") && text_under(&rt, "check:4:summary").contains("Added by Coordinator"));
    // Evidence expands on press into grouped KV pairs and collapses on a second press.
    assert!(!rt.state.expanded_checks.contains(&("t-0001".into(), 2)));
    assert!(!has(&rt, "check:2:kv"));
    click(&mut rt, "check:2:evidence");
    assert!(rt.state.expanded_checks.contains(&("t-0001".into(), 2)));
    let kv = text_under(&rt, "check:2:kv");
    assert!(kv.contains("Invalidation") && kv.contains("Verification") && kv.contains("Evidence & provenance") && kv.contains("touches half-cent rounding"), "{kv}");
    click(&mut rt, "check:2:evidence");
    assert!(!rt.state.expanded_checks.contains(&("t-0001".into(), 2)));
    assert!(!has(&rt, "check:2:kv"));
    // Confirming the 3 unsettled rows collapses inline Safeguards to the green strip chip, enables Merge, and hides Ask to verify.
    click(&mut rt, "check:2:confirm");
    click(&mut rt, "check:3:confirm");
    click(&mut rt, "check:4:confirm");
    assert!(!has(&rt, "review-checks"), "all-verified Safeguards smart-collapse into the strip chip");
    assert_eq!(text_under(&rt, "review-safeguards-count"), "4/4");
    assert!(!has(&rt, "review-ask-verify"));
    assert!(merge_button(&rt).2, "Merge enables in place once all safeguards are settled");

    // All-verified scene: collapsed into green 3/3 strip chip; clicking opens the popover; Merge is live.
    let mut rt = scene("review-checks-done");
    assert!(!has(&rt, "review-checks") && has(&rt, "review-safeguards"));
    assert_eq!(text_under(&rt, "review-safeguards-count"), "3/3");
    assert!(!has(&rt, "review-ask-verify"));
    assert!(merge_button(&rt).2);
    click(&mut rt, "review-safeguards");
    pump_until(&mut rt, 5.0, "done safeguards popover", |rt| has(rt, "review-safeguards-popover"));
    assert_eq!(text_under(&rt, "review-checks-count"), "3 of 3 verified");

    // Empty scene: collapsed into muted 0 strip chip; clicking opens popover with empty hint; Merge is live.
    let mut rt = scene("review-checks-empty");
    assert!(!has(&rt, "review-checks") && has(&rt, "review-safeguards"));
    assert_eq!(text_under(&rt, "review-safeguards-count"), "0");
    assert!(!has(&rt, "review-ask-verify"));
    assert!(merge_button(&rt).2);
    click(&mut rt, "review-safeguards");
    pump_until(&mut rt, 5.0, "empty safeguards popover", |rt| has(rt, "review-safeguards-popover"));
    assert_eq!(text_under(&rt, "review-checks-count"), "No safeguards");
    assert!(text_under(&rt, "review-checks-empty").contains("The agent adds them when it spots a risk."));

    // Row menu scene: Confirm, Ask to recheck, Remove.
    let rt = scene("review-checks-menu");
    assert!(has(&rt, "check:2:menu-confirm") && has(&rt, "check:2:menu-recheck") && has(&rt, "check:2:menu-remove"));
}

#[test]
fn safeguards_progressive_kv_zero_cls_and_shared_rail() {
    // 1. Review card (760 pt): zero horizontal CLS, y-anchoring, and 32 pt shared rail alignment.
    let mut rt = scene("review-checks");
    let before = [
        ("check:1:title", rect_of(&rt, "check:1:title")), ("check:1:trail", rect_of(&rt, "check:1:trail")),
        ("check:2:title", rect_of(&rt, "check:2:title")), ("check:2:trail", rect_of(&rt, "check:2:trail")),
        ("check:2:confirm", rect_of(&rt, "check:2:confirm")), ("check:2:menu", rect_of(&rt, "check:2:menu")),
    ];
    let rev_ev2 = rect_of(&rt, "check:2:evidence");
    assert!(rect_of(&rt, "check:2")[3] <= 54.0, "collapsed row must stay <=2 lines: h={}", rect_of(&rt, "check:2")[3]);

    click(&mut rt, "check:2:evidence");
    assert!(has(&rt, "check:2:kv"));
    for (name, a) in before {
        let b = rect_of(&rt, name);
        assert!((a[0] - b[0]).abs() < 0.01 && (a[2] - b[2]).abs() < 0.01, "{name} shifted horizontally: {a:?} vs {b:?}");
    }
    assert!((rev_ev2[1] - rect_of(&rt, "check:2:evidence")[1]).abs() < 0.01, "review row y jumped on expand");
    let kv_rect = rect_of(&rt, "check:2:kv");
    assert!(((kv_rect[0] + 32.0) - before[2].1[0]).abs() <= 1.0, "KV rail misaligned: kv={kv_rect:?} title={:?}", before[2].1);
    click(&mut rt, "check:2:evidence");
    assert!(!has(&rt, "check:2:kv"));

    // 2. Thread Strip 500 pt popover & Ready-to-Land drawer: 0 px x/w CLS, 32 pt KV rail, and y-anchoring.
    for (name, prefix) in [("thread-safeguards-popover", "strip-check:2"), ("board-ready-expanded", "board-check:t-0007:2")] {
        let mut r = scene(name);
        let (t, tr, ev) = (rect_of(&r, &format!("{prefix}:title")), rect_of(&r, &format!("{prefix}:trail")), rect_of(&r, &format!("{prefix}:evidence")));
        click(&mut r, &format!("{prefix}:evidence"));
        let kv = rect_of(&r, &format!("{prefix}:kv"));
        let (t2, tr2, ev2) = (rect_of(&r, &format!("{prefix}:title")), rect_of(&r, &format!("{prefix}:trail")), rect_of(&r, &format!("{prefix}:evidence")));
        assert!((t[0] - t2[0]).abs() < 0.01 && (t[2] - t2[2]).abs() < 0.01, "{name} title shifted: {t:?} vs {t2:?}");
        assert!((tr[0] - tr2[0]).abs() < 0.01 && (tr[2] - tr2[2]).abs() < 0.01, "{name} trail shifted: {tr:?} vs {tr2:?}");
        assert!((ev[1] - ev2[1]).abs() < 0.01, "{name} row y jumped on expand: {ev:?} vs {ev2:?}");
        assert!(((kv[0] + 32.0) - t[0]).abs() <= 1.0, "{name} KV rail misaligned: kv={kv:?} title={t:?}");
    }
}

#[test]
fn safeguards_progressive_kv_two_line_cap_and_ratchet_disclosure() {
    use loom_core::checks::{Check, Evidence, Origin, Seen, Status};

    let mut rt = scene("review-checks");
    let now = rt.state.now();
    rt.update(|s, _| {
        let list = s.view_mut().unwrap().checks.get_mut("t-0001").unwrap();
        list.push(Check {
            id: 5,
            text: "Binary size stays under 42 MB ratchet even with a very long descriptive title that must truncate on line one without wrapping to a third line".into(),
            origin: Origin::Project,
            status: Status::Failed,
            updated: now - 120,
            evidence: Some(Evidence {
                text: "metric=44236800 exceeded baseline=41943040 (+2293760 bytes)".into(),
                turn: 4,
                head: Some("8f3b21c4400".into()),
                base_oid: Some("3a19d04aa11".into()),
                patch_id: Some("4e9a1c8f999".into()),
                seen: Seen::Ran,
                ..Evidence::default()
            }),
            ..Check::default()
        });
        list.push(Check { id: 6, text: "Verified Light + Dark contrast on external display".into(), origin: Origin::User, status: Status::Confirmed, updated: now - 3600, ..Check::default() });
        list.push(Check {
            id: 7,
            text: "Retry backoff after t-0001 settles".into(),
            origin: Origin::Agent,
            status: Status::NeedsYou,
            updated: now - 30,
            evidence: Some(Evidence { text: "Waited 28800s for t-0001 to finish".into(), turn: 3, seen: Seen::NotACommand, ..Evidence::default() }),
            ..Check::default()
        });
    });
    rt.frame(1.0 / 60.0);

    assert!(rect_of(&rt, "check:5")[3] <= 54.0, "long-title collapsed row exceeded 2 lines: h={}", rect_of(&rt, "check:5")[3]);
    assert_eq!((text_under(&rt, "check:5:age"), text_under(&rt, "check:6:age"), text_under(&rt, "check:7:age")), ("2m".into(), "1h".into(), "now".into()));
    let sum5 = text_under(&rt, "check:5:summary");
    assert!(sum5.contains("Failed") && sum5.contains("44.2 MB") && sum5.contains("over baseline") && !sum5.contains("44236800"), "{sum5}");
    let sum7 = text_under(&rt, "check:7:summary");
    assert!(sum7.contains("8h") && !sum7.contains("28800s") && !sum7.contains("t-0001") && !text_under(&rt, "check:7:title").contains("t-0001"), "{sum7}");

    // Non-expandable confirmed row omits chevron and does not toggle open.
    click(&mut rt, "check:6:evidence");
    assert!(!rt.state.expanded_checks.contains(&("t-0001".into(), 6)) && !has(&rt, "check:6:kv"));

    // Expanding stale row 2 (missing patch_id/base_oid) shows real eligibility, never false "Patch-ID mismatch".
    click(&mut rt, "check:2:evidence");
    let kv2 = text_under(&rt, "check:2:kv");
    assert!(kv2.contains("Branch head moved since verification") && kv2.contains("Not eligible (missing patch_id or base_oid)") && !kv2.contains("Patch-ID mismatch"), "{kv2}");
    // With stale_why + patch_id + base_oid recorded, Invalidation surfaces the real stale_why and carry-forward cause.
    rt.update(|s, _| {
        let ev = s.view_mut().unwrap().checks.get_mut("t-0001").unwrap()[1].evidence.as_mut().unwrap();
        ev.stale_why = Some("crates/loom-core/src/remote.rs modified".into());
        ev.patch_id = Some("4e9a1c8f999".into());
        ev.base_oid = Some("3a19d04aa11".into());
    });
    rt.frame(1.0 / 60.0);
    let kv2b = text_under(&rt, "check:2:kv");
    assert!(kv2b.contains("crates/loom-core/src/remote.rs modified") && kv2b.contains("Not carried forward (diff or base changed)"), "{kv2b}");
    click(&mut rt, "check:2:evidence");

    // Expanding ratchet row shows Metric limit comparison + Verification + Evidence & provenance with Faint Mono raw values.
    click(&mut rt, "check:5:evidence");
    let kv5 = text_under(&rt, "check:5:kv");
    assert!(kv5.contains("Metric limit comparison") && kv5.contains("44,236,800 bytes (metric=44236800)") && kv5.contains("Status::Failed") && kv5.contains("Seen::Ran") && kv5.contains("HEAD 8f3b21c") && kv5.contains("base_oid 3a19d04") && kv5.contains("patch_id 4e9a1c8"), "{kv5}");
}

fn assert_board_ready_details_and_chain() {
    let mut rt = scene("board-ready-expanded");
    assert!(!has(&rt, "board") && has(&rt, "needs-ready-group"));
    assert!(!btn_disabled(&rt, "needs-land:t-0001") && btn_disabled(&rt, "needs-land:t-0007"));
    assert_eq!(text_under(&rt, "board-ready-details:t-0007:checks-head"), "Safeguards · 1 of 3 verified");
    assert!(has(&rt, "board-ready:t-0007:ask-verify") && !has(&rt, "board-check:t-0007:1:confirm") && has(&rt, "board-check:t-0007:2:confirm") && !has(&rt, "board-check:t-0007:3:confirm"));

    rt.update(|s, _| {
        if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.state.kind() == StateKind::WaitingOnYou)) {
            t.state = ThreadState::from(StateKind::Idle);
        }
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "project:checkout-redesign:status"), "Waiting on you");
    assert!(rt.elements().into_iter().any(|e| e.key.as_deref() == Some("project:checkout-redesign:status") && e.help.as_deref().is_some_and(|h| h.contains("Waiting on you · confirm 1 safeguard in Sort, filter and pin projects in the sidebar"))));
    click(&mut rt, "board-check:t-0007:2:confirm");
    assert_eq!(text_under(&rt, "board-ready-details:t-0007:checks-head"), "Safeguards · 2 of 3 verified");
    assert!(!has(&rt, "board-check:t-0007:2:confirm"));
    rt.update(|s, _| {
        if let Some(c) = s.view_mut().and_then(|v| v.checks.get_mut("t-0007")).and_then(|list| list.iter_mut().find(|c| c.id == 2)) {
            c.status = loom_core::checks::Status::Confirmed;
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(text_under(&rt, "project:checkout-redesign:status").starts_with("Ready for review · "));

    let mut rt = scene("ready-chain");
    assert!(!has(&rt, "board") && has(&rt, "needs-ready-indent:t-0007") && has(&rt, "needs-ready-elbow:t-0007"));
    assert!(has(&rt, "board-ready:t-0007:remove-link") && has(&rt, "board-ready:t-0007:send-comments"));
    assert!(has(&rt, "needs-line:t-0008:link") && has(&rt, "needs-line:t-0008:stop-waiting"));
    click(&mut rt, "needs-ready-toggle:t-0007");
    assert!(!has(&rt, "board-ready-details:t-0007"));
    rt.update(|_, tx| { tx.instant(); tx.scroll_into_view("needs-line:t-0008"); });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "needs-line:t-0008:stop-waiting");
    assert!(rt.state.open_thread.is_none() && has(&rt, "needs-ready:t-0008"));
}

#[test]
fn thread_strip_safeguards_report_receipts_and_board_details_work_together() {
    let rt = scene("thread-open");
    assert!(!has(&rt, "thread-safeguards"));

    let mut rt = scene("thread-safeguards-warn");
    assert_eq!(text_under(&rt, "thread-safeguards-count"), "1/4");
    assert!(!has(&rt, "thread-details-popover"));
    click(&mut rt, "thread-safeguards");
    assert!(has(&rt, "thread-details-popover") && text_under(&rt, "thread-safeguards-popover-count") == "1 of 4 verified");
    assert!(!has(&rt, "strip-check:1:confirm") && has(&rt, "strip-check:2:confirm") && has(&rt, "strip-check:3:confirm") && has(&rt, "strip-check:4:confirm"));
    assert!(has(&rt, "strip-check:1:remove") && has(&rt, "thread-safeguards-input") && has(&rt, "thread-safeguards-add") && has(&rt, "thread-safeguards-ask-verify"));
    click(&mut rt, "strip-check:3:confirm");
    assert_eq!(text_under(&rt, "thread-safeguards-count"), "2/4");
    assert_eq!(text_under(&rt, "thread-safeguards-popover-count"), "2 of 4 verified");

    let mut rt = scene("thread-safeguards-done");
    assert!(!has(&rt, "thread-safeguards"), "all-settled safeguards stay calm inside Details");
    click(&mut rt, "thread-details");
    assert_eq!(text_under(&rt, "thread-details-safeguards-count"), "3/3");
    click(&mut rt, "thread-details-safeguards-toggle");
    assert!(has(&rt, "thread-details-popover") && !has(&rt, "thread-safeguards-ask-verify"));

    let rt = scene("thread-report-receipts");
    let txt = screen_text(&rt);
    assert!(txt.contains("Verified:") && txt.contains("Ran this turn") && txt.contains("Because touches half-cent rounding across tax rates"));
    assert!(has(&rt, "report:6:safeguards") || txt.contains("Verify receipt totals on staging Stripe"));

    assert_board_ready_details_and_chain();
}

fn assert_advisor_fixture_scenes() {
    let mut rt = scene("review-advisor-findings");
    assert!(has(&rt, "review-menu") && has(&rt, "review-advisor-receipt") && has(&rt, "review-advisor-details"));
    assert!(has(&rt, "review-advisor-finding:0") && has(&rt, "review-advisor-finding:1") && has(&rt, "review-ask-verify"));
    assert!(screen_text(&rt).contains("Flagged by Advisor"));
    click(&mut rt, "review-advisor-toggle");
    assert!(!has(&rt, "review-advisor-details") && has(&rt, "review-advisor-receipt"));

    let mut rt = scene("review-advisor-clean");
    assert!(has(&rt, "review-menu") && has(&rt, "review-advisor-receipt") && !has(&rt, "review-advisor-details"));
    assert!(text_under(&rt, "review-advisor-receipt").contains("Advisor reviewed diff: no issues found"));
    click(&mut rt, "review-advisor-toggle");
    assert!(has(&rt, "review-advisor-details"));

    let mut rt = scene("thread-advisor-receipt");
    assert!(has(&rt, "thread-advisor-receipt") && !has(&rt, "thread-advisor-details"));
    click(&mut rt, "thread-advisor-toggle");
    assert!(has(&rt, "thread-advisor-details") && has(&rt, "thread-advisor-finding:0"));
}

#[test]
fn advisor_settings_receipt_and_on_demand_second_opinion() {
    assert_advisor_fixture_scenes();

    let f = Fake::new(
        "ui-advisor",
        json!([
            coord("add widget", "Starting.", json!([{"type": "start_thread", "title": "Add widget", "prompt": "Build widget.", "repo": "demo"}])),
            quiet_reports(),
            {"when": {"role": "thread"}, "script": [{"fs": {"write": "widget.rs", "content": "pub fn w() {}\n"}}, {"git_commit": "add widget"}, {"report": {"status": "done", "summary": "Added widget."}}]},
            {"when": {"role": "advisor"}, "envelope": {"verdict": "findings", "findings": [{
                "severity": "blocker", "category": "reinterpreted_criterion", "location": "widget.rs:1",
                "title": "Widget ignores disabled state", "detail": "w() returns unconditionally without checking enabled.",
                "escalate": true, "safeguard": "Handle disabled state in widget.rs"
            }]}}
        ]),
    );
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);

    click(&mut rt, "sidebar-loom-settings");
    pump_until(&mut rt, 5.0, "loom settings", |rt| has(rt, "loom-settings-tabs"));
    rt.update(|s, _| s.set_loom_tab(loom_app::state::LoomTab::Agents));
    rt.frame(1.0 / 60.0);
    reveal(&mut rt, "loom-settings-advisor-review");
    assert!(has(&rt, "loom-settings-advisor-review") && has(&rt, "loom-settings-advisor-model") && has(&rt, "loom-settings-advisor-effort"));
    click(&mut rt, "loom-settings-back");

    click(&mut rt, "settings-open");
    pump_until(&mut rt, 5.0, "project settings", |rt| has(rt, "settings-tabs"));
    rt.update(|s, _| s.settings_tab = SettingsTab::Workflow);
    rt.frame(1.0 / 60.0);
    reveal(&mut rt, "settings-advisor-review");
    assert!(has(&rt, "settings-advisor-review") && has(&rt, "settings-advisor-model") && has(&rt, "settings-advisor-effort"));
    click(&mut rt, "settings-back");

    send_message(&mut rt, "add widget");
    pump_until(&mut rt, 20.0, "thread ready", |rt| rt.state.view().is_some_and(|v| v.threads.iter().any(|t| t.id == "t-0001" && t.state.kind() == StateKind::ReadyForReview)));
    open_review(&mut rt);
    pump_until(&mut rt, 10.0, "review loaded", |rt| has(rt, "review-menu") && has(rt, "review-merge"));
    click(&mut rt, "review-menu");
    pump_until(&mut rt, 5.0, "overflow menu with Second opinion", |rt| has(rt, "review-advisor"));
    click(&mut rt, "review-advisor");
    pump_until(&mut rt, 15.0, "advisor receipt done", |rt| has(rt, "review-advisor-receipt") && text_under(rt, "review-advisor-receipt").contains("1 finding, 1 escalated to safeguards"));
    assert!(has(&rt, "review-ask-verify"));
    click(&mut rt, "review-advisor-toggle");
    assert!(has(&rt, "review-advisor-details") && screen_text(&rt).contains("Widget ignores disabled state"));

    click(&mut rt, "review-back");
    rt.update(|s, _| s.open_thread("t-0001"));
    pump_until(&mut rt, 5.0, "thread advisor receipt", |rt| has(rt, "thread-advisor-receipt"));
    assert!(text_under(&rt, "thread-advisor-receipt").contains("1 finding, 1 escalated to safeguards"));
}

#[cfg(test)]
fn scene_at(name: &str, size: (f32, f32)) -> Runtime<UiState> {
    let f = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("no scene {name}")).1;
    let mut rt = rune::App::new(loom_app::spec())
        .init(move || {
            let mut s = loom_app::bridge::initial_state(loom_app::bridge::Boot { home: None, providers: None, hub: false });
            f(&mut s);
            s
        })
        .headless_runtime(size, rune::Env::new(false, 2.0));
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    rt
}

fn assert_composer_deck_layout_and_switching() {
    for (name, comp, keys) in [
        ("conversation", "composer", ["composer-target", "composer-model", "composer-effort", "composer-advisor", "composer-send"]),
        ("thread-advisor-running", "thread-composer", ["thread-composer-target", "thread-composer-model", "thread-composer-effort", "thread-composer-advisor", "thread-composer-send"]),
    ] {
        let rt = scene_at(name, (900.0, 600.0));
        let crect = rect_of(&rt, comp);
        for k in keys {
            let r = rect_of(&rt, k);
            assert!(r[2] > 0.0 && r[3] > 0.0 && r[0] >= crect[0] - 1.0 && r[0] + r[2] <= crect[0] + crect[2] + 1.0, "{name}/{k}: {r:?} vs {crect:?}");
        }
    }

    for (w, h) in [(1280.0, 800.0), (900.0, 600.0)] {
        for (name, pop_key, anchor_key) in [
            ("composer-model-deck", "model-deck-popover", "composer-model"),
            ("composer-effort-popover", "effort-deck-popover", "composer-effort"),
            ("composer-advisor-popover", "advisor-popover", "composer-advisor"),
        ] {
            let rt = scene_at(name, (w, h));
            let (pop, anc) = (rect_of(&rt, pop_key), rect_of(&rt, anchor_key));
            assert!(pop[0] >= -0.5 && pop[1] >= -0.5 && pop[0] + pop[2] <= w + 0.5 && pop[1] + pop[3] <= h + 0.5, "{name}@{w}x{h}: clipped {pop:?}");
            assert!(pop[1] + pop[3] <= anc[1] + 1.0, "{name}@{w}x{h}: not above {anchor_key}");
        }
    }

    for (scene_name, m_chip, e_chip, a_chip) in [
        ("composer-model-deck", "composer-model", "composer-effort", "composer-advisor"),
        ("thread-advisor-same-model", "thread-composer-model", "thread-composer-effort", "thread-composer-advisor"),
    ] {
        let mut rt = scene(scene_name);
        let chip_rects = |rt: &Runtime<UiState>| [m_chip, e_chip, a_chip].map(|k| rect_of(rt, k));
        let baseline = chip_rects(&rt);
        if !has(&rt, "model-deck-popover") { click(&mut rt, m_chip); rt.frame(1.0 / 60.0); }
        assert!(has(&rt, "model-deck-popover") && !has(&rt, "effort-deck-popover") && !has(&rt, "advisor-popover"));
        assert_eq!(chip_rects(&rt), baseline);

        click(&mut rt, e_chip); rt.frame(1.0 / 60.0);
        assert!(has(&rt, "effort-deck-popover") && !has(&rt, "model-deck-popover") && !has(&rt, "advisor-popover") && chip_rects(&rt) == baseline);
        click(&mut rt, a_chip); rt.frame(1.0 / 60.0);
        assert!(has(&rt, "advisor-popover") && !has(&rt, "effort-deck-popover") && !has(&rt, "model-deck-popover") && chip_rects(&rt) == baseline);
        click(&mut rt, m_chip); rt.frame(1.0 / 60.0);
        assert!(has(&rt, "model-deck-popover") && !has(&rt, "advisor-popover") && !has(&rt, "effort-deck-popover"));
        click(&mut rt, m_chip); rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "model-deck-popover") && !has(&rt, "effort-deck-popover") && !has(&rt, "advisor-popover"));

        click(&mut rt, e_chip); rt.frame(1.0 / 60.0);
        assert!(has(&rt, "effort-deck-popover"));
        rt.pointer_move(300.0, 120.0); rt.pointer_down(300.0, 120.0); rt.pointer_up(300.0, 120.0); rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "effort-deck-popover"));
        click(&mut rt, a_chip); rt.frame(1.0 / 60.0);
        assert!(has(&rt, "advisor-popover"));
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() }); rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "advisor-popover"));
    }
}

#[test]
fn composer_model_deck_and_advisor_scenes_and_narrow_pane_layout() {
    let rt = scene("composer-model-deck");
    assert!(!has(&rt, "composer-library") && has(&rt, "model-deck-popover") && has(&rt, "model-deck-close") && has(&rt, "model-deck-manage"));
    assert!(has(&rt, "model-deck-item:anthropic/claude-opus-5-5") && has(&rt, "model-deck-item:google/gemini-4-argon"));
    assert!(!has(&rt, "model-deck-item:anthropic/claude-opus-4-1") && !has(&rt, "effort-deck-popover") && !has(&rt, "effort-deck-effort:high") && !has(&rt, "model-deck-effort:high"));
    // Under Comfortable density (32 pt gutters), the 3-pane 1280×800 composer is 528 pt wide
    // (~540 pt needed for full labels), so the Auto Advisor chip intentionally collapses to its
    // compact icon-only form while preserving its "Advisor" tooltip and keeping the model label
    // uncut; it shows the full "Advisor" label when the composer has room (wide window or Compact).
    assert_eq!(text_under(&rt, "composer-advisor"), "");
    assert_eq!(text_under(&rt, "composer-model"), "Claude Opus 5.5");
    assert!(rt.elements().into_iter().any(|e| e.key.as_deref() == Some("composer-advisor") && e.help.as_deref().is_some_and(|h| h.contains("Advisor"))));
    let wide = scene_at("composer-model-deck", (1440.0, 900.0));
    assert_eq!(text_under(&wide, "composer-advisor"), "Advisor");
    let mut compact_rt = rt;
    compact_rt.update(|s, _| {
        s.app_settings.as_mut().expect("scene sets app_settings").cfg.density = loom_core::model::Density::Compact;
    });
    compact_rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&compact_rt, "composer-advisor"), "Advisor");

    let rt = scene("composer-effort-popover");
    assert!(has(&rt, "effort-deck-popover") && has(&rt, "effort-deck-close") && has(&rt, "effort-deck-effort:high") && has(&rt, "effort-deck-effort:max"));
    assert!(!has(&rt, "model-deck-popover") && !has(&rt, "model-deck-item:anthropic/claude-opus-5-5"));

    let rt = scene("composer-advisor-popover");
    assert!(has(&rt, "advisor-popover") && has(&rt, "advisor-popover-policy") && has(&rt, "advisor-popover-explain") && has(&rt, "advisor-popover-settings") && !has(&rt, "advisor-popover-run"));
    assert!(screen_text(&rt).contains("Project-wide") && has(&rt, "advisor-deck-item:anthropic/claude-opus-5-5") && has(&rt, "advisor-deck-effort:high"));

    let rt = scene("thread-advisor-same-model");
    assert!(!has(&rt, "thread-composer-library") && text_under(&rt, "thread-composer-advisor") == "Advisor · Same model");
    assert!(text_under(&rt, "advisor-popover-explain").contains("Skipped on this thread") && !btn_disabled(&rt, "advisor-popover-run"));

    let mut rt = scene("thread-advisor-running");
    assert_eq!(text_under(&rt, "thread-composer-advisor"), "Advisor · Reviewing…");
    assert!(has(&rt, "thread-advisor-receipt"));
    click(&mut rt, "thread-composer-advisor");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "advisor-popover") && has(&rt, "advisor-popover-run") && btn_disabled(&rt, "advisor-popover-run"));

    let mut rt = scene("pi-model-pending");
    rt.update(|s, _| {
        s.projects[0].advisor = Some(loom_core::model::AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "high".into() });
        s.projects[0].advisor_review = Some(loom_core::model::AdvisorReview::CrossModel);
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "thread-composer-model"), "Gemini 4 Argon");
    assert_eq!(text_under(&rt, "thread-composer-advisor"), "Advisor");
    click(&mut rt, "thread-composer-advisor");
    rt.frame(1.0 / 60.0);
    assert!(text_under(&rt, "advisor-popover-explain").contains("worker uses Gemini 4 Argon and Advisor uses Claude Opus 5.5"));
    rt.update(|s, _| {
        let t = &mut s.view_mut().unwrap().threads[0];
        t.model = "anthropic/claude-opus-5-5".into();
        t.pending_model = Some(loom_core::model::PendingModel { model: "google/gemini-4-argon".into(), effort: "high".into() });
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "thread-composer-advisor"), "Same");
    assert!(text_under(&rt, "advisor-popover-explain").contains("Skipped on this thread: both this thread and Advisor use Claude Opus 5.5"));

    assert_composer_deck_layout_and_switching();
}

#[cfg(test)]
fn pick_advisor_policy(rt: &mut Runtime<UiState>, label: &str) {
    let el = rt.elements().into_iter().find(|e| e.text.as_deref() == Some(label)).unwrap_or_else(|| panic!("no policy segment {label}"));
    let (cx, cy) = (el.rect[0] + el.rect[2] / 2.0, el.rect[1] + el.rect[3] / 2.0);
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
}

#[test]
fn composer_model_effort_and_advisor_controls_work_in_place() {
    const OPUS: &str = "anthropic/claude-opus-5-5";
    const HAIKU: &str = "anthropic/claude-haiku-5-5";
    const NEON: &str = "google/gemini-4-argon";
    let f = Fake::new(
        "ui-option-a-deck",
        json!([
            coord("add feature", "Starting.", json!([{"type": "start_thread", "title": "Add feature", "prompt": "Build feature.", "repo": "demo"}])),
            quiet_reports(),
            {"when": {"role": "thread"}, "script": [{"fs": {"write": "feat.rs", "content": "pub fn f() -> u32 { 1 }\n"}}, {"git_commit": "add feature"}, {"report": {"status": "done", "summary": "Added feature."}}]},
            {"when": {"role": "advisor"}, "envelope": {"verdict": "clean", "findings": []}}
        ]),
    );
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pump_until(&mut rt, 5.0, "pi models probed", |rt| rt.state.probe("pi").is_some_and(|p| !p.models.is_empty()));

    click(&mut rt, "composer-model");
    pump_until(&mut rt, 5.0, "model popover open", |rt| has(rt, &format!("model-deck-item:{NEON}")));
    assert!(!has(&rt, "effort-deck-effort:high"));
    click(&mut rt, &format!("model-deck-item:{NEON}"));
    pump_until(&mut rt, 5.0, "coordinator model updated", |rt| rt.state.project().is_some_and(|p| rt.state.effective(p).coordinator.model == NEON));
    assert_eq!(text_under(&rt, "composer-model"), "Gemini 4 Argon");
    click(&mut rt, "composer-effort");
    pump_until(&mut rt, 5.0, "effort popover open", |rt| has(rt, "effort-deck-effort:high") && !has(rt, "model-deck-popover"));
    click(&mut rt, "effort-deck-effort:high");
    pump_until(&mut rt, 5.0, "coordinator effort updated", |rt| rt.state.project().is_some_and(|p| rt.state.effective(p).coordinator.effort == "high"));
    assert_eq!(text_under(&rt, "composer-effort"), "High");

    click(&mut rt, "composer-advisor");
    pump_until(&mut rt, 5.0, "advisor popover open", |rt| has(rt, "advisor-popover-policy") && !has(rt, "effort-deck-popover"));
    for (label, want) in [("Always", "Advisor · On"), ("On demand", "Advisor · Off"), ("Different model", "Advisor")] {
        pick_advisor_policy(&mut rt, label);
        pump_until(&mut rt, 5.0, want, |rt| text_under(rt, "composer-advisor") == want);
    }
    click(&mut rt, &format!("advisor-deck-item:{HAIKU}"));
    pump_until(&mut rt, 5.0, "advisor model set to haiku", |rt| rt.state.project().is_some_and(|p| rt.state.effective(p).advisor.model == HAIKU));
    click(&mut rt, "advisor-popover-close");
    rt.frame(1.0 / 60.0);

    let slug = rt.state.current.clone().unwrap();
    rt.state.send(Command::UpdateProject { slug, edit: loom_core::hub::ProjectEdit::Threads(loom_core::model::AgentChoice { provider: "pi".into(), model: HAIKU.into(), effort: "medium".into() }) });
    rt.frame(1.0 / 60.0);
    send_message(&mut rt, "add feature");
    pump_until(&mut rt, 20.0, "thread ready", |rt| rt.state.view().is_some_and(|v| v.threads.iter().any(|t| t.id == "t-0001" && t.state.kind() == StateKind::ReadyForReview)));
    rt.update(|s, _| s.open_thread("t-0001"));
    pump_until(&mut rt, 5.0, "thread composer same model", |rt| has(rt, "thread-composer-advisor") && text_under(rt, "thread-composer-advisor") == "Advisor · Same model");

    click(&mut rt, "thread-composer-model");
    pump_until(&mut rt, 5.0, "thread model popover open", |rt| has(rt, &format!("model-deck-item:{OPUS}")));
    click(&mut rt, &format!("model-deck-item:{OPUS}"));
    pump_until(&mut rt, 10.0, "thread switched to opus", |rt| rt.state.thread("t-0001").is_some_and(|t| t.model == OPUS) && text_under(rt, "thread-composer-advisor") == "Advisor");
    click(&mut rt, "thread-composer-advisor");
    pump_until(&mut rt, 5.0, "thread advisor popover open", |rt| has(rt, "advisor-popover-run") && !has(rt, "model-deck-popover"));
    click(&mut rt, "advisor-popover-run");
    pump_until(&mut rt, 15.0, "thread advisor receipt appears", |rt| has(rt, "thread-advisor-receipt") && text_under(rt, "thread-advisor-receipt").contains("Advisor reviewed diff: no issues found"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn option_b_land_copy_dual_actions_and_local_ahead_push_main_cue() {
    let palette_titles = |rt: &Runtime<UiState>| loom_app::view::palette::all(&rt.state).into_iter().map(|i| i.title).collect::<Vec<_>>();

    let mut rt = scene("board-ready");
    assert_eq!(text_under(&rt, "needs-land:t-0001").trim(), "Merge PR #131");
    assert!(!has(&rt, "needs-open-pr:t-0001"));
    rt.update(|s, _| s.open_thread("t-0001"));
    rt.frame(1.0 / 60.0);
    assert!(palette_titles(&rt).contains(&"Merge PR #131 on GitHub".to_owned()));

    rt.update(|s, _| { s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap().pr = None; });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "needs-land:t-0001").trim(), "Merge locally");
    assert_eq!(text_under(&rt, "needs-open-pr:t-0001").trim(), "Open PR");
    assert!(text_under(&rt, "needs-ready:t-0001:facts").contains("No PR yet"));
    assert!(btn_disabled(&rt, "needs-land:t-0007") && !btn_disabled(&rt, "needs-open-pr:t-0007"));
    let titles = palette_titles(&rt);
    assert!(titles.contains(&"Open PR on GitHub".to_owned()) && titles.contains(&"Merge locally into main".to_owned()));

    rt.update(|s, _| {
        let slug = s.current.clone().unwrap();
        s.projects.iter_mut().find(|p| p.slug == slug).unwrap().pull_requests = Some(false);
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "needs-land:t-0001").trim(), "Merge locally");
    assert!(!has(&rt, "needs-open-pr:t-0001"));
    let titles = palette_titles(&rt);
    assert!(!titles.contains(&"Open PR on GitHub".to_owned()) && titles.contains(&"Merge locally into main".to_owned()));

    let slug = rt.state.current.clone().unwrap();
    rt.update(|s, _| { s.apply(loom_core::hub::UiEvent::BaseAhead { slug: slug.clone(), repos: vec![loom_core::git::BaseAhead { repo: "app".into(), base: "main".into(), ahead: 2, behind: 0, move_to_origin: None }] }); });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "needs-push-base:app") && text_under(&rt, "needs-push-base-btn:app").trim() == "Push main");
    assert!(palette_titles(&rt).iter().any(|t| t.starts_with("Push main to origin")));

    rt.update(|s, _| { s.apply(loom_core::hub::UiEvent::BasePushed { slug: slug.clone(), results: vec![("app".into(), loom_core::git::PushBaseOutcome::NonFastForward { base: "main".into(), detail: "rejected".into() })] }); });
    rt.frame(1.0 / 60.0);
    assert!(text_under(&rt, "needs-push-base:app").contains("never force-pushes main") && text_under(&rt, "needs-push-base-btn:app").trim() == "Retry push");

    let mut rev = scene("review");
    let rev_slug = rev.state.current.clone().unwrap();
    let rev_repo = rev.state.review.as_ref().and_then(|r| rev.state.thread(&r.tid)).and_then(|t| t.repo()).unwrap_or("app").to_owned();
    rev.update(|s, _| { s.apply(loom_core::hub::UiEvent::BaseAhead { slug: rev_slug.clone(), repos: vec![loom_core::git::BaseAhead { repo: rev_repo.clone(), base: "main".into(), ahead: 1, behind: 0, move_to_origin: None }] }); });
    rev.frame(1.0 / 60.0);
    assert!(has(&rev, "review-base-ahead") && text_under(&rev, "review-push-base").trim() == "Push main");
}

fn assert_autopilot_tripped_and_thread_scenes() {
    let mut rt = scene("autopilot-tripped");
    for k in ["needs-autopilot:t-0002", "needs-autopilot:t-0002:open", "needs-autopilot:t-0002:retry", "needs-autopilot:t-0002:off", "needs-ready:t-0001", "needs-line:t-0003"] {
        assert!(has(&rt, k), "missing {k}");
    }
    assert!(!has(&rt, "needs-ready:t-0002") && !has(&rt, "needs-ready:t-0003"));
    assert_eq!(text_under(&rt, "needs-land:t-0001").trim(), "Sign & Merge PR #214");
    assert!(text_under(&rt, "needs-ready:t-0001").contains("Ready to sign"));
    assert!(text_under(&rt, "needs-line:t-0003:sub").contains("Auto-pilot 1/3 · Verifying safeguards"));

    for rail_w in [440.0_f32, 384.0] {
        rt.state.inspector.set_width(rail_w);
        rt.frame(1.0 / 60.0);
        let card = rect_of(&rt, "needs-autopilot:t-0002");
        for btn_key in ["needs-autopilot:t-0002:open", "needs-autopilot:t-0002:retry", "needs-autopilot:t-0002:off"] {
            let b = rect_of(&rt, btn_key);
            assert!(b[2] > 0.0 && b[3] >= 24.0 && b[0] >= card[0] + 13.5 && b[0] + b[2] <= card[0] + card[2] - 13.5 && b[1] >= card[1] && b[1] + b[3] <= card[1] + card[3] - 9.5);
        }
    }
    click(&mut rt, "needs-autopilot:t-0002:open");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.open_thread.as_deref(), Some("t-0002"));
    assert!(has(&rt, "thread-autopilot") && has(&rt, "thread-autopilot-notice"));
    click(&mut rt, "thread-autopilot");
    rt.frame(0.5);
    let pop = rect_of(&rt, "thread-details-popover");
    for btn_key in ["thread-autopilot-popover-retry", "thread-autopilot-popover-resume", "thread-autopilot-popover-off"] {
        let b = rect_of(&rt, btn_key);
        assert!(b[2] > 0.0 && b[3] >= 24.0 && b[0] >= pop[0] + 11.5 && b[0] + b[2] <= pop[0] + pop[2] - 11.5);
    }

    let mut rt = scene("autopilot-thread");
    assert!(has(&rt, "thread-details") && has(&rt, "thread-details-popover") && has(&rt, "thread-autopilot-popover-off"));
    assert!(text_under(&rt, "thread-autopilot-status").contains("Fixing Advisor notes"));
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "thread-details-popover"));

    let mut sw = scene("settings-workflow");
    assert!(has(&sw, "settings-autopilot") && has(&sw, "settings-autopilot-threshold") && has(&sw, "settings-autopilot-pipeline") && has(&sw, "settings-autopilot-advanced"));
    assert!(!has(&sw, "settings-autopilot-max-loops"));
    sw.update(|s, _| s.disclosures.autopilot_settings = loom_app::state::Disclosure::Open);
    sw.frame(1.0 / 60.0);
    assert!(has(&sw, "settings-autopilot-max-loops") && has(&sw, "settings-autopilot-rebase-policy") && has(&sw, "settings-autopilot-fix-verification"));

    let mut lsw = scene("loom-settings-workflow");
    assert!(has(&lsw, "loom-settings-autopilot") && has(&lsw, "loom-settings-autopilot-threshold") && has(&lsw, "loom-settings-autopilot-pipeline") && has(&lsw, "loom-settings-autopilot-advanced"));
    assert!(!has(&lsw, "loom-settings-autopilot-max-loops"));
    lsw.update(|s, _| s.disclosures.autopilot_settings = loom_app::state::Disclosure::Open);
    lsw.frame(1.0 / 60.0);
    assert!(has(&lsw, "loom-settings-autopilot-max-loops") && has(&lsw, "loom-settings-autopilot-rebase-policy") && has(&lsw, "loom-settings-autopilot-fix-verification"));
}

fn assert_autopilot_popover_advanced_routing() {
    {
        let mut adv = scene("autopilot-popover");
        adv.update(|s, _| {
            s.projects[0].autopilot_max_loops = None;
            s.projects[0].autopilot_rebase_policy = None;
            s.projects[0].autopilot_fix_verification = None;
        });
        adv.frame(1.0 / 60.0);
        click(&mut adv, "autopilot-popover-advanced");
        adv.frame(1.0 / 60.0);
        assert!(!has(&adv, "autopilot-popover"), "clicking advanced closes autopilot-popover");
        assert_eq!(adv.state.screen, Screen::LoomSettings);
        assert_eq!(adv.state.loom_tab, loom_app::state::LoomTab::Agents);
        for k in ["loom-settings-autopilot-max-loops", "loom-settings-autopilot-rebase-policy", "loom-settings-autopilot-fix-verification"] {
            assert!(has(&adv, k), "missing {k} after clicking advanced");
        }
    }
    {
        let mut adv = scene("autopilot-popover");
        adv.update(|s, _| s.projects[0].autopilot_max_loops = Some(4));
        adv.frame(1.0 / 60.0);
        click(&mut adv, "autopilot-popover-advanced");
        adv.frame(1.0 / 60.0);
        assert!(!has(&adv, "autopilot-popover"), "clicking advanced closes autopilot-popover");
        assert_eq!(adv.state.screen, Screen::Settings);
        assert_eq!(adv.state.settings_tab, loom_app::state::SettingsTab::Workflow);
        for k in ["settings-autopilot-max-loops", "settings-autopilot-rebase-policy", "settings-autopilot-fix-verification"] {
            assert!(has(&adv, k), "missing {k} after clicking advanced");
        }
    }
}

#[test]
fn autopilot_option_a_scenes_zero_cls_and_hard_boundary() {
    let mut rt = scene("autopilot-popover");
    for k in ["composer-autopilot", "autopilot-popover", "autopilot-popover-toggle", "autopilot-popover-threshold", "autopilot-popover-advanced", "autopilot-popover-pause-all", "autopilot-popover-boundary", "needs-line:t-0001:pause-autopilot", "needs-line:t-0002:pause-autopilot"] {
        assert!(has(&rt, k), "missing {k}");
    }
    for k in ["autopilot-popover-max-loops", "autopilot-popover-rebase-policy", "autopilot-popover-fix-verification"] {
        assert!(!has(&rt, k), "unexpected inline {k} in autopilot-popover");
    }
    assert_autopilot_popover_advanced_routing();
    assert!(text_under(&rt, "autopilot-popover-boundary").contains("never merges"));
    assert!(text_under(&rt, "needs-line:t-0001:sub").contains("Auto-pilot 1/3 · Fixing Advisor notes"));
    assert!(text_under(&rt, "needs-line:t-0002:sub").contains("Auto-pilot · Advisor review"));

    let (baseline_composer, baseline_actions) = (rect_of(&rt, "composer"), rect_of(&rt, "composer-actions"));
    let baseline_chip = rect_of(&rt, "composer-autopilot");
    rt.update(|s, _| s.projects[0].autopilot = Some(false));
    rt.frame(1.0 / 60.0);
    assert_eq!(rect_of(&rt, "composer")[1], baseline_composer[1]);
    assert_eq!(rect_of(&rt, "composer")[3], baseline_composer[3]);
    assert_eq!(rect_of(&rt, "composer-actions"), baseline_actions);
    assert_eq!((rect_of(&rt, "composer-autopilot")[1], rect_of(&rt, "composer-autopilot")[3]), (baseline_chip[1], baseline_chip[3]));

    rt.update(|s, _| {
        s.projects[0].autopilot = Some(true);
        s.projects[0].autopilot_advisor_threshold = Some(loom_core::autopilot::AutopilotAdvisorThreshold::BlockersOnly);
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rect_of(&rt, "composer"), baseline_composer);

    click(&mut rt, "composer-advisor"); rt.frame(1.0 / 60.0);
    assert!(has(&rt, "advisor-popover") && !has(&rt, "autopilot-popover"));
    click(&mut rt, "composer-autopilot"); rt.frame(1.0 / 60.0);
    assert!(has(&rt, "autopilot-popover") && !has(&rt, "advisor-popover"));
    click(&mut rt, "composer-autopilot"); rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "autopilot-popover"));
    click(&mut rt, "composer-autopilot"); rt.frame(1.0 / 60.0);
    assert!(has(&rt, "autopilot-popover"));
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() }); rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "autopilot-popover"));

    for (w, h) in [(1280.0, 800.0), (900.0, 600.0)] {
        let rt = scene_at("autopilot-popover", (w, h));
        let (comp, chip, pop) = (rect_of(&rt, "composer"), rect_of(&rt, "composer-autopilot"), rect_of(&rt, "autopilot-popover"));
        assert!(chip[2] > 0.0 && chip[3] > 0.0 && chip[0] >= comp[0] - 1.0 && chip[0] + chip[2] <= comp[0] + comp[2] + 1.0);
        assert!(pop[0] >= -0.5 && pop[1] >= -0.5 && pop[0] + pop[2] <= w + 0.5 && pop[1] + pop[3] <= h + 0.5 && pop[1] + pop[3] <= comp[1] + 0.5, "autopilot-popover must clear composer top (comp={comp:?}, pop={pop:?})");
        assert!(((pop[0] + pop[2]) - (chip[0] + chip[2])).abs() <= 2.0, "autopilot-popover must right-align to chip (chip={chip:?}, pop={pop:?})");
    }

    assert_autopilot_tripped_and_thread_scenes();
}

fn click_rect_frac(rt: &mut Runtime<UiState>, key: &str, fx: f32) {
    let r = rect_of(rt, key);
    let (x, y) = (r[0] + r[2] * fx, r[1] + r[3] * 0.5);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
}

#[test]
fn autopilot_live_hub_ui_controls_round_trip() {
    use loom_core::autopilot::AutopilotAdvisorThreshold;
    let f = Fake::new(
        "ui-autopilot-roundtrip",
        json!([
            coord("build", "Starting.", json!([{"type": "start_thread", "title": "Build widget", "prompt": "Build it.", "repo": "demo"}])),
            quiet_reports(),
            {"when": {"role": "thread"}, "script": [{"fs": {"write": "widget.rs", "content": "pub fn w() -> u32 { 1 }\n"}}, {"git_commit": "add widget"}, {"report": {"status": "done", "summary": "Built widget."}}]},
            {"when": {"role": "advisor"}, "script": [{"text": "```loom-advisor\n{\"verdict\":\"clean\",\"findings\":[]}\n```"}]}
        ]),
    );
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    assert_eq!(rt.state.project().unwrap().autopilot, None);
    assert!(!rt.state.effective(rt.state.project().unwrap()).autopilot && has(&rt, "composer-autopilot"));

    click(&mut rt, "composer-autopilot");
    pump_until(&mut rt, 5.0, "autopilot popover open", |rt| has(rt, "autopilot-popover-toggle"));
    click(&mut rt, "autopilot-popover-toggle");
    pump_until(&mut rt, 5.0, "project autopilot on", |rt| rt.state.project().is_some_and(|p| p.autopilot == Some(true)));

    click_rect_frac(&mut rt, "autopilot-popover-threshold", 0.16);
    pump_until(&mut rt, 5.0, "threshold blockers", |rt| rt.state.project().is_some_and(|p| p.autopilot_advisor_threshold == Some(AutopilotAdvisorThreshold::BlockersOnly)));
    click(&mut rt, "autopilot-popover-pause-all");
    pump_until(&mut rt, 5.0, "pause all turns project autopilot off", |rt| !has(rt, "autopilot-popover") && rt.state.project().is_some_and(|p| p.autopilot == Some(false)));

    click(&mut rt, "composer-autopilot");
    pump_until(&mut rt, 5.0, "autopilot popover reopened", |rt| has(rt, "autopilot-popover-toggle"));
    click(&mut rt, "autopilot-popover-toggle");
    pump_until(&mut rt, 5.0, "project autopilot re-enabled", |rt| rt.state.project().is_some_and(|p| p.autopilot == Some(true)));
    click(&mut rt, "autopilot-popover-close");
    rt.frame(1.0 / 60.0);

    send_message(&mut rt, "build");
    pump_until(&mut rt, 25.0, "autopilot reaches ReadyToSign", |rt| rt.state.thread("t-0001").is_some_and(|t| t.autopilot_state.stage == loom_core::autopilot::AutopilotStage::ReadyToSign && !t.git.landed));
    open_rail(&mut rt);
    pump_until(&mut rt, 5.0, "Ready to sign card rendered", |rt| has(rt, "needs-ready:t-0001") && text_under(rt, "needs-ready:t-0001").contains("Ready to sign") && text_under(rt, "needs-land:t-0001").trim() == "Sign & Merge locally");
    rt.update(|s, _| s.open_thread("t-0001"));
    pump_until(&mut rt, 5.0, "thread details trigger visible", |rt| has(rt, "thread-details"));
    click(&mut rt, "thread-details");
    pump_until(&mut rt, 5.0, "thread autopilot controls open in details", |rt| has(rt, "thread-autopilot-popover-off"));
    assert_eq!(text_under(&rt, "thread-autopilot-popover-off").trim(), "Turn off for thread");
    click(&mut rt, "thread-autopilot-popover-off");
    pump_until(&mut rt, 5.0, "thread opted out of autopilot with undo toast", |rt| rt.state.thread("t-0001").is_some_and(|t| t.autopilot == Some(false)) && rt.state.toasts.iter().any(|t| t.text.contains("Turned off Auto-pilot") && t.undo.is_some()));

    rt.update(|s, _| { s.open_loom_settings(); s.loom_tab = loom_app::state::LoomTab::Agents; });
    rt.frame(1.0 / 60.0);
    reveal(&mut rt, "loom-settings-autopilot");
    click(&mut rt, "loom-settings-autopilot");
    pump_until(&mut rt, 5.0, "config default_autopilot updated", |rt| rt.state.app_settings.as_ref().is_some_and(|a| a.cfg.default_autopilot));
    loom_app::bridge::shutdown(&mut rt.state);
}

fn assert_ready_card_no_clip_and_zero_cls(rt: &mut Runtime<UiState>, tid: &str, expect_open_pr: bool, label: &str) {
    let card = rect_of(rt, &format!("needs-ready:{tid}"));
    let (actions_key, toggle_key) = (format!("needs-ready-actions:{tid}"), format!("needs-ready-toggle:{tid}"));
    let mut btn_keys = vec![format!("needs-review:{tid}"), format!("needs-land:{tid}")];
    if expect_open_pr { btn_keys.push(format!("needs-open-pr:{tid}")); }
    btn_keys.push(toggle_key.clone());

    let (inner_left, inner_right) = (card[0] + 13.5, card[0] + card[2] - 13.5);
    let rects: Vec<(String, [f32; 4])> = btn_keys.iter().map(|k| {
        let r = rect_of(rt, k);
        assert!(r[0] >= inner_left && r[0] + r[2] <= inner_right && r[3] >= 23.5, "{label}: {k} ({r:?}) clipped in {card:?}");
        (k.clone(), r)
    }).collect();
    for i in 0..rects.len() {
        for j in (i + 1)..rects.len() {
            let ((ka, a), (kb, b)) = (&rects[i], &rects[j]);
            if (a[1] - b[1]).abs() < 12.0 {
                assert!(!(a[0] < b[0] + b[2] - 0.5 && b[0] < a[0] + a[2] - 0.5), "{label}: {ka} ({a:?}) overlaps {kb} ({b:?})");
            }
        }
    }

    let (card_before, actions_before, toggle_before) = (rect_of(rt, &format!("needs-ready:{tid}")), rect_of(rt, &actions_key), rect_of(rt, &toggle_key));
    let btns_before: Vec<(String, f32, f32)> = btn_keys.iter().map(|k| { let r = rect_of(rt, k); (k.clone(), r[0] - card_before[0], r[1] - card_before[1]) }).collect();
    click(rt, &toggle_key);
    assert!(has(rt, &format!("board-ready-details:{tid}")));
    let (card_open, actions_open, toggle_open) = (rect_of(rt, &format!("needs-ready:{tid}")), rect_of(rt, &actions_key), rect_of(rt, &toggle_key));
    assert!((actions_open[3] - actions_before[3]).abs() < 0.5 && (toggle_open[2] - toggle_before[2]).abs() < 0.5);
    for (k, rx_before, ry_before) in &btns_before {
        let after = rect_of(rt, k);
        assert!(((after[0] - card_open[0]) - rx_before).abs() < 0.5 && ((after[1] - card_open[1]) - ry_before).abs() < 0.5, "{label}: {k} shifted");
    }
    click(rt, &toggle_key);
    assert!(!has(rt, &format!("board-ready-details:{tid}")));
    assert!((rect_of(rt, &actions_key)[3] - actions_before[3]).abs() < 0.5);
}

#[test]
fn ready_to_land_cards_never_clip_and_toggle_details_with_zero_cls() {
    let mut rt = scene("board-ready");
    assert_ready_card_no_clip_and_zero_cls(&mut rt, "t-0001", false, "440pt PR-open t-0001");

    rt.update(|s, _| { s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap().pr = None; });
    rt.frame(1.0 / 60.0);
    assert_ready_card_no_clip_and_zero_cls(&mut rt, "t-0001", true, "440pt PR-on/no-PR t-0001");
    assert_ready_card_no_clip_and_zero_cls(&mut rt, "t-0007", true, "440pt PR-on/no-PR held t-0007");

    rt.update(|s, _| s.inspector.set_width(loom_app::rail::RAIL.1));
    rt.frame(1.0 / 60.0);
    assert_ready_card_no_clip_and_zero_cls(&mut rt, "t-0001", true, "384pt PR-on/no-PR t-0001");
    assert_ready_card_no_clip_and_zero_cls(&mut rt, "t-0007", true, "384pt PR-on/no-PR held t-0007");

    rt.update(|s, _| {
        s.inspector.set_width(loom_app::rail::RAIL.0);
        let slug = s.current.clone().unwrap();
        s.projects.iter_mut().find(|p| p.slug == slug).unwrap().autopilot = Some(true);
        s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap().autopilot_state.stage = loom_core::autopilot::AutopilotStage::ReadyToSign;
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&rt, "needs-land:t-0001").trim(), "Sign & Merge locally");
    assert_ready_card_no_clip_and_zero_cls(&mut rt, "t-0001", true, "440pt Auto-pilot Sign&Merge+OpenPR t-0001");
}

fn sample_blocked_land_op() -> loom_core::remote::RemoteOpRecord {
    use loom_core::pr::{Mergeable, PrState};
    use loom_core::remote::{Lease, PrPreview, PushRelation, RemoteOpKind, RemoteOpRecord, RemoteOpStatus};
    RemoteOpRecord {
        id: "rop-blocked".into(), op: RemoteOpKind::Land, status: RemoteOpStatus::Open, repo: "app".into(),
        remote_url: "https://github.com/derektraini/loom.git".into(), host: Some("github.com".into()),
        thread: Some("t-0007".into()), thread_title: Some("Blocked thread".into()), branch: Some("loom/t-0007".into()),
        base: "main".into(), reason: Some("Ready once safeguards pass".into()), suggested: true, sign_and_ready: false,
        head: Some("abc1234".into()), lease: Some(Lease::Oid("abc1234".into())), relation: Some(PushRelation::UpToDate),
        added: Vec::new(), added_total: 1, dropped_total: 0, behind_base: 0, unsigned_commits: 1,
        pr: Some(PrPreview { number: 140, url: "https://x/pull/140".into(), state: PrState::Open, review: None, mergeable: Some(Mergeable::Mergeable), head_oid: Some("abc1234".into()), failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0 }),
        sync: None, unsettled_safeguards: vec!["Run full gate".into()],
        blocker: Some("Land waits for 1 safeguard: \"Run full gate\".".into()), previewed_at: 100, result: None,
    }
}

fn assert_move_main_to_origin_gate(rt: &mut Runtime<UiState>, slug: &str) {
    use loom_core::git::{BaseAhead, MoveBaseCheck, MoveBaseEligibility};
    let mk_checks = |ok: bool| [
        MoveBaseCheck { passed: true, label: "Clean", detail: "ok".into() },
        MoveBaseCheck { passed: ok, label: "Loom", detail: "ok".into() },
        MoveBaseCheck { passed: true, label: "Parents", detail: "ok".into() },
        MoveBaseCheck { passed: true, label: "Tree", detail: "ok".into() },
    ];
    for (eligible, reason) in [(false, Some("Non-Loom commit".to_owned())), (true, None)] {
        let slug = slug.to_owned();
        rt.update(move |s, _| {
            s.apply(loom_core::hub::UiEvent::BaseAhead {
                slug,
                repos: vec![BaseAhead {
                    repo: "app".into(), base: "main".into(), ahead: 1, behind: 3,
                    move_to_origin: Some(MoveBaseEligibility { eligible, local_oid: "1111111".into(), remote_oid: "2222222".into(), local_commits: 1, behind: 3, checks: mk_checks(eligible), reason }),
                }],
            });
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(has(rt, "needs-move-base-btn:app"), eligible);
    }
    click(rt, "needs-move-base-btn:app");
    assert!(has(rt, "needs-move-base-confirm:app") && has(rt, "needs-move-base-ok:app"));
    click(rt, "needs-move-base-ok:app");
    let slug = slug.to_owned();
    rt.update(move |s, _| {
        s.apply(loom_core::hub::UiEvent::BaseMoved {
            slug, repo: "app".into(),
            outcome: loom_core::git::MoveBaseOutcome::Moved { base: "main".into(), from: "1111111".into(), to: "2222222".into(), backup_ref: "refs/loom/backup/main-100".into() },
        });
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(rt, "needs-move-base-confirm:app"));
    assert!(rt.state.toasts.iter().any(|t| matches!(&t.undo, Some(Command::RestoreBaseBackup { expected_current, backup_ref, .. }) if expected_current == "2222222" && backup_ref == "refs/loom/backup/main-100")));
}

#[cfg(test)]
fn assert_draft_push_and_approvable_land_cards(rt: &mut Runtime<UiState>, slug: &str, blocked_op: &loom_core::remote::RemoteOpRecord) {
    use loom_core::model::{ConvBody, ConvEntry};
    use loom_core::pr::PrState;
    use loom_core::remote::{PushRelation, RemoteOpKind};
    let mut draft_push_op = blocked_op.clone();
    draft_push_op.id = "rop-draft-push".into(); draft_push_op.op = RemoteOpKind::Push;
    draft_push_op.relation = Some(PushRelation::FastForward); draft_push_op.unsettled_safeguards.clear();
    draft_push_op.blocker = None; draft_push_op.pr.as_mut().expect("pr preview").state = PrState::Draft;

    let mut ready_land_op = blocked_op.clone();
    ready_land_op.id = "rop-ready-land".into(); ready_land_op.op = RemoteOpKind::Land;
    ready_land_op.thread = Some("t-0001".into()); ready_land_op.thread_title = Some("Ready thread".into());
    ready_land_op.unsettled_safeguards.clear(); ready_land_op.blocker = None;
    ready_land_op.pr.as_mut().expect("pr preview").state = PrState::Open;

    let slug_owned = slug.to_owned();
    rt.update(move |s, _| {
        s.apply(loom_core::hub::UiEvent::RemoteOps { slug: slug_owned.clone(), ops: vec![draft_push_op, ready_land_op] });
        let v = s.views.get_mut(&slug_owned).expect("project view");
        let n1 = v.conv.last().map_or(1, |e| e.n + 1);
        v.conv.push(ConvEntry { n: n1, ts: 101, body: ConvBody::RemoteOp { op_id: "rop-draft-push".into(), text: "push".into() } });
        v.conv.push(ConvEntry { n: n1 + 1, ts: 102, body: ConvBody::RemoteOp { op_id: "rop-ready-land".into(), text: "land".into() } });
    });
    rt.frame(1.0 / 60.0);
    let conv = &rt.state.views.get(slug).expect("project view").conv;
    let (push_n, land_n) = (conv[conv.len() - 2].n, conv[conv.len() - 1].n);
    assert!(has(rt, &format!("remote-op:{push_n}:approve")) && !has(rt, &format!("remote-op:{push_n}:mark-ready")));
    assert_eq!(text_under(rt, &format!("remote-op:{push_n}:approve")).trim(), "Push");
    assert!(!btn_disabled(rt, &format!("remote-op:{push_n}:approve")) && !btn_disabled(rt, &format!("remote-op:{land_n}:approve")));

    let slug_owned = slug.to_owned();
    rt.update(move |s, _| s.views.get_mut(&slug_owned).expect("project view").threads.retain(|t| t.display_state() != loom_core::model::DisplayState::WaitingOnYou));
    let status = loom_app::view::sidebar::project_status(rt.state.views.get(slug), None, 200).expect("project status");
    assert_eq!((status.lead.as_str(), status.detail.as_deref()), ("Waiting on you", Some("land Ready thread")));

    let slug_owned = slug.to_owned();
    rt.update(move |s, _| {
        for t in &mut s.views.get_mut(&slug_owned).expect("project view").threads {
            if t.id == "t-0001" || t.id == "t-0007" {
                t.git.landed = true;
                t.state = ThreadState::Resolved { at: Some(200), why: "Merged".into() };
            }
        }
    });
    let status_after = loom_app::view::sidebar::project_status(rt.state.views.get(slug), None, 201);
    assert_ne!(status_after.as_ref().map(|st| st.lead.as_str()), Some("Waiting on you"));
}

#[test]
fn remote_op_card_in_place_land_preview_draft_pr_and_move_main_gate_in_ui() {
    use loom_core::model::{ConvBody, ConvEntry};
    use loom_core::pr::PrState;

    let mut rt = scene("board-ready");
    let slug = rt.state.current.clone().unwrap();
    let blocked_op = sample_blocked_land_op();
    rt.update(|s, _| {
        s.apply(loom_core::hub::UiEvent::RemoteOps { slug: slug.clone(), ops: vec![blocked_op.clone()] });
        let v = s.views.get_mut(&slug).unwrap();
        let next_n = v.conv.last().map_or(1, |e| e.n + 1);
        v.conv.push(ConvEntry { n: next_n, ts: 100, body: ConvBody::RemoteOp { op_id: "rop-blocked".into(), text: "land".into() } });
    });
    rt.frame(1.0 / 60.0);
    let op_n = rt.state.views.get(&slug).unwrap().conv.last().unwrap().n;
    assert!(has(&rt, &format!("remote-op:{op_n}")) && btn_disabled(&rt, &format!("remote-op:{op_n}:approve")));

    rt.update(|s, _| {
        if let Some(pr) = s.view_mut().unwrap().threads.iter_mut().find(|t| t.id == "t-0001").unwrap().pr.as_mut() { pr.state = PrState::Draft; }
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "needs-ready-toggle:t-0001");
    assert!(has(&rt, "board-ready-land-preview:t-0001") && has(&rt, "board-ready:t-0001:mark-ready") && !btn_disabled(&rt, "board-ready:t-0001:mark-ready"));
    click(&mut rt, "needs-ready-toggle:t-0001");
    assert!(!has(&rt, "board-ready-land-preview:t-0001"));

    assert_move_main_to_origin_gate(&mut rt, &slug);
    assert_draft_push_and_approvable_land_cards(&mut rt, &slug, &blocked_op);
}

#[test]
fn overview_tooling_notes_popover_zero_cls_and_two_step_escape() {
    let rect_of = |rt: &Runtime<UiState>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect
    };
    let mk = |i: u32| loom_core::model::FrictionEntry {
        ts: 1_800_000_000 + i as i64,
        thread: "t-0001".into(),
        turn: i,
        what: format!("Tooling snag {i}"),
        evidence: format!("stderr line {i}"),
    };
    let mut rt = scene("overview-groups");
    assert!(!has(&rt, "overview-friction"), "hidden when friction list is empty");

    rt.update(|s, _| s.view_mut().unwrap().friction = vec![mk(1)]);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "overview-friction"));
    let norm = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(norm(text_under(&rt, "overview-friction")), "Tooling notes 1");
    let trigger_el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("overview-friction")).unwrap();
    assert_eq!(trigger_el.role, "button");
    assert!(trigger_el.focusable, "overview-friction must be keyboard focusable");
    assert!((trigger_el.rect[3] - 24.0).abs() < 0.5, "trigger height must be 24 pt, got {:?}", trigger_el.rect);

    rt.update(|s, _| s.view_mut().unwrap().friction = vec![mk(1), mk(2), mk(3)]);
    rt.frame(1.0 / 60.0);
    assert_eq!(norm(text_under(&rt, "overview-friction")), "Tooling notes 3");

    // Measure header and tabs before opening popover.
    let head_before = rect_of(&rt, "overview-head");
    let tabs_before = rect_of(&rt, "overview-tabs");

    // Click trigger -> opens Floating popover with 0 px layout shift.
    click(&mut rt, "overview-friction");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "overview-friction-popover"), "popover must open on trigger press");
    assert_eq!(
        text_under(&rt, "overview-friction-explainer").trim(),
        "Command, test, or sandbox snags reported by threads."
    );
    let head_after = rect_of(&rt, "overview-head");
    let tabs_after = rect_of(&rt, "overview-tabs");
    for i in 0..4 {
        assert!((head_before[i] - head_after[i]).abs() < 0.5, "overview-head shifted: {head_before:?} -> {head_after:?}");
        assert!((tabs_before[i] - tabs_after[i]).abs() < 0.5, "overview-tabs shifted: {tabs_before:?} -> {tabs_after:?}");
    }

    // First Esc closes the popover while Overview stays open.
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "overview-friction-popover"), "first Esc must close the popover");
    assert!(rt.state.overview_open && has(&rt, "overview-dialog"), "Overview must stay open after first Esc");

    // Second Esc closes Overview.
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.overview_open, "second Esc must close Overview");
}

#[test]
fn overview_tooling_notes_resolves_titles_and_handles_worst_case_without_clipping() {
    let mut rt = scene("overview-groups");
    let known_tid = rt.state.view().unwrap().threads[0].id.clone();
    let known_title = rt.state.view().unwrap().threads[0].title.clone();
    let long_what = format!("Very long 300-character tooling note verifying that wrapping stays inside the 452px popover without pushing Ask Coordinator or Dismiss off-screen, even when an unbreakable path like /Users/you/Library/ApplicationSupport/Loom/worktrees/loom/loom/{known_tid}-very-long-branch-name/crates/loom-core/src/hub/threads.rs appears inline.");
    let long_evidence = format!("stderr: error[E0599]: no method named `verify_super_long_deterministic_checkpoint_replay_invariant_across_all_worktrees` found for struct `loom_core::hub::Hub` in /Users/you/Library/ApplicationSupport/Loom/worktrees/loom/loom/{known_tid}/crates/loom-core/src/hub/threads.rs:2044:17 — {}", "x".repeat(260));
    assert!(long_what.chars().count() >= 300 && long_evidence.chars().count() >= 500);

    rt.update(|s, _| {
        s.view_mut().unwrap().friction = vec![
            loom_core::model::FrictionEntry { ts: 1_800_000_001, thread: "t-9999".into(), turn: 2, what: "Old snag from a deleted thread".into(), evidence: String::new() },
            loom_core::model::FrictionEntry { ts: 1_800_000_002, thread: known_tid.clone(), turn: 14, what: long_what.clone(), evidence: long_evidence.clone() },
        ];
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "overview-friction");
    rt.frame(1.0 / 60.0);

    let t0 = text_under(&rt, "overview-friction-thread:0");
    assert_eq!(t0.trim(), known_title);
    assert!(!t0.contains(&known_tid));
    assert_eq!(rt.elements().into_iter().find(|e| e.key.as_deref() == Some("overview-friction-thread:0")).unwrap().help.as_deref(), Some(format!("{known_title} · {known_tid}").as_str()));

    let t1 = text_under(&rt, "overview-friction-thread:1");
    assert_eq!(t1.trim(), "Archived thread");
    assert!(!t1.contains("t-9999"));
    assert_eq!(rt.elements().into_iter().find(|e| e.key.as_deref() == Some("overview-friction-thread:1")).unwrap().help.as_deref(), Some("Archived thread · t-9999"));

    let assert_actions_unclipped = |rt: &Runtime<UiState>, phase: &str| {
        let (pop, ask, dismiss) = (rect_of(rt, "overview-friction-popover"), rect_of(rt, "overview-friction-ask:0"), rect_of(rt, "overview-friction-dismiss:0"));
        assert!(ask[0] >= pop[0] && ask[0] + ask[2] <= pop[0] + pop[2] + 0.5 && ask[2] > 60.0 && ask[3] >= 20.0, "{phase}: ask={ask:?} pop={pop:?}");
        assert!(dismiss[0] >= pop[0] && dismiss[0] + dismiss[2] <= pop[0] + pop[2] + 0.5 && dismiss[2] > 40.0 && dismiss[3] >= 20.0, "{phase}: dismiss={dismiss:?} pop={pop:?}");
    };
    assert_actions_unclipped(&rt, "collapsed");
    let ev_before = rect_of(&rt, "overview-friction-evidence:0");
    click(&mut rt, "overview-friction-evidence:0");
    rt.frame(1.0 / 60.0);
    assert!(rect_of(&rt, "overview-friction-evidence:0")[3] > ev_before[3]);
    assert_actions_unclipped(&rt, "expanded");
}

#[cfg(test)]
fn assert_ask_coordinator_prefill_and_drain(rt: &mut Runtime<UiState>, store: &loom_core::store::Store, e1: &loom_core::model::FrictionEntry, e2: &loom_core::model::FrictionEntry) {
    let stale_img = std::path::PathBuf::from("/tmp/unsent-screenshot.png");
    let stale_paste = loom_app::compose::PasteChunk::new(7, "pasted log\nline 2");
    rt.update({
        let (img, paste) = (stale_img.clone(), stale_paste.clone());
        move |s, _| { s.draft = rune::TextEdit::new("My unsent coordinator note"); s.draft_images.push(img); s.draft_pastes.push(paste); }
    });
    let conv_before = rt.state.view().expect("project view").conv.len();
    click(rt, "overview-friction"); rt.frame(1.0 / 60.0);
    click(rt, "overview-friction-ask:0"); rt.frame(1.0 / 60.0);
    assert!(!rt.state.overview_open && rt.state.open_thread.is_none());
    assert!(rt.state.draft.text.contains("Stale script parser error") && rt.state.draft.text.contains("ValueError: not enough values to unpack"));
    assert!(rt.state.draft_images.is_empty() && rt.state.draft_pastes.is_empty() && rt.state.pending_sends.is_empty());
    assert_eq!(rt.state.view().expect("project view").conv.len(), conv_before);
    assert_eq!(rt.state.view().expect("project view").friction, vec![e1.clone()]);
    pump_until(rt, 5.0, "Ask Coordinator persisted dismissal", |rt| store.friction("demo") == vec![e1.clone()] && rt.state.view().is_some_and(|v| v.friction == vec![e1.clone()]));
    assert!(has(rt, "undo"));

    click(rt, "undo");
    pump_until(rt, 5.0, "Undo restored dismissed note and draft", |rt| rt.state.view().is_some_and(|v| v.friction.len() == 2) && store.friction("demo") == vec![e1.clone(), e2.clone()]);
    assert_eq!(rt.state.draft.text, "My unsent coordinator note");
    assert_eq!((rt.state.draft_images.as_slice(), rt.state.draft_pastes.as_slice()), (&[stale_img][..], &[stale_paste][..]));

    rt.update(|s, _| { s.draft.clear(); s.draft_images.clear(); s.draft_pastes.clear(); s.open_overview(OverviewTab::Plan); });
    rt.frame(1.0 / 60.0);
    click(rt, "overview-friction"); rt.frame(1.0 / 60.0);
    click(rt, "overview-friction-ask:0"); rt.frame(1.0 / 60.0);
    assert!(rt.state.draft.text.contains("Stale script parser error") && rt.state.view().expect("project view").friction == vec![e1.clone()]);
    pump_until(rt, 5.0, "e2 dismissal persisted on disk", |_| store.friction("demo") == vec![e1.clone()]);

    rt.state.send(Command::OpenProject { slug: "demo".into() });
    pump_until(rt, 5.0, "reloaded project has 1 remaining note", |rt| rt.state.view().is_some_and(|v| v.friction == vec![e1.clone()]));
    rt.update(|s, _| s.open_overview(OverviewTab::Plan));
    rt.frame(1.0 / 60.0);
    let norm = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(norm(text_under(rt, "overview-friction")), "Tooling notes 1");

    click(rt, "overview-friction"); rt.frame(1.0 / 60.0);
    click(rt, "overview-friction-ask:0"); rt.frame(1.0 / 60.0);
    assert!(rt.state.draft.text.contains("Flaky gate test in mbt-corpus") && rt.state.view().expect("project view").friction.is_empty());
    pump_until(rt, 5.0, "last note dismissal persisted", |_| store.friction("demo").is_empty());
    rt.update(|s, _| s.open_overview(OverviewTab::Plan));
    rt.frame(1.0 / 60.0);
    assert!(!has(rt, "overview-friction") && !has(rt, "overview-friction-popover"));
}

#[test]
fn overview_tooling_notes_dismiss_undo_persistence_and_ask_coordinator_prefill() {
    let f = Fake::new("friction-ui-e2e", build_rules());
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "thread ready", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::ReadyForReview));

    let store = loom_core::store::Store::new(&f.home);
    let e1 = loom_core::model::FrictionEntry { ts: 1_800_000_010, thread: "t-0001".into(), turn: 1, what: "Flaky gate test in mbt-corpus".into(), evidence: "replays=2, identical=False".into() };
    let e2 = loom_core::model::FrictionEntry { ts: 1_800_000_020, thread: "t-0001".into(), turn: 2, what: "Stale script parser error".into(), evidence: "ValueError: not enough values to unpack".into() };
    store.append_friction("demo", &[e1.clone(), e2.clone()]).unwrap();
    rt.state.send(Command::OpenProject { slug: "demo".into() });
    pump_until(&mut rt, 5.0, "friction entries loaded", |rt| rt.state.view().is_some_and(|v| v.friction.len() == 2));

    rt.update(|s, _| s.open_overview(OverviewTab::Plan));
    rt.frame(1.0 / 60.0);
    click(&mut rt, "overview-friction");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "overview-friction-popover"));

    click(&mut rt, "overview-friction-dismiss:0");
    pump_until(&mut rt, 5.0, "dismissed 1 note with Undo", |rt| rt.state.view().is_some_and(|v| v.friction.len() == 1) && has(rt, "undo") && store.friction("demo") == vec![e1.clone()]);
    click(&mut rt, "undo");
    pump_until(&mut rt, 5.0, "restored 1 note", |rt| rt.state.view().is_some_and(|v| v.friction.len() == 2) && store.friction("demo") == vec![e1.clone(), e2.clone()]);

    click(&mut rt, "overview-friction-dismiss-all");
    pump_until(&mut rt, 5.0, "dismissed all notes with Undo", |rt| rt.state.view().is_some_and(|v| v.friction.is_empty()) && !has(rt, "overview-friction") && has(rt, "undo") && store.friction("demo").is_empty());
    click(&mut rt, "undo");
    pump_until(&mut rt, 5.0, "restored all notes", |rt| rt.state.view().is_some_and(|v| v.friction.len() == 2) && has(rt, "overview-friction") && store.friction("demo") == vec![e1.clone(), e2.clone()]);

    assert_ask_coordinator_prefill_and_drain(&mut rt, &store, &e1, &e2);
}

#[test]
fn coordinator_tag_relocated_above_composer_without_model_truncation_or_cls() {
    let rect_of = |rt: &Runtime<UiState>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect
    };
    let mut rt = scene_at("autopilot-popover", (1280.0, 800.0));
    // Close the popover so we inspect the resting Coordinator composer.
    rt.update(|s, _| {
        s.open_menu = None;
        s.projects[0].autopilot = Some(true);
    });
    rt.frame(1.0 / 60.0);

    let header = rect_of(&rt, "composer-header");
    let target = rect_of(&rt, "composer-target");
    let composer = rect_of(&rt, "composer");
    let actions = rect_of(&rt, "composer-actions");
    let model = rect_of(&rt, "composer-model");

    // 1. Coordinator tag sits in composer-header directly above composer, outside composer-actions.
    assert_eq!(text_under(&rt, "composer-target"), "Coordinator");
    assert!(target[1] + target[3] <= composer[1] + 0.5, "composer-target {target:?} must sit above composer {composer:?}");
    assert!(target[1] >= header[1] - 0.5 && target[1] + target[3] <= header[1] + header[3] + 0.5, "composer-target {target:?} must sit inside composer-header {header:?}");
    assert!(target[1] + target[3] < actions[1], "composer-target {target:?} must not sit in composer-actions {actions:?}");
    assert!(!has(&rt, "composer-library"), "Prompt library button removed");

    // 2. Thread target pill sits in the exact same above-composer eyebrow slot (0 pt vertical jump).
    let thread_rt = scene_at("thread-open", (1280.0, 800.0));
    let t_header = rect_of(&thread_rt, "thread-composer-header");
    let t_target = rect_of(&thread_rt, "thread-composer-target");
    let t_composer = rect_of(&thread_rt, "thread-composer");
    assert!((t_header[1] - header[1]).abs() < 0.5 && (t_header[3] - header[3]).abs() < 0.5, "eyebrow jumped: {header:?} vs {t_header:?}");
    assert!((t_target[1] - target[1]).abs() < 0.5 && (t_target[0] - target[0]).abs() < 0.5, "target pill jumped: {target:?} vs {t_target:?}");
    assert!((t_composer[1] - composer[1]).abs() < 0.5, "composer jumped: {composer:?} vs {t_composer:?}");

    // 3. Model picker does not truncate at standard 1280x800 width (both idle and busy with Stop).
    let k = loom_app::theme::kit(true);
    let label = text_under(&rt, "composer-model");
    assert!(!label.is_empty());
    let (natural_w, _) = rune::text::measure(&label, &[], loom_app::theme::mono(k.ty.text_xsmall), None);
    assert!(model[2] >= natural_w + 12.0, "idle composer-model {model:?} truncated {label:?} (natural text {natural_w:.1} pt)");

    // 4. Zero CLS when Coordinator transitions idle -> busy (status line appears inline in composer-header).
    rt.update(|s, _| {
        let v = s.view_mut().unwrap();
        v.busy = true;
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "coordinator-status"), "coordinator-status mounts when busy");
    assert_eq!(text_under(&rt, "coordinator-status"), "Thinking…", "status beside Coordinator pill omits repeated Coordinator prefix");
    let status = rect_of(&rt, "coordinator-status");
    assert!(status[1] >= header[1] - 0.5 && status[1] + status[3] <= header[1] + header[3] + 0.5, "coordinator-status {status:?} must sit inline in composer-header {header:?}");
    assert_eq!(rect_of(&rt, "composer"), composer, "0 px CLS on composer when Coordinator becomes busy");
    assert_eq!(rect_of(&rt, "composer-header"), header, "0 px CLS on composer-header when Coordinator becomes busy");
    let busy_model = rect_of(&rt, "composer-model");
    assert!(busy_model[2] >= natural_w + 12.0, "busy composer-model {busy_model:?} truncated {label:?} (natural text {natural_w:.1} pt)");
}

#[test]
fn coordinator_usage_popover_shows_ranked_threads_with_zero_cls_and_no_model_truncation() {
    let mut rt = scene_at("composer-usage-popover", (1280.0, 800.0));
    assert!(has(&rt, "composer-usage"), "usage trigger mounts when project has usage");
    assert!(has(&rt, "coord-usage-popover"), "usage popover opens");
    assert!(has(&rt, "coord-usage-close") && has(&rt, "coord-usage-settings"));

    // Popover sits cleanly above composer-input and shows totals + ranked thread titles (no raw IDs).
    let pop = rect_of(&rt, "coord-usage-popover");
    let input = rect_of(&rt, "composer-input");
    assert!(pop[1] + pop[3] <= input[1] + 0.5, "coord-usage-popover {pop:?} overlaps composer-input {input:?}");
    let pop_text = text_under(&rt, "coord-usage-popover");
    assert!(pop_text.contains("Usage") && pop_text.contains("Total tokens") && pop_text.contains("Threads using the most"), "{pop_text}");
    assert!(!pop_text.contains("t-0001") && !pop_text.contains("t-0003"), "popover must render thread titles, not raw IDs: {pop_text}");
    let t1_rect = rect_of(&rt, "coord-usage-thread:t-0001");
    let t3_rect = rect_of(&rt, "coord-usage-thread:t-0003");
    assert!(t1_rect[1] < t3_rect[1], "t-0001 (474k) must rank above t-0003 (157k): {t1_rect:?} vs {t3_rect:?}");

    // Zero CLS on composer & footer when closing popover and transitioning idle <-> busy.
    let base_composer = rect_of(&rt, "composer");
    let base_actions = rect_of(&rt, "composer-actions");
    click(&mut rt, "composer-usage");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "coord-usage-popover"), "clicking active composer-usage toggles it closed");
    assert_eq!(rect_of(&rt, "composer"), base_composer, "0 px CLS on composer when closing usage popover");
    assert_eq!(rect_of(&rt, "composer-actions"), base_actions, "0 px CLS on composer-actions when closing usage popover");

    // Single-click switch between sibling footer chips and Usage popover.
    click(&mut rt, "composer-usage");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "coord-usage-popover"));
    click(&mut rt, "composer-model");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "model-deck-popover") && !has(&rt, "coord-usage-popover"));
    click(&mut rt, "composer-usage");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "coord-usage-popover") && !has(&rt, "model-deck-popover"));

    // Crowded worst case: 1280x800 Comfortable, Busy (+Stop), long model name, and Usage chip —
    // composer-model must never truncate and composer height must not shift.
    rt.update(|s, _| {
        s.open_menu = None;
        s.projects[0].coordinator = Some(loom_core::model::AgentChoice {
            provider: "pi".into(),
            model: "anthropic/claude-sonnet-5-5".into(),
            effort: "high".into(),
        });
        s.view_mut().unwrap().busy = true;
    });
    rt.frame(1.0 / 60.0);
    let k = loom_app::theme::kit(true);
    let label = text_under(&rt, "composer-model");
    let (natural_w, _) = rune::text::measure(&label, &[], loom_app::theme::mono(k.ty.text_xsmall), None);
    let busy_model = rect_of(&rt, "composer-model");
    assert!(busy_model[2] >= natural_w + 12.0, "crowded busy composer-model {busy_model:?} truncated {label:?} (natural {natural_w:.1} pt)");
    assert_eq!(rect_of(&rt, "composer"), base_composer, "0 px CLS on composer under crowded busy state");

    // Clicking a thread row opens that thread and closes the popover.
    click(&mut rt, "composer-usage");
    rt.frame(1.0 / 60.0);
    click(&mut rt, "coord-usage-thread:t-0001");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "coord-usage-popover"));
    assert_eq!(rt.state.open_thread.as_deref(), Some("t-0001"));
}

#[test]
fn land_confirmation_card_header_truncates_long_titles_without_pill_overflow() {
    use loom_core::model::{ConvBody, ConvEntry};
    use loom_core::remote::PushRelation;

    let long_title = "Audit Loom thread workflow bottlenecks and redundant invalidations across Coordinator and Hub";
    let mut head_heights = Vec::new();
    for (label, size, relation) in [
        ("narrow-2pills", (900.0, 720.0), PushRelation::UpToDate),
        ("standard-2pills", (1280.0, 800.0), PushRelation::UpToDate),
        ("narrow-3pills", (900.0, 720.0), PushRelation::Rewrite),
        ("standard-3pills", (1280.0, 800.0), PushRelation::Rewrite),
    ] {
        let mut rt = scene_at("board-ready", size);
        let slug = rt.state.current.clone().unwrap();
        let mut op = sample_blocked_land_op();
        op.id = format!("rop-long-{label}");
        op.repo = "loom".into();
        op.thread = Some("t-0001".into());
        op.thread_title = Some(long_title.into());
        op.branch = Some("loom/loom/t-0250-fix-land-confirmation-card-header-overflow".into());
        op.reason = Some("All safeguards verified and PR #250 checks are green.".into());
        op.relation = Some(relation);
        op.dropped_total = usize::from(relation == PushRelation::Rewrite);
        op.unsigned_commits = 0;
        op.unsettled_safeguards.clear();
        op.blocker = None;
        op.pr.as_mut().unwrap().number = 250;
        rt.update(|s, _| {
            s.apply(loom_core::hub::UiEvent::RemoteOps { slug: slug.clone(), ops: vec![op.clone()] });
            let v = s.views.get_mut(&slug).unwrap();
            let next_n = v.conv.last().map_or(1, |e| e.n + 1);
            v.conv.push(ConvEntry { n: next_n, ts: 100, body: ConvBody::RemoteOp { op_id: op.id.clone(), text: "land".into() } });
        });
        rt.frame(1.0 / 60.0);
        let op_n = rt.state.views.get(&slug).unwrap().conv.last().unwrap().n;
        let els = rt.elements();
        let find = |k: String| els.iter().find(|e| e.key.as_deref() == Some(k.as_str())).unwrap_or_else(|| panic!("{label}: missing {k}"));
        let (card, head, title, pills) = (find(format!("remote-op:{op_n}")), find(format!("remote-op:{op_n}:head")), find(format!("remote-op:{op_n}:title")), find(format!("remote-op:{op_n}:pills")));
        assert!(pills.rect[0] + pills.rect[2] <= card.rect[0] + card.rect[2] - 13.5, "{label}: pills overflowed");
        assert!(title.rect[0] + title.rect[2] <= pills.rect[0] + 0.5, "{label}: title overlapped pills");
        assert!(title.truncate && title.text_cut && head.rect[3] <= 24.0, "{label}: header check failed");
        head_heights.push((label, head.rect[3]));
    }
    let first_h = head_heights[0].1;
    for (label, h) in &head_heights {
        assert!((h - first_h).abs() < 0.5, "header height shifted for {label}: {h} vs {first_h}");
    }
}

#[test]
fn review_explain_first_ordering_collapse_and_menu_toggle() {
    let mut rt = scene("review-explain-first");
    let paths: Vec<String> = rt.state.diff.files().iter().map(|f| f.path().to_owned()).collect();
    assert_eq!(
        paths,
        vec!["src/cart/total.ts", "package.json", "src/cart/total.test.ts", "package-lock.json"],
        "ExplainFirst orders Core -> Config -> Test -> Generated"
    );
    assert!(!rt.state.diff.collapsed(0) && !rt.state.diff.collapsed(1), "Core and Config stay expanded");
    assert!(rt.state.diff.collapsed(2) && rt.state.diff.collapsed(3), "Test and Lockfile auto-collapse");
    assert_eq!(text_under(&rt, "diff-tier:2"), "Test");
    assert_eq!(text_under(&rt, "diff-tier:3"), "Lockfile");

    // Toggle to Alphabetical via the Review overflow menu.
    click(&mut rt, "review-menu");
    assert!(has(&rt, "review-order"));
    assert!(text_under(&rt, "review-order").contains("Order: Explain first"));
    click(&mut rt, "review-order");
    assert_eq!(rt.state.diff_order, loom_core::review::DiffOrder::Alphabetical);
    let alpha_paths: Vec<String> = rt.state.diff.files().iter().map(|f| f.path().to_owned()).collect();
    assert_eq!(
        alpha_paths,
        vec!["package-lock.json", "package.json", "src/cart/total.test.ts", "src/cart/total.ts"],
        "Alphabetical sorts strictly by path"
    );
    assert!((0..4).all(|fi| !rt.state.diff.collapsed(fi)), "Alphabetical expands every file");

    // Toggle back to ExplainFirst: muted files re-collapse and stay last.
    click(&mut rt, "review-menu");
    assert!(text_under(&rt, "review-order").contains("Order: Alphabetical"));
    click(&mut rt, "review-order");
    assert_eq!(rt.state.diff_order, loom_core::review::DiffOrder::ExplainFirst);
    assert!(rt.state.diff.collapsed(2) && rt.state.diff.collapsed(3));
}

#[test]
fn review_advisor_walkthrough_stepping_and_fix_this_dispatch() {
    let mut rt = scene("review-advisor-findings");
    assert!(has(&rt, "review-advisor-inline") && has(&rt, "review-advisor-prev") && has(&rt, "review-advisor-next"));
    assert!(has(&rt, "review-advisor-loc:0") && has(&rt, "review-advisor-fix:0") && has(&rt, "review-advisor-inline-fix:0"));
    assert_eq!(text_under(&rt, "review-advisor-progress"), "1 / 2");

    click(&mut rt, "review-advisor-next");
    assert_eq!(text_under(&rt, "review-advisor-progress"), "2 / 2");
    assert!(has(&rt, "review-advisor-inline") && has(&rt, "review-advisor-near") && text_under(&rt, "review-advisor-near") == "near line 71");
    click(&mut rt, "review-advisor-inline-close");
    assert!(!has(&rt, "review-advisor-inline") && has(&rt, "review-advisor-walk"));
    click(&mut rt, "review-advisor-loc:0");
    assert!(has(&rt, "review-advisor-inline") && text_under(&rt, "review-advisor-progress") == "1 / 2");
    click(&mut rt, "review-advisor-fix:0");
    assert!(rt.state.review.as_ref().unwrap().sent_findings.contains(&0));
    assert_eq!((text_under(&rt, "review-advisor-fix:0").as_str(), text_under(&rt, "review-advisor-inline-fix:0").as_str()), ("Sent", "Sent"));

    let f = Fake::new(
        "ui-advisor-fix",
        json!([
            coord("build", "Started.", json!([{"type": "start_thread", "title": "Build it", "prompt": "turn one", "repo": "demo", "kind": "code"}])),
            quiet_reports(),
            {"when": {"role": "thread", "contains": "turn one"}, "script": [{"fs": {"write": "a.txt", "content": "one\ntwo\nthree\n"}}, {"git_commit": "one"}, {"report": {"status": "done", "summary": "Did turn one"}}]},
            {"when": {"role": "thread", "contains": "Fix only this Advisor finding"}, "script": [{"fs": {"write": "a.txt", "content": "one\nfixed\nthree\n"}}, {"git_commit": "fix finding"}, {"report": {"status": "done", "summary": "Fixed finding"}}]},
        ]),
    );
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "ready", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::ReadyForReview));
    open_review(&mut rt);
    rt.update(|s, _| {
        use loom_core::advisor::{AdvisorRecord, Category, Finding, ReviewStatus, Severity, Verdict};
        let head = s.thread("t-0001").and_then(|t| t.git.head.clone()).unwrap_or_default();
        s.apply(loom_core::hub::UiEvent::AdvisorReview {
            slug: "demo".into(), tid: "t-0001".into(),
            record: AdvisorRecord {
                head, status: ReviewStatus::Done, verdict: Verdict::Findings, provider: "pi".into(),
                model: "anthropic/claude-opus-5-5".into(), effort: "high".into(),
                findings: vec![Finding { severity: Severity::Major, category: Category::Defect, location: "a.txt:2".into(), title: "Line two needs fix".into(), detail: "Replace placeholder text on line two.".into(), escalate: false, safeguard: None, check_id: None }],
                ..AdvisorRecord::default()
            },
        });
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "review-advisor-walk");
    assert!(has(&rt, "review-advisor-inline-fix:0"));
    click(&mut rt, "review-advisor-inline-fix:0");
    pump_until(&mut rt, 15.0, "thread processed scoped fix", |rt| {
        rt.state.view().and_then(|v| v.transcripts.get("t-0001")).is_some_and(|xs| xs.iter().any(|item| item.text().contains("Fix only this Advisor finding") && item.text().contains("a.txt:2")))
    });
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn review_advisor_checks_inline_confirm_dismiss_and_batch_dismiss_with_undo() {
    use loom_core::checks::{Check, Origin, Status};

    // Single open Origin::Advisor check: inline Confirm + Dismiss show; batch Dismiss stays hidden (<2).
    let mut rt = scene("review-advisor-findings");
    assert!(has(&rt, "check:1:confirm"), "open Origin::Advisor check must expose 1-click inline Confirm");
    assert!(has(&rt, "check:1:dismiss"), "open Origin::Advisor check must expose 1-click inline Dismiss");
    assert!(!has(&rt, "review-dismiss-advisor-checks"), "batch Dismiss must stay hidden when <2 open Advisor checks");

    // 1-click inline Confirm settles the Advisor check immediately.
    click(&mut rt, "check:1:confirm");
    assert!(!has(&rt, "check:1:dismiss"), "confirmed Advisor check should no longer show inline Dismiss");

    // Two open Origin::Advisor checks + one open Coordinator check: batch Dismiss appears for Advisor checks only.
    let mut rt2 = scene("review-advisor-findings");
    rt2.update(|s, _| {
        let v = s.view_mut().unwrap();
        v.checks.insert("t-0001".into(), vec![
            Check::new(1, "Guard null pointer in parser", Origin::Advisor, 100),
            Check::new(2, "Check lease flag on push", Origin::Advisor, 101),
            Check { status: Status::Open, ..Check::new(3, "Unit tests pass", Origin::Coordinator, 102) },
        ]);
    });
    rt2.frame(1.0 / 60.0);
    assert!(has(&rt2, "check:1:confirm") && has(&rt2, "check:1:dismiss"));
    assert!(has(&rt2, "check:2:confirm") && has(&rt2, "check:2:dismiss"));
    assert!(!has(&rt2, "check:3:dismiss"), "non-Advisor checks keep calm menu without inline Dismiss");
    assert!(has(&rt2, "review-dismiss-advisor-checks"), "batch Dismiss must appear when >=2 open Advisor checks");
    assert_eq!(text_under(&rt2, "review-dismiss-advisor-checks"), "Dismiss 2 Advisor checks");

    // Pressing batch Dismiss emits an Undo toast with LocalUndo::RestoreChecks for the 2 Advisor checks.
    click(&mut rt2, "review-dismiss-advisor-checks");
    assert!(rt2.state.toasts.iter().any(|t| t.text == "Dismissed 2 Advisor checks" && t.local_undo.is_some()));
    assert!(has(&rt2, "undo"), "batch Dismiss must surface Undo toast");
}

#[test]
fn f03_review_advisor_walk_through_expands_shows_out_of_diff_finding_and_exits() {
    use loom_core::advisor::{Category, Finding, Severity};

    let mut rt = scene("review-advisor-findings");
    rt.update(|s, _| {
        s.advisor_open.clear();
        s.close_advisor_walkthrough();
        let rec = s.view_mut().unwrap().advisors.get_mut("t-0001").unwrap();
        rec.findings = vec![
            Finding {
                severity: Severity::Major,
                category: Category::Defect,
                location: "src/outside_diff.rs:42".into(),
                title: "Caller outside diff still assumes old tax signature".into(),
                detail: "Update the untouched caller or add a compatibility wrapper.".into(),
                escalate: false,
                safeguard: None,
                check_id: None,
            },
            Finding {
                severity: Severity::Minor,
                category: Category::UnprovedSafeguard,
                location: String::new(),
                title: "Missing end-to-end verification evidence".into(),
                detail: "Run the full verification command on this branch.".into(),
                escalate: false,
                safeguard: None,
                check_id: None,
            },
        ];
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "review-advisor-details") && has(&rt, "review-advisor-walk"));

    // Clicking Walk through expands the card, displays the out-of-diff finding, and shows Exit.
    click(&mut rt, "review-advisor-walk");
    assert!(has(&rt, "review-advisor-details"), "Walk through must expand the Advisor findings card");
    assert!(has(&rt, "review-advisor-finding:0") && has(&rt, "review-advisor-nodiff:0") && has(&rt, "review-advisor-nodiff-note:0"));
    assert!(has(&rt, "review-advisor-fix:0") && has(&rt, "review-advisor-exit"));
    assert_eq!(text_under(&rt, "review-advisor-progress"), "1 / 2");

    // Next steps cleanly to the locationless finding too.
    click(&mut rt, "review-advisor-next");
    assert_eq!(text_under(&rt, "review-advisor-progress"), "2 / 2");
    assert!(has(&rt, "review-advisor-finding:1") && has(&rt, "review-advisor-nodiff:1") && has(&rt, "review-advisor-nodiff-note:1"));

    // Exit leaves walkthrough mode cleanly and restores Walk through.
    click(&mut rt, "review-advisor-exit");
    assert!(!has(&rt, "review-advisor-exit") && has(&rt, "review-advisor-walk"));
}

#[test]
fn review_moved_comment_reanchoring_shows_moved_badge() {
    let rt = scene("review-comments");
    assert!(has(&rt, "comment:1") && !has(&rt, "comment:1:moved"), "exact comment keeps no moved badge");
    assert!(has(&rt, "comment:4") && has(&rt, "comment:4:moved"), "moved comment attaches inline with moved badge");
    assert_eq!(text_under(&rt, "comment:4:moved"), "moved from line 12");
    assert!(has(&rt, "review-adrift") && has(&rt, "comment:3"), "truly gone comment falls back to review-adrift");
}

#[test]
fn inline_nit_edit_opens_cancels_on_escape_saves_and_is_read_only_in_tour() {
    let f = Fake::new("nit-edit-ui", build_rules());
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "ready", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::ReadyForReview));

    open_review(&mut rt);
    pump_until(&mut rt, 5.0, "row edit trigger", |rt| has(rt, "diff-edit:0:2"));
    click(&mut rt, "diff-edit:0:2");
    pump_until(&mut rt, 5.0, "nit-edit card mounted", |rt| has(rt, "nit-edit-card") && has(rt, "nit-edit-input"));
    assert!(btn_disabled(&rt, "nit-edit-save"));

    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "nit-edit-card") && rt.state.screen == Screen::Review);

    click(&mut rt, "diff-edit:0:2");
    pump_until(&mut rt, 5.0, "nit-edit card remounted", |rt| has(rt, "nit-edit-input"));
    rt.update(|s, _| { if let Some(ne) = &mut s.nit_edit { ne.edit = rune::TextEdit::new("two-fixed"); } });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "nit-edit-save");
    pump_until(&mut rt, 15.0, "nit edit saved and closed", |rt| !has(rt, "nit-edit-card") && rt.state.toasts.iter().any(|t| t.text == "Saved line 2 in a.txt"));

    let wt = std::path::PathBuf::from(&rt.state.thread("t-0001").unwrap().cwd);
    assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap(), "one\ntwo-fixed\nthree\n");

    rt.update(|s, _| {
        s.screen = Screen::Main;
        s.checkpoints = Some("t-0001".into());
        s.send(Command::LoadCheckpoints { slug: "demo".into(), tid: "t-0001".into() });
    });
    pump_until(&mut rt, 10.0, "Review edit checkpoint shown", |rt| has(rt, "checkpoints") && text_under(rt, "checkpoints").contains("Review edit"));

    rt.update(loom_app::view::tour::open);
    rt.frame(1.0 / 60.0);
    rt.update(|s, _| {
        s.nit_edit = Some(loom_app::state::NitEdit { path: "src/rate_limiter.rs".into(), line: 1, expected: "old".into(), edit: rune::TextEdit::new("new"), saving: true });
        s.send(Command::EditDiffLine { slug: loom_core::tour::TOUR_SLUG.into(), tid: "t-0001".into(), path: "src/rate_limiter.rs".into(), line: 1, expected: "old".into(), replacement: "new".into() });
    });
    assert!(!rt.state.nit_edit.as_ref().unwrap().saving);
    assert!(rt.state.writes.error("nit-edit").is_some_and(|e| e.contains("read-only")));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn thread_context_popover_and_opt_in_prompt_snapshot_sheet() {
    let rules = json!([
        coord("build", "Started **Build it**.", json!([{"type": "start_thread", "title": "Build it", "prompt": "turn one", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "turn one"}, "script": [{"fs": {"write": "a.txt", "content": "one\n"}}, {"git_commit": "one"}, {"report": {"status": "done", "summary": "Did turn one"}}]},
        {"when": {"role": "thread", "contains": "turn two"}, "script": [{"report": {"status": "done", "summary": "Did turn two"}}]},
    ]);
    let f = Fake::new("ctx-xray-ui", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "ready", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::ReadyForReview));

    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "thread context trigger visible", |rt| has(rt, "thread-context"));

    // Click trigger -> opens 300 pt Floating popover; View last prompt hidden while opt-in is off.
    click(&mut rt, "thread-context");
    pump_until(&mut rt, 5.0, "context popover open", |rt| has(rt, "thread-context-popover"));
    assert!(!has(&rt, "thread-context-view-prompt"), "prompt snapshots off by default");
    let pop_text = text_under(&rt, "thread-context-popover");
    assert!(pop_text.contains("Context fill") && pop_text.contains("Latest cache hit"), "{pop_text}");

    // Clicking the trigger again closes the popover.
    click(&mut rt, "thread-context");
    pump_until(&mut rt, 5.0, "context popover closed", |rt| !has(rt, "thread-context-popover"));

    // Enable Prompt snapshots in Project Settings > Workflow.
    rt.update(|s, _| {
        s.open_project_settings();
        s.settings_tab = SettingsTab::Workflow;
    });
    pump_until(&mut rt, 5.0, "prompt snapshots toggle", |rt| has(rt, "settings-prompt-snapshots"));
    reveal(&mut rt, "settings-prompt-snapshots");
    click(&mut rt, "settings-prompt-snapshots");
    pump_until(&mut rt, 5.0, "prompt snapshots persisted", |rt| rt.state.project().is_some_and(|p| p.prompt_snapshots));

    // Return to thread and send turn two -> captures snapshot and emits UiEvent::PromptSnapshot.
    rt.update(|s, _| {
        s.leave_settings();
        s.open_thread("t-0001");
    });
    pump_until(&mut rt, 5.0, "thread view", |rt| has(rt, "thread-composer-input"));
    click(&mut rt, "thread-composer-input");
    type_text(&mut rt, "turn two please");
    enter(&mut rt);
    pump_until(&mut rt, 20.0, "turn two done + snapshot arrived", |rt| {
        rt.state.thread("t-0001").is_some_and(|t| t.turns == 2)
            && rt.state.view().and_then(|v| v.prompt_snapshots.get("t-0001")).is_some()
    });

    // Open Context popover -> View last prompt opens the read-only prompt snapshot dialog.
    click(&mut rt, "thread-context");
    pump_until(&mut rt, 5.0, "view last prompt button", |rt| has(rt, "thread-context-view-prompt"));
    click(&mut rt, "thread-context-view-prompt");
    pump_until(&mut rt, 5.0, "prompt snapshot dialog", |rt| has(rt, "prompt-snapshot-dialog") && has(rt, "prompt-snapshot-well"));
    assert!(text_under(&rt, "prompt-snapshot-well").contains("turn two please"));

    // Close dialog via its Close button.
    click(&mut rt, "close");
    pump_until(&mut rt, 5.0, "prompt snapshot dialog closed", |rt| !has(rt, "prompt-snapshot-dialog"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn pr_stack_popover_review_verdict_and_fork_checkout_dialogs_work() {
    let find_el = |rt: &Runtime<UiState>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element {key}"))
    };

    // 1. Thread stack escalator chip & Details popover: 2/3 chip, 3 layers listed inline, 1-click jump to 1/3.
    let mut rt = scene("thread-stack-popover");
    assert!(text_under(&rt, "thread-stack").contains("2/3"), "{}", text_under(&rt, "thread-stack"));
    assert!(has(&rt, "thread-details-popover"));
    assert!(has(&rt, "thread-stack-layer:t-0001") && has(&rt, "thread-stack-layer:t-0007") && has(&rt, "thread-stack-layer:t-0008"));
    assert!(text_under(&rt, "thread-stack-verdict").contains("Sign each PR at Land"));
    click(&mut rt, "thread-stack-layer:t-0001");
    assert_eq!(rt.state.open_thread.as_deref(), Some("t-0001"));
    assert!(!has(&rt, "thread-details-popover"));

    // 2. Review PR stack: 2/3 chip beside PR #132, stack verdict in after_banner, Merge disabled.
    let rt = scene("review-pr-stack");
    assert_eq!(text_under(&rt, "review-stack").trim(), "2/3");
    assert!(text_under(&rt, "review-after").contains("Stack 2/3") && text_under(&rt, "review-after").contains("Sign each PR at Land"));
    assert!(find_el(&rt, "review-merge").disabled, "layer 2/3 Merge must remain disabled until layer 1/3 lands");

    // 3. Ready to land stack: compact 1/3 & 2/3 chips and expanded stack verdict in Details.
    let rt = scene("ready-stack");
    assert_eq!(text_under(&rt, "needs-stack:t-0001").trim(), "1/3");
    assert_eq!(text_under(&rt, "needs-stack:t-0007").trim(), "2/3");
    assert!(text_under(&rt, "board-ready:t-0007:stack-verdict").contains("Stack 2/3"));

    // 4. Fork dialog via thread ⋯ menu & Check out PR dialog via ⌘K palette.
    let mut rt = scene("thread-open");
    click(&mut rt, "thread-menu");
    assert!(has(&rt, "thread-menu-fork"));
    click(&mut rt, "thread-menu-fork");
    assert!(has(&rt, "fork-thread-dialog"));
    click(&mut rt, "fork-cancel");
    assert!(!has(&rt, "fork-thread-dialog"));

    // Open Check out PR dialog from palette when pull_requests is enabled.
    rt.update(|s, _| {
        if let Some(p) = s.projects.first_mut() {
            p.pull_requests = Some(true);
        }
        s.palette_open = true;
        s.palette_query = rune::TextEdit::new("Check out PR");
    });
    rt.frame(1.0 / 60.0);
    enter(&mut rt);
    assert!(has(&rt, "checkout-pr-dialog"));
    assert!(find_el(&rt, "checkout-pr-submit").disabled, "empty PR ref disables submit");
    rt.update(|s, _| s.checkout_pr_dialog.pr_ref = rune::TextEdit::new("#42"));
    rt.frame(1.0 / 60.0);
    assert!(!find_el(&rt, "checkout-pr-submit").disabled);
    click(&mut rt, "checkout-pr-cancel");
    assert!(!has(&rt, "checkout-pr-dialog"));
}

#[test]
fn review_file_header_toggle_and_row_comment_support_keyboard_focus_and_scoped_labels() {
    let mut rt = scene("review");
    let first_path = rt.state.diff.files()[0].path().to_owned();

    // File header disclosure takes keyboard focus, exposes file-scoped label, and toggles on Space.
    let tree = rt.accessibility_json();
    let toggle = common::a11y::node(&tree, "review-file-toggle:0").expect("file 0 toggle in a11y tree");
    assert_eq!(toggle["role"].as_str(), Some("button"));
    assert_eq!(toggle["name"].as_str(), Some(format!("Collapse {first_path}").as_str()));
    assert!(common::a11y::has_state(toggle, "expanded"));
    assert!(!rt.state.diff.collapsed(0));

    assert!(rt.accessibility_action("review-file-toggle:0", rune::accesskit::Action::Focus, None));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.presented_focus_key(), Some("review-file-toggle:0"));

    rt.key(rune::KeyEvent { key: rune::Key::Text(" ".into()), mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.diff.collapsed(0), "Space collapses file 0");
    let tree = rt.accessibility_json();
    let toggle = common::a11y::node(&tree, "review-file-toggle:0").expect("collapsed toggle");
    assert_eq!(toggle["name"].as_str(), Some(format!("Expand {first_path}").as_str()));
    assert!(common::a11y::has_state(toggle, "collapsed"));

    rt.key(rune::KeyEvent { key: rune::Key::Text(" ".into()), mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.diff.collapsed(0), "second Space expands file 0");

    // Row-scoped comment button takes keyboard focus and opens comment-draft-input on Space.
    let comment_el = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("diff-comment:0:") && !k.contains(":old:"))
        })
        .expect("a Side::New diff-comment button in file 0");
    let comment_key = comment_el.key.clone().unwrap();
    let line_num: u32 = comment_key.strip_prefix("diff-comment:0:").unwrap().parse().unwrap();
    assert!(comment_el.focusable, "{comment_key} must be keyboard-focusable");
    assert_eq!(comment_el.role, "button");
    assert_eq!(comment_el.label.as_deref(), Some(format!("Comment on {first_path} line {line_num}").as_str()));

    assert!(rt.accessibility_action(&comment_key, rune::accesskit::Action::Focus, None));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.presented_focus_key(), Some(comment_key.as_str()));

    rt.key(rune::KeyEvent { key: rune::Key::Text(" ".into()), mods: rune::Mods::default() });
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "comment-draft-input"), "Space on {comment_key} opens comment draft");
    assert_eq!(rt.presented_focus_key(), Some("input"), "focus moves into comment-draft-input's text field");
    type_text(&mut rt, "Check edge case");
    assert_eq!(rt.state.comment_edit.text, "Check edge case");
    let draft = rt.state.comment_draft.as_ref().expect("comment draft state");
    assert_eq!((draft.path.as_str(), draft.line), (first_path.as_str(), line_num));

    // Explain-first scene preserves file-scoped Expand labels on auto-collapsed muted files and tier tags.
    let ef = scene("review-explain-first");
    assert_eq!(text_under(&ef, "diff-tier:2"), "Test");
    assert_eq!(text_under(&ef, "diff-tier:3"), "Lockfile");
    let ef_tree = ef.accessibility_json();
    let muted_path = ef.state.diff.files()[2].path().to_owned();
    let muted_toggle = common::a11y::node(&ef_tree, "review-file-toggle:2").expect("collapsed muted file toggle");
    assert_eq!(muted_toggle["name"].as_str(), Some(format!("Expand {muted_path}").as_str()));
    assert!(common::a11y::has_state(muted_toggle, "collapsed"));
}

fn assert_verification_option_c_mode(dark: bool) {
    use loom_core::autopilot::AutopilotStage;
    use loom_core::model::Appearance;

    let mode = if dark { "dark" } else { "light" };
    let mut rt = scene("review-artifacts");
    rt.update(|s, _| {
        let cfg = loom_core::model::Config {
            appearance: if dark { Appearance::Dark } else { Appearance::Light },
            ..loom_core::model::Config::default()
        };
        s.app_settings = Some(loom_core::hub::AppSettings { cfg, home: std::path::PathBuf::new(), worktree_root: std::path::PathBuf::new(), gh: None });
        if let Some(v) = s.view_mut() { v.checks.remove("t-0001"); }
        (s.projects[0].autopilot, s.projects[0].autopilot_fix_verification) = (None, None);
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.dark(true), dark, "{mode}: appearance mismatch");

    // Auto-pilot OFF baseline: no Auto-pilot chrome, bundled Neutral button reads "Ask thread to fix all (1)".
    assert!(!has(&rt, "review-verification-autopilot-pill") && !has(&rt, "review-verification-autopilot-status"), "{mode}: no autopilot chrome when off");
    assert_eq!(text_under(&rt, "review-verification-fix-all").trim(), "Ask thread to fix all (1)", "{mode}: off label mismatch");
    let find_fill = |rt: &Runtime<UiState>, key: &str| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).map(|e| e.fill)
    };
    let neutral_fill_off = find_fill(&rt, "review-verification-fix-all");
    assert!(neutral_fill_off.is_some(), "{mode}: bundled button must render with a Neutral fill");
    assert_ne!(neutral_fill_off, find_fill(&rt, "review-merge"), "{mode}: bundled button must be Neutral, never Contrast");

    let rects = [
        ("review-artifacts", rect_of(&rt, "review-artifacts")),
        ("review-artifacts-toggle", rect_of(&rt, "review-artifacts-toggle")),
        ("review-artifacts-body", rect_of(&rt, "review-artifacts-body")),
        ("review-verification-actions", rect_of(&rt, "review-verification-actions")),
        ("review-diff", rect_of(&rt, "review-diff")),
    ];
    assert!((rects[1].1[3] - 28.0).abs() < 0.01, "{mode}: header must preserve exact 28 pt baseline height, got {}", rects[1].1[3]);
    let check_cls = |rt: &Runtime<UiState>, phase: &str| {
        for (key, want) in rects {
            assert_eq!(rect_of(rt, key), want, "{mode} ({phase}): 0 px CLS on {key}");
        }
    };

    // Explicit `autopilot = Some(false)` renders identically to default `None`.
    rt.update(|s, _| { s.projects[0].autopilot = Some(false); });
    rt.frame(1.0 / 60.0);
    check_cls(&rt, "explicit-off");
    assert_eq!(text_under(&rt, "review-verification-fix-all").trim(), "Ask thread to fix all (1)");

    // Auto-pilot ON (idle): label becomes "Fix 1 with Auto-pilot", still Neutral, 0 px CLS.
    rt.update(|s, _| { (s.projects[0].autopilot, s.projects[0].autopilot_fix_verification) = (Some(true), Some(true)); });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "review-verification-autopilot-pill") && !has(&rt, "review-verification-autopilot-status"));
    assert_eq!(text_under(&rt, "review-verification-fix-all").trim(), "Fix 1 with Auto-pilot");
    assert_eq!(find_fill(&rt, "review-verification-fix-all"), neutral_fill_off, "{mode}: button stays Neutral when Auto-pilot on");
    assert_ne!(find_fill(&rt, "review-verification-fix-all"), find_fill(&rt, "review-merge"), "{mode}: review-merge remains sole Contrast");
    check_cls(&rt, "autopilot-idle");

    // Auto-pilot ON + `FixingVerification` active: calm Loom Indigo pill + status, still Neutral button, 0 px CLS.
    rt.update(|s, _| {
        if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
            t.autopilot_state.record_dispatch(AutopilotStage::FixingVerification, "verification:cargo:cart".into());
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "review-verification-autopilot-pill") && text_under(&rt, "review-verification-autopilot-pill").contains("Fixing · 1/3"));
    assert!(has(&rt, "review-verification-autopilot-status") && text_under(&rt, "review-verification-autopilot-status").contains("Auto-pilot fixing verification (1/3)"));
    assert_eq!(text_under(&rt, "review-verification-fix-all").trim(), "Fixing with Auto-pilot…");
    assert_ne!(find_fill(&rt, "review-verification-fix-all"), find_fill(&rt, "review-merge"), "{mode}: button stays non-Contrast during FixingVerification");
    check_cls(&rt, "fixing-verification");
}

fn assert_halted_autopilot_falls_back_to_manual_button() {
    use loom_core::autopilot::AutopilotStage;
    let mut rt = scene("review-artifacts");
    rt.update(|s, _| { (s.projects[0].autopilot, s.projects[0].autopilot_fix_verification) = (Some(true), Some(true)); });
    for (stage, paused, label) in [
        (AutopilotStage::CircuitTripped, false, "circuit-tripped"),
        (AutopilotStage::PausedForHuman, false, "paused-for-human"),
        (AutopilotStage::Idle, true, "paused-by-user"),
    ] {
        rt.update(|s, _| {
            if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
                t.autopilot_state.stage = stage;
                t.autopilot_state.paused_by_user = paused;
            }
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(text_under(&rt, "review-verification-fix-all").trim(), "Ask thread to fix all (1)", "{label}: must fall back to manual button rather than skipping Resume");
    }
    for (stage, label) in [(AutopilotStage::RunningAdvisor, "running-advisor"), (AutopilotStage::Rebasing, "rebasing")] {
        rt.update(|s, _| {
            if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
                t.autopilot_state.stage = stage;
                t.autopilot_state.paused_by_user = false;
            }
        });
        rt.frame(1.0 / 60.0);
        let tree = rt.accessibility_json();
        assert!(common::a11y::node(&tree, "review-verification-fix-all").is_some_and(|btn| common::a11y::has_state(btn, "disabled")), "{label}: Fix button must be disabled while {label}");
    }
}

#[test]
fn verification_autopilot_option_c_neutral_button_zero_cls_dark_and_light() {
    let pop = scene("autopilot-popover");
    assert!(has(&pop, "autopilot-popover-advanced"), "autopilot-popover exposes advanced link");
    let mut sw = scene("settings-workflow");
    sw.update(|s, _| s.disclosures.autopilot_settings = loom_app::state::Disclosure::Open);
    sw.frame(1.0 / 60.0);
    assert!(has(&sw, "settings-autopilot-fix-verification"), "Project Settings > Workflow exposes fix-verification switch");
    let mut lsa = scene("loom-settings-agents");
    lsa.update(|s, _| s.disclosures.autopilot_settings = loom_app::state::Disclosure::Open);
    lsa.frame(1.0 / 60.0);
    assert!(has(&lsa, "loom-settings-autopilot-fix-verification"), "Loom Settings > Agents exposes fix-verification switch");
    for dark in [true, false] {
        assert_verification_option_c_mode(dark);
    }
    assert_halted_autopilot_falls_back_to_manual_button();
}

fn tall_review_checks_and_advisor(v: &mut loom_app::state::ProjectView) {
    use loom_core::advisor::{AdvisorRecord, Category, Finding, ReviewStatus, Severity, Verdict};
    use loom_core::checks::{Check, Evidence, Origin, Status};

    let head = v.threads.iter().find(|t| t.id == "t-0001").and_then(|t| t.git.head.clone()).unwrap_or_else(|| "d341bf5".into());
    let mut checks: Vec<Check> = (1..=7)
        .map(|id| Check {
            id,
            text: format!("Safeguard {id}: verify diff and tests pass cleanly on this branch"),
            why: Some("Prevent regression".into()),
            origin: Origin::Agent,
            status: Status::Verified,
            evidence: Some(Evidence { text: format!("./bin/agent-cli test --filter check_{id} -> passed=7 failed=0"), head: Some(head.clone()), seen: loom_core::checks::Seen::NotSeen, ..Evidence::default() }),
            ..Check::default()
        })
        .collect();
    checks.push(Check { id: 8, text: "Unsettled safeguard: confirm Review screen scrolls smoothly with all cards expanded".into(), why: Some("Flagged by advisor".into()), origin: Origin::Advisor, status: Status::Open, ..Check::default() });
    v.checks.insert("t-0001".into(), checks);
    v.advisors.insert(
        "t-0001".into(),
        AdvisorRecord {
            head,
            provider: "anthropic".into(),
            model: "claude-opus-4-6".into(),
            effort: "high".into(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            findings: vec![
                Finding { severity: Severity::Blocker, category: Category::Defect, title: "Viewport starvation".into(), location: "crates/loom-app/src/view/review.rs:612".into(), detail: "Header cards starve diff".into(), escalate: true, safeguard: Some("Verify scrollability".into()), check_id: Some(8) },
                Finding { severity: Severity::Minor, category: Category::Defect, title: "Scroll anchor".into(), location: "crates/loom-app/src/view/review.rs:1966".into(), detail: "Keep toggle anchored on expand/collapse".into(), escalate: false, safeguard: None, check_id: None },
            ],
            cost_usd: Some(0.42),
            ..AdvisorRecord::default()
        },
    );
}

fn tall_review_verification() -> loom_core::artifacts::VerificationBundle {
    use loom_core::artifacts::{TestFailure, TurnArtifacts, VerificationBundle, VisualArtifact};
    use std::path::PathBuf;

    VerificationBundle {
        turns: vec![
            TurnArtifacts {
                turn: 3,
                items: vec![
                    VisualArtifact { name: "review-dark.png".into(), rel: "turn-3/review-dark.png".into(), abs: PathBuf::from("/tmp/review-dark.png"), turn: 3, size: 1024 },
                    VisualArtifact { name: "review-light.png".into(), rel: "turn-3/review-light.png".into(), abs: PathBuf::from("/tmp/review-light.png"), turn: 3, size: 1024 },
                ],
            },
            TurnArtifacts {
                turn: 1,
                items: vec![VisualArtifact { name: "autopilot-dark.png".into(), rel: "turn-1/autopilot-dark.png".into(), abs: PathBuf::from("/tmp/autopilot-dark.png"), turn: 1, size: 1024 }],
            },
        ],
        failures: (0..5)
            .map(|i| TestFailure {
                turn: 3,
                suite: "gate".into(),
                test_name: format!("check_suite::failure_{i}"),
                location: Some(format!("crates/loom-core/src/artifacts.rs:{}", 200 + i * 10)),
                summary: format!("check=failure_{i} ok=False summary=assertion failed"),
                excerpt: format!("panicked at crates/loom-core/src/artifacts.rs:{}", 200 + i * 10),
                command: "./bin/agent-cli gate".into(),
                exit_code: Some(1),
            })
            .collect(),
    }
}

fn populate_tall_review(rt: &mut Runtime<UiState>, dark: bool) {
    use loom_core::model::Appearance;
    use std::path::PathBuf;

    rt.update(|s, _| {
        let cfg = loom_core::model::Config { appearance: if dark { Appearance::Dark } else { Appearance::Light }, ..loom_core::model::Config::default() };
        s.app_settings = Some(loom_core::hub::AppSettings { cfg, home: PathBuf::new(), worktree_root: PathBuf::new(), gh: None });
        if let Some(v) = s.view_mut() { tall_review_checks_and_advisor(v); }
        if let Some(rev) = &mut s.review {
            rev.modified_tests = vec!["crates/loom-app/tests/ui_phase3b.rs:1960".into()];
            rev.sections.artifacts_open = true;
            rev.verification = tall_review_verification();
        }
    });
    // Two frames so `memo::layout("review-body")` settles to the real viewport height.
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
}

#[test]
fn review_above_cap_preserves_diff_room_across_viewport_heights() {
    for body_h in [400.0_f32, 600.0, 760.0, 900.0] {
        let cap = loom_app::view::review::review_above_cap(body_h);
        assert!(cap >= 120.0, "body_h={body_h}: header cap {cap} too small");
        assert!(body_h - cap >= 220.0 - 0.01, "body_h={body_h}: diff room {} < 220", body_h - cap);
    }
    for body_h in [200.0_f32, 300.0, 360.0] {
        let cap = loom_app::view::review::review_above_cap(body_h);
        assert!(cap <= body_h * 0.52 + 0.01, "body_h={body_h}: cap {cap} exceeded 52%");
        assert!(body_h - cap >= body_h * 0.50 - 0.01, "body_h={body_h}: short-pane diff room {} < 50%", body_h - cap);
    }
}

fn scroll_key_into_view(rt: &mut Runtime<UiState>, container: &str, key: &str, dy: f32) -> [f32; 4] {
    let c = rect_of(rt, container);
    let (wx, wy) = (c[0] + c[2] * 0.5, c[1] + c[3] * 0.5);
    for _ in 0..24 {
        let r = rect_of(rt, key);
        if r[1] >= c[1] + 4.0 && r[1] + r[3] <= c[1] + c[3] - 4.0 {
            return r;
        }
        rt.wheel(wx, wy, dy);
        rt.frame(0.1);
    }
    rect_of(rt, key)
}

fn assert_toggle_anchor_stable(rt: &mut Runtime<UiState>, key: &str, mode: &str) {
    let before = rect_of(rt, key);
    click(rt, key);
    rt.frame(1.0 / 60.0);
    let after_first = rect_of(rt, key);
    assert!((after_first[1] - before[1]).abs() <= 2.0, "{mode}: {key} jumped on first toggle ({} -> {})", before[1], after_first[1]);
    click(rt, key);
    rt.frame(1.0 / 60.0);
    let after_second = rect_of(rt, key);
    assert!((after_second[1] - after_first[1]).abs() <= 2.0, "{mode}: {key} jumped on second toggle ({} -> {})", after_first[1], after_second[1]);
}

#[test]
fn tall_review_screen_remains_scrollable_and_preserves_anchor_dark_and_light() {
    for dark in [true, false] {
        let mode = if dark { "dark" } else { "light" };
        let mut rt = scene("review-artifacts");
        populate_tall_review(&mut rt, dark);

        let body_r = rect_of(&rt, "review-body");
        let above_r = rect_of(&rt, "review-above-scroll");
        let list_r = rect_of(&rt, "review-above-list");
        let diff_r = rect_of(&rt, "review-diff");
        let cap = loom_app::view::review::review_above_cap(body_r[3]);

        assert!(above_r[3] <= cap + 1.0, "{mode}: review-above-scroll height {} exceeded cap {cap}", above_r[3]);
        assert!(list_r[3] > above_r[3] + 100.0, "{mode}: tall header cards ({}) must overflow bounded viewport ({})", list_r[3], above_r[3]);
        assert!(diff_r[3] >= 220.0, "{mode}: review-diff must keep >= 220 pt height when all cards expanded, got {}", diff_r[3]);

        // Scroll `review-above-scroll` to the bottom without collapsing any card and verify the
        // bottom-most Verification failure + action button become visible and reachable.
        let fix_y_before = rect_of(&rt, "review-verification-fix-all")[1];
        assert!(fix_y_before > above_r[1] + above_r[3], "{mode}: bottom action starts below scroll fold before scrolling");
        let fix_r = scroll_key_into_view(&mut rt, "review-above-scroll", "review-verification-fix-all", -120.0);
        let fail4_r = rect_of(&rt, "review-failure:4");
        assert!(fix_r[1] < fix_y_before - 100.0, "{mode}: wheel scroll must move review-above-scroll (before={fix_y_before}, after={})", fix_r[1]);
        assert!(fix_r[1] >= above_r[1] && fix_r[1] + fix_r[3] <= above_r[1] + above_r[3] + 2.0, "{mode}: Fix all button must be fully reachable inside viewport");
        assert!(fail4_r[1] >= above_r[1] && fail4_r[1] + fail4_r[3] <= above_r[1] + above_r[3] + 2.0, "{mode}: last failure row must be reachable inside viewport");

        // Scroll back up to Verification toggle: collapse once to enter non-clamped scroll range
        // (since Verification is the last card in the list), then assert expand AND collapse both
        // preserve `review-artifacts-toggle`'s y position within <= 2 pt.
        let vr = scroll_key_into_view(&mut rt, "review-above-scroll", "review-artifacts-toggle", 120.0);
        assert!(vr[1] >= above_r[1] && vr[1] + vr[3] <= above_r[1] + above_r[3], "{mode}: Verification toggle scrolled into view");
        click(&mut rt, "review-artifacts-toggle");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "review-artifacts-body"), "{mode}: Verification collapsed");
        assert_toggle_anchor_stable(&mut rt, "review-artifacts-toggle", mode);
        assert!(rect_of(&rt, "review-diff")[3] >= 220.0, "{mode}: diff remains visible after Verification toggle");

        // Scroll to a Safeguards evidence row inside review-above-scroll: expand & collapse must keep y within <= 2 pt.
        let er = scroll_key_into_view(&mut rt, "review-above-scroll", "check:4:evidence", 120.0);
        assert!(er[1] >= above_r[1] && er[1] + er[3] <= above_r[1] + above_r[3], "{mode}: Safeguards evidence row scrolled into view");
        assert_toggle_anchor_stable(&mut rt, "check:4:evidence", mode);
    }
}

#[test]
fn tall_thread_notices_scroll_without_starving_transcript() {
    use loom_core::advisor::{AdvisorRecord, Category, Finding, ReviewStatus, Severity, Verdict};

    let mut rt = scene("thread-open");
    rt.update(|s, _| {
        let tid = s.open_thread.clone().unwrap_or_else(|| "t-0001".into());
        if let Some(v) = s.view_mut() {
            v.advisors.insert(
                tid.clone(),
                AdvisorRecord {
                    head: "abc1234".into(),
                    provider: "anthropic".into(),
                    model: "claude-opus-4-6".into(),
                    effort: "high".into(),
                    status: ReviewStatus::Done,
                    verdict: Verdict::Findings,
                    findings: (0..8)
                        .map(|i| Finding {
                            severity: Severity::Blocker,
                            category: Category::Defect,
                            title: format!("Advisor finding {i}: check layout stability and scroll anchoring"),
                            location: format!("crates/loom-app/src/view/thread.rs:{}", 100 + i * 20),
                            detail: format!("Detailed explanation for finding {i} that wraps across lines to ensure the expanded Advisor receipt card is genuinely tall."),
                            escalate: i == 0,
                            safeguard: None,
                            check_id: None,
                        })
                        .collect(),
                    cost_usd: Some(0.35),
                    ..AdvisorRecord::default()
                },
            );
        }
        s.advisor_open.insert(format!("thread:{tid}"));
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);

    let notices_r = rect_of(&rt, "thread-notices-scroll");
    let inner_r = rect_of(&rt, "thread-notices");
    let transcript_r = rect_of(&rt, "thread-scroll");
    assert!(notices_r[3] <= 361.0, "thread-notices-scroll height {} must stay capped", notices_r[3]);
    assert!(inner_r[3] > notices_r[3] + 50.0, "expanded 8-finding Advisor card ({}) must overflow bounded notices viewport ({})", inner_r[3], notices_r[3]);
    assert!(transcript_r[3] >= 180.0, "thread-scroll transcript must keep >= 180 pt height, got {}", transcript_r[3]);

    // Scroll `thread-notices-scroll` and confirm the last finding scrolls upward into view.
    let last_y_before = rect_of(&rt, "thread-advisor-finding:7")[1];
    let (wx, wy) = (notices_r[0] + notices_r[2] * 0.5, notices_r[1] + notices_r[3] * 0.5);
    for _ in 0..20 {
        rt.wheel(wx, wy, -120.0);
        rt.frame(0.1);
    }
    let last_r = rect_of(&rt, "thread-advisor-finding:7");
    assert!(last_r[1] < last_y_before - 50.0, "wheel scroll must move thread-notices-scroll");
    assert!(last_r[1] >= notices_r[1] && last_r[1] + last_r[3] <= notices_r[1] + notices_r[3] + 2.0, "last Advisor finding must be reachable inside thread-notices-scroll");
}

#[test]
fn f19_f26_model_deck_option_roles_friendly_context_model_and_autopilot_zero_active_label() {
    // 1. Model & effort pickers expose listbox/option roles in AccessKit.
    let mut rt = scene("composer-model-deck");
    let model_item = rt.elements().into_iter().find(|e| e.key.as_deref().is_some_and(|k| k.starts_with("model-deck-item:"))).expect("model-deck-item");
    assert_eq!(model_item.role, "option", "model picker rows must use option role");
    click(&mut rt, "composer-effort");
    for _ in 0..4 { rt.frame(1.0 / 60.0); }
    let effort_item = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("effort-deck-effort:high")).expect("effort option");
    assert_eq!(effort_item.role, "option", "effort picker rows must use option role");

    // 2. Thread Context popover formats bare slug `gemini-4-argon` as friendly `Gemini 4 Argon`.
    let mut ctx_rt = scene("thread-context-popover");
    ctx_rt.update(|s, _| {
        if let Some(v) = s.view_mut()
            && let Some(row) = v.usage.iter_mut().rev().find(|r| r.thread.as_deref() == Some("t-0001"))
        {
            row.model = "gemini-4-argon".into();
        }
    });
    ctx_rt.frame(1.0 / 60.0);
    let pop = text_under(&ctx_rt, "thread-context-popover");
    assert!(pop.contains("Gemini 4 Argon") && !pop.contains("gemini-4-argon"), "Context popover must render friendly model name: {pop}");

    // 3. Auto-pilot popover relabels "Pause all" to "Turn off" when enabled with 0 active threads,
    //    and disables "Pause all" when off with 0 active threads.
    let mut ap_rt = scene("autopilot-popover");
    ap_rt.update(|s, _| {
        if let Some(v) = s.view_mut() {
            v.threads.clear();
        }
    });
    ap_rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&ap_rt, "autopilot-popover-pause-all").trim(), "Turn off");
    ap_rt.update(|s, _| {
        if let Some(p) = s.projects.iter_mut().find(|p| Some(p.slug.as_str()) == s.current.as_deref()) {
            p.autopilot = Some(false);
        }
    });
    ap_rt.frame(1.0 / 60.0);
    assert_eq!(text_under(&ap_rt, "autopilot-popover-pause-all").trim(), "Pause all");
    let tree = ap_rt.accessibility_json().to_string();
    assert!(tree.contains("autopilot-popover-pause-all"));
}

#[test]
fn audit_f06_f07_coordinator_prose_and_settled_land() {
    use loom_core::model::{ConvBody, ConvEntry};
    use loom_core::remote::RemoteOpStatus;

    let mut rt = scene("thread-report-receipts");
    rt.update(|s, _| {
        s.open_thread = None;
        if let Some(v) = s.view_mut() {
            if let Some(t) = v.threads.first_mut() { t.title = "Fix composer popovers (Option A)".into(); }
            let tid = v.threads.first().map(|t| t.id.clone()).unwrap_or_else(|| "t-0001".into());
            v.conv.clear();
            v.conv.push(ConvEntry { n: 1, ts: 1_700_000_000, body: ConvBody::Coordinator { text: format!("Finished @{tid} and verified renders."), turn: 1, event: "thread_reports".into(), ui: Vec::new() } });
            let mut op = sample_blocked_land_op();
            op.id = "op-settled-merged".into();
            op.status = RemoteOpStatus::Stale;
            op.thread = Some(tid);
            op.thread_title = Some("Fix composer popovers (Option A)".into());
            op.unsettled_safeguards.clear();
            op.blocker = None;
            op.result = Some("Merged PR #140 on GitHub.".into());
            v.remote_ops.push(op);
            v.conv.push(ConvEntry { n: 2, ts: 1_700_000_010, body: ConvBody::RemoteOp { text: "Land".into(), op_id: "op-settled-merged".into() } });
        }
    });
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    let conv_text = text_under(&rt, "conv-list");
    assert!(conv_text.contains("Fix composer popovers (Option A)") && !conv_text.contains(r"\(Option A\)"), "F06: {conv_text}");
    let pills_text = text_under(&rt, "remote-op:2:pills");
    assert!(pills_text.contains("PR #140 merged") && !pills_text.contains("PR #140 open") && !pills_text.contains("Irreversible"), "F07: {pills_text}");
    assert!(text_under(&rt, "remote-op:2:receipt").contains("Merged PR #140 on GitHub."));
}

#[test]
fn audit_f08_f13_f14_f15_popovers_segments_and_constellation() {
    for (sc, pop_key) in [
        ("composer-model-deck", "model-deck-popover"),
        ("composer-effort-popover", "effort-deck-popover"),
        ("composer-advisor-popover", "advisor-popover"),
        ("autopilot-popover", "autopilot-popover"),
    ] {
        let mut prt = scene_at(sc, (1280.0, 800.0));
        prt.frame(1.0 / 60.0);
        let (comp, pop) = (rect_of(&prt, "composer"), rect_of(&prt, pop_key));
        assert!(pop[1] + pop[3] <= comp[1] + 0.5, "F08 ({sc}): {pop_key} overlaps composer (comp={comp:?}, pop={pop:?})");
        if sc == "composer-advisor-popover" {
            let seg = rect_of(&prt, "advisor-popover-policy");
            assert!(seg[2] < pop[2] - 40.0, "F14: advisor-popover-policy stretched (seg={seg:?}, pop={pop:?})");
            let btn = rect_of(&prt, "advisor-popover-settings");
            prt.pointer_move(btn[0] + btn[2] * 0.5, btn[1] + btn[3] * 0.5);
            for _ in 0..45 { prt.frame(1.0 / 60.0); }
            let tip = prt.help_tooltip().map(|(t, _)| t.to_owned()).unwrap_or_default();
            assert!(tip.contains("Project Settings › Workflow"), "F15: unexpected tooltip: {tip:?}");
        }
        if sc == "autopilot-popover" {
            let seg = rect_of(&prt, "autopilot-popover-threshold");
            assert!(seg[2] < pop[2] - 40.0, "F14: autopilot-popover-threshold stretched (seg={seg:?}, pop={pop:?})");
        }
    }
    let scope_rt = scene_at("cross-project-all", (1280.0, 800.0));
    let (head_r, seg_r) = (rect_of(&scope_rt, "needs-scope-head"), rect_of(&scope_rt, "needs-scope"));
    assert!(seg_r[2] < head_r[2] - 32.0, "F14: needs-scope stretched (seg={seg_r:?}, head={head_r:?})");
    let crt = scene("constellation");
    let sheet_text = text_under(&crt, "constellation-sheet");
    assert!(!sheet_text.contains("t-0367") && !sheet_text.contains("t-0313"), "F13: raw thread IDs leaked: {sheet_text}");
}

#[test]
fn coordinator_land_queue_safeguards_zero_clutter_titles_and_toggle() {
    // SG-1: 0-1 PRs ready renders zero extra Land Queue chrome.
    let mut solo = scene("board-ready");
    let slug = solo.state.current.clone().unwrap();
    solo.update(|s, _| {
        s.apply(loom_core::hub::UiEvent::LandQueue {
            slug: slug.clone(),
            plan: loom_core::land_queue::LandQueuePlan {
                order: Vec::new(),
                clusters: Vec::new(),
                candidate_count: 1,
            },
        });
    });
    solo.frame(1.0 / 60.0);
    assert!(!has(&solo, "needs-land-queue"), "SG-1: Land Queue must stay hidden when <= 1 PR is ready");

    // SG-2 & SG-3: 2+ overlapping PRs render the Land Queue with thread titles (never raw t-NNNN IDs),
    // opt-in Land in order toggle, and progressive disclosure of shared files.
    let mut rt = scene("land-queue");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "needs-land-queue"), "Land Queue card should appear for 2+ PRs");
    assert!(has(&rt, "needs-land-order-toggle"), "Opt-in Land in order switch should appear on overlaps");
    assert!(has(&rt, "needs-land-queue-files-toggle"), "Shared files disclosure toggle should appear");

    let card_text = text_under(&rt, "needs-land-queue");
    assert!(card_text.contains("Fix flaky checkout total test"), "expected title 1 in: {card_text}");
    assert!(card_text.contains("Add Apple Pay button to cart"), "expected title 2 in: {card_text}");
    assert!(card_text.contains("Rebase waits for Fix flaky checkout total test"), "expected wait hint in: {card_text}");
    assert!(card_text.contains("src/cart/total.ts"), "expected disclosed shared file in: {card_text}");
    assert!(!card_text.contains("t-0001") && !card_text.contains("t-0002") && !card_text.contains("t-0006"), "SG-3: raw thread IDs must never appear in Land Queue: {card_text}");

    // Clicking a queue entry opens that thread.
    click(&mut rt, "needs-land-queue-item:2");
    assert_eq!(rt.state.open_thread.as_deref(), Some("t-0002"));
}

