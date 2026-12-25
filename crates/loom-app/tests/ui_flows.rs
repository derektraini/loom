//! L3 driven flows: the real app, headless, with a real hub and the fake CLI. These click and
//! type through the same views a person uses and assert on what is on screen and on disk.

mod common;
use common::*;
use loom_app::state::{Screen, SettingsTab};
use loom_core::hub::{Command, ProjectEdit};
use loom_core::model::{INSTRUCTIONS_LIMIT, StateKind};
use rune::{Key, KeyEvent, Mods};
use serde_json::json;

#[test]
fn a_pi_coordinator_streams_its_say_live_and_never_shows_raw_json() {
    let say = "The checkout total is computed in cart/total.ts, after tax and before the delivery fee.";
    let f = Fake::new("pi-coord-live", json!([{"when": {"role": "coordinator", "event_contains": "total"}, "delta_ms": 150, "envelope": {"say": say, "actions": []}}]));
    let env = [("FAKEAGENT_SCENARIO", f.scenario.to_string_lossy().into_owned()), ("FAKEAGENT_LOG", f.log.to_string_lossy().into_owned())];
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let pi: std::sync::Arc<dyn loom_engine::Provider> = std::sync::Arc::new(loom_engine::testing::WithEnv::new(std::sync::Arc::new(loom_engine::pi::Pi::at(loom_fakeagent::bin_path())), &env));
    let mut rt = boot(f.home.clone(), vec![f.provider(), pi]);
    create_project(&mut rt, "Demo");
    rt.update(|s, _| {
        let choice = loom_core::model::AgentChoice { provider: "pi".into(), model: "haiku".into(), effort: "low".into() };
        s.send(loom_core::hub::Command::UpdateProject { slug: "demo".into(), edit: loom_core::hub::ProjectEdit::Coordinator(choice) });
    });
    pump_until(&mut rt, 5.0, "pi coordinator", |rt| rt.state.project().is_some_and(|p| p.coordinator.as_ref().is_some_and(|c| c.provider == "pi")));
    send_message(&mut rt, "Where is the total computed?");

    // While `loom_respond` streams, the live row shows the words of `say`, never the JSON around them.
    pump_until(&mut rt, 15.0, "the live row", |rt| has(rt, "conv-stream") && !text_under(rt, "conv-stream").is_empty());
    let live = text_under(&rt, "conv-stream");
    assert!(say.starts_with(live.trim()) && !live.contains('{') && !live.contains("\"say\""), "{live:?}");
    pump_until(&mut rt, 15.0, "the reply", |rt| has(rt, "entry:2") && screen_text(rt).contains("before the delivery fee"));
    pump_until(&mut rt, 5.0, "idle", |rt| !rt.state.view().unwrap().busy);
    assert!(!has(&rt, "conv-stream"), "the live row is gone once the reply landed");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn a_new_project_answers_a_question_and_the_reply_survives_a_restart() {
    let f = Fake::new("m2", json!([coord("2+2", "The answer is **4**.", json!([]))]));
    let mut rt = f.boot();
    pump_until(&mut rt, 5.0, "the CLI probe", |rt| rt.state.startup.probed);
    assert!(!has(&rt, "banner-cli-missing"), "the fake CLI probes as installed and signed in");
    create_project(&mut rt, "Demo");
    assert!(has(&rt, "project:demo") && has(&rt, "conv-welcome"));
    send_message(&mut rt, "What is 2+2?");
    pump_until(&mut rt, 10.0, "the streamed reply", |rt| has(rt, "entry:2") && screen_text(rt).contains("The answer is"));
    assert!(screen_text(&rt).contains("What is 2+2?"));
    pump_until(&mut rt, 5.0, "idle", |rt| !rt.state.view().unwrap().busy);
    assert!(!has(&rt, "conv-stream"), "the live row is gone once the reply landed");
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);

    // Quit and relaunch: the same conversation is there.
    let mut rt = f.boot();
    pump_until(&mut rt, 10.0, "the conversation after relaunch", |rt| has(rt, "entry:2") && screen_text(rt).contains("The answer is"));
    assert_eq!(rt.state.current.as_deref(), Some("demo"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[cfg(test)]
/// A 64×64 PNG: the left half red, the right half blue.
fn red_blue_png() -> rune::ClipboardImage {
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    for _y in 0..64 {
        for x in 0..64 {
            rgba.extend_from_slice(if x < 32 { &[230, 20, 20, 255] } else { &[20, 40, 230, 255] });
        }
    }
    rune::ClipboardImage::from_rgba(64, 64, &rgba).expect("64x64 RGBA clipboard image")
}

#[cfg(test)]
/// Paste an image and drop a file on the coordinator composer, then send.
fn paste_and_drop(rt: &mut rune::Runtime<loom_app::state::UiState>, dropped: &std::path::Path) {
    click(rt, "composer-input");
    type_text(rt, "What is in this image?");
    rt.paste_content(rune::ClipboardContent::default().with_image(red_blue_png()));
    rt.frame(1.0 / 60.0);
    let (x, y) = rt.find("composer-input").expect("composer-input element");
    // As the OS does: the drag hovers first, then drops.
    rt.drag_files(vec![dropped.to_path_buf()], Some((x, y)));
    rt.frame(1.0 / 60.0);
    rt.drop_files(vec![dropped.to_path_buf()], Some((x, y)));
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn a_pasted_image_and_a_dropped_file_reach_the_coordinator_as_attachments() {
    let f = Fake::new("attach", json!([coord("[Attachments:", "I can see both files.", json!([]))]));
    let dropped = f.root.join("notes from desk.md");
    std::fs::write(&dropped, "# Notes\n").unwrap();
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    paste_and_drop(&mut rt, &dropped);
    // The image is a tile (already in the project), the other file its path in the text.
    let draft = rt.state.draft.text.clone();
    assert!(draft.contains(&dropped.display().to_string()) && !draft.contains("Pasted image "), "only the file's path is in the text: {draft}");
    assert_eq!(rt.state.draft_images.len(), 1, "{:?}", rt.state.draft_images);
    assert!(rt.state.draft_images[0].starts_with(f.home.join("projects/demo/attachments")), "{:?}", rt.state.draft_images);
    assert!(has(&rt, "composer-tile:0") && has(&rt, "composer-tile:0:remove"));
    enter(&mut rt);
    pump_until(&mut rt, 10.0, "the reply to the attachments", |rt| screen_text(rt).contains("I can see both files."));
    // The first message became the goal, without the dropped file's path.
    let goal = rt.state.project().unwrap().goal.clone();
    assert!(goal.contains("What is in this image?") && !goal.contains("notes from desk"), "{goal}");
    // The coordinator got the note (the fake replies only when it did); the chat shows what was
    // typed, never the note's instructions, and the stored message keeps them out too.
    let shown = screen_text(&rt);
    assert!(shown.contains("What is in this image?"), "the user's own text is in the bubble");
    assert!(!shown.contains("[Attachments:") && !shown.contains("Read tool"), "no coordinator instructions on screen: {shown}");
    let conv = rt.state.view().unwrap().conv.clone();
    let user = conv.iter().find(|e| matches!(e.body, loom_core::model::ConvBody::User { .. })).unwrap();
    assert!(!user.text().contains("[Attachments:") && matches!(&user.body, loom_core::model::ConvBody::User { attachments, .. } if attachments.len() == 2), "{user:?}");
    assert!(rt.state.draft_images.is_empty(), "sending takes the images with it");
    assert!(has(&rt, &format!("entry:{}:tile:0", user.n)) && !shown.contains("Pasted image "), "the sent image is a tile, not a path: {shown}");
    let dir = f.home.join("projects/demo/attachments");
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().any(|n| n.starts_with("Pasted image ") && n.ends_with(".png")) && names.contains(&"notes from desk.md".to_owned()), "{names:?}");
    let png = names.iter().find(|n| n.ends_with(".png")).unwrap();
    assert_eq!(std::fs::read(dir.join(png)).unwrap(), red_blue_png().png(), "the stored file is the pasted image");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[cfg(test)]
/// A drag across the middle of the element `key`, in `steps` moves.
fn drag_across(rt: &mut rune::Runtime<loom_app::state::UiState>, key: &str, from: (f32, f32), to: (f32, f32)) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no element with key {key}"));
    let (a, b) = ((x + from.0, y + from.1), (x + to.0, y + to.1));
    rt.pointer_move(a.0, a.1);
    rt.pointer_down(a.0, a.1);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        rt.pointer_move(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(b.0, b.1);
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_pasted_screenshot_path_is_a_tile_that_opens_in_the_viewer() {
    let f = Fake::new("image-preview", json!([coord("[Attachments:", "I see the screenshot.", json!([]))]));
    // A screenshot as CleanShot leaves it: on the Desktop, its path copied as text.
    let shot = f.root.join("CleanShot 2026-12-01 at 10.01.41.png");
    std::fs::write(&shot, red_blue_png().png()).unwrap();
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    click(&mut rt, "composer-input");
    type_text(&mut rt, "What is wrong here?");
    rt.paste_content(rune::ClipboardContent::new(shot.display().to_string()));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.draft.text, "What is wrong here?", "the path is not pasted as text");
    let staged = f.home.join("projects/demo/attachments/CleanShot 2026-12-01 at 10.01.41.png");
    assert_eq!(rt.state.draft_images, vec![staged.clone()]);

    // The tile opens the read-only image viewer, and Escape closes it.
    click(&mut rt, "composer-tile:0");
    pump_until(&mut rt, 5.0, "the decoded image in the viewer", |rt| has(rt, "viewer-image") && rt.state.thumbs.get(&staged).is_ready());
    assert!(!has(&rt, "viewer-toolbar"), "read-only viewer has no markup toolbar");
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.viewer.is_none(), "Escape closes the viewer");

    // Sending attaches the staged image; its tile in the chat opens the read-only viewer too.
    click(&mut rt, "composer-input");
    enter(&mut rt);
    pump_until(&mut rt, 10.0, "the reply", |rt| screen_text(rt).contains("I see the screenshot."));
    let user = rt.state.view().unwrap().conv.iter().find(|e| matches!(e.body, loom_core::model::ConvBody::User { .. })).cloned().unwrap();
    assert!(matches!(&user.body, loom_core::model::ConvBody::User { attachments, .. } if *attachments == vec![staged.display().to_string()]), "{user:?}");
    let tile = format!("entry:{}:tile:0", user.n);
    click(&mut rt, &tile);
    assert_eq!(rt.state.viewer.as_ref().map(|v| v.path.clone()), Some(staged));
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.viewer.is_none(), "Escape closes the viewer");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn html_artifact_files_row_opens_viewer_swaps_thread_draft_and_shows_attachments() {
    let rules = json!([
        coord("build two", "Started both threads.", json!([
            {"type": "start_thread", "title": "Design prototype", "prompt": "make proto", "kind": "research"},
            {"type": "start_thread", "title": "Other thread", "prompt": "other work", "kind": "research"}
        ])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "make proto"}, "script": [
            {"fs": {"write": "prototype.html", "content": "<html><head><title>Proto V1</title></head><body>ok</body></html>"}},
            {"report": {"status": "done", "summary": "Wrote prototype.html"}}
        ]},
        {"when": {"role": "thread", "contains": "other work"}, "script": [{"report": {"status": "done", "summary": "Done"}}]},
    ]);
    let f = Fake::new("html-viewer-flow", rules);
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "build two");
    pump_until(&mut rt, 20.0, "both threads settled", |rt| {
        rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Idle) && rt.state.thread("t-0002").is_some_and(|t| t.state.kind() == StateKind::Idle)
    });

    rt.update(|s, _| s.open_thread("t-0002"));
    pump_until(&mut rt, 5.0, "thread 2 composer", |rt| has(rt, "thread-composer-input"));
    click(&mut rt, "thread-composer-input");
    type_text(&mut rt, "Draft for thread two");

    // Click thread 1's HTML file row in Overview -> Files: opens viewer bound to t-0001 without navigating away.
    rt.update(|s, _| s.open_overview(loom_app::state::OverviewTab::Context));
    pump_until(&mut rt, 10.0, "thread 1 html file row", |rt| has(rt, "files-file:t-0001:prototype.html"));
    click(&mut rt, "files-file:t-0001:prototype.html");
    pump_until(&mut rt, 5.0, "html viewer open", |rt| has(rt, "viewer-open-review-bar") && has(rt, "viewer-html-title"));
    assert!(rt.state.overview_open && rt.state.open_thread.as_deref() == Some("t-0002"), "opening HTML viewer keeps user on Overview");
    let v = rt.state.viewer.as_ref().expect("viewer should open on HTML file click");
    assert_eq!((v.kind, v.tid_hint.as_deref(), v.chat_target.clone()), (loom_app::view::viewer::ArtifactKind::Html, Some("t-0001"), loom_app::view::viewer::ChatTarget::Thread("t-0001".into())));

    click(&mut rt, "viewer-chat-toggle");
    pump_until(&mut rt, 5.0, "chat drawer open", |rt| has(rt, "viewer-chat-drawer"));
    assert!(rt.state.overview_open && rt.state.open_thread.as_deref() == Some("t-0002") && rt.state.thread_draft.text.is_empty());

    // "+ Cite file" preserves thread-mention pills so mention::wire still emits @t-0002.
    rt.update(|s, _| s.thread_draft = loom_app::view::mention::draft_from(s, "Compare @t-0002"));
    click(&mut rt, "viewer-chat-cite");
    assert_eq!(loom_app::view::mention::wire(&rt.state.thread_draft), "Compare @t-0002 `prototype.html` ");

    // Images, pastes, and notes staged for t-0001 are all visible and removable in the drawer.
    let shot = f.root.join("shot.png");
    std::fs::write(&shot, red_blue_png().png()).unwrap();
    rt.update(|s, _| {
        s.thread_draft_images.push(shot.clone());
        s.push_paste(loom_app::compose::Target::Thread, &"line\n".repeat(20));
        s.thread_notes.entry("t-0001".into()).or_default().push(loom_core::comments::ProseNote { id: 1, quote: "quoted line".into(), note: "check spacing".into() });
    });
    pump_until(&mut rt, 5.0, "all 3 attachment strips in drawer", |rt| has(rt, "viewer-tiles") && has(rt, "viewer-pastes") && has(rt, "viewer-notes"));
    let paste_id = rt.state.draft_pastes(loom_app::compose::Target::Thread)[0].id;
    for k in ["viewer-tile:0:remove", &format!("viewer-paste:{paste_id}:remove"), "viewer-note:1:remove"] { click(&mut rt, k); }
    assert!(rt.state.thread_draft_images.is_empty() && rt.state.draft_pastes(loom_app::compose::Target::Thread).is_empty() && rt.state.thread_notes.get("t-0001").is_none_or(Vec::is_empty));

    // Read-only thread target replaces live composer with read-only notice and offers no Send control.
    rt.update(|s, _| if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) { t.provider = "claude".into(); });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "viewer-chat-readonly") && !has(&rt, "viewer-chat-send"));

    // Closing with Escape stays on Overview and restores t-0002's own draft.
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.viewer.is_none() && rt.state.overview_open && rt.state.open_thread.as_deref() == Some("t-0002") && rt.state.thread_draft.text == "Draft for thread two");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn viewer_drawer_loads_unopened_thread_transcript_and_routes_better_to_target() {
    let rules = json!([
        coord("build two", "Started both.", json!([
            {"type": "start_thread", "title": "Design prototype", "prompt": "make proto", "kind": "research"},
            {"type": "start_thread", "title": "Other thread", "prompt": "other work", "kind": "research"}
        ])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "make proto"}, "script": [
            {"text": "Built prototype v1 for inspection."},
            {"fs": {"write": "prototype.html", "content": "<html><head><title>Proto V1</title></head><body>ok</body></html>"}},
            {"report": {"status": "done", "summary": "Wrote prototype.html"}}
        ]},
        {"when": {"role": "thread", "contains": "other work"}, "script": [{"report": {"status": "done", "summary": "Done"}}]},
    ]);
    let f = Fake::new("html-viewer-transcript-better", rules);
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "build two");
    pump_until(&mut rt, 20.0, "both threads settled", |rt| {
        rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Idle) && rt.state.thread("t-0002").is_some_and(|t| t.state.kind() == StateKind::Idle)
    });

    // Open only t-0002 (never t-0001) and stage a draft for t-0002.
    rt.update(|s, _| s.open_thread("t-0002"));
    pump_until(&mut rt, 5.0, "thread 2 composer", |rt| has(rt, "thread-composer-input"));
    click(&mut rt, "thread-composer-input");
    type_text(&mut rt, "Draft for thread two");
    // Simulate a thread not previously opened in this UI session (transcript not yet cached in view).
    rt.update(|s, _| { if let Some(v) = s.view_mut() { v.transcripts.remove("t-0001"); } });
    assert!(!rt.state.view().unwrap().transcripts.contains_key("t-0001"), "t-0001 transcript starts unloaded");

    // Open t-0001's HTML file from Overview -> Files and toggle the chat drawer.
    rt.update(|s, _| s.open_overview(loom_app::state::OverviewTab::Context));
    pump_until(&mut rt, 10.0, "t-0001 html row", |rt| has(rt, "files-file:t-0001:prototype.html"));
    click(&mut rt, "files-file:t-0001:prototype.html");
    pump_until(&mut rt, 5.0, "viewer open", |rt| has(rt, "viewer-chat-toggle"));
    click(&mut rt, "viewer-chat-toggle");
    // Safeguard #10: drawer loads and displays t-0001's actual conversation even though t-0001 was never opened.
    pump_until(&mut rt, 10.0, "unopened thread transcript in drawer", |rt| {
        has(rt, "viewer-msg:0") && screen_text(rt).contains("Built prototype v1 for inspection.")
    });

    // Safeguards #9 & #11: /better in the drawer is refused with a visible explanation and never touches open_thread.
    click(&mut rt, "viewer-chat-input");
    type_keys(&mut rt, "/better tighten header contrast");
    assert!(has(&rt, "viewer-chat-better-hint"), "/better must show visible explanation in drawer");
    enter(&mut rt);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.view().unwrap().improves.is_empty(), "/better in drawer must not launch an invisible slip");
    assert_eq!(rt.state.thread_draft.text, "/better tighten header contrast");

    // Safeguard #12: if thread_draft_for moves away, drawer refuses to edit another thread's draft until refocused.
    rt.update(|s, _| s.focus_thread_draft("t-0002"));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "viewer-chat-refocus") && !has(&rt, "viewer-chat-input"));
    click(&mut rt, "viewer-chat-refocus");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "viewer-chat-input") && !has(&rt, "viewer-chat-refocus"));

    // Closing via Layer::Viewer (Escape) routes through viewer::close and restores t-0002's untouched draft.
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.thread_draft.text, "Draft for thread two");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn viewer_transcript_link_binds_session_owner_and_blocks_cross_project_and_btw() {
    let rules = json!([
        coord("build two", "Started both.", json!([
            {"type": "start_thread", "title": "Design prototype", "prompt": "make proto", "kind": "research"},
            {"type": "start_thread", "title": "Other thread", "prompt": "other work", "kind": "research"}
        ])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "make proto"}, "script": [
            {"outbox": {"name": "prototype.html", "content": "<html><head><title>Proto V1</title></head><body>ok</body></html>"}},
            {"report": {"status": "done", "summary": "Wrote prototype.html", "files": ["prototype.html"]}}
        ]},
        {"when": {"role": "thread", "contains": "other work"}, "script": [{"report": {"status": "done", "summary": "Done"}}]},
    ]);
    let f = Fake::new("html-viewer-owner-proj", rules);
    let mut rt = f.boot();
    create_project(&mut rt, "Other");
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "build two");
    pump_until(&mut rt, 20.0, "both threads settled", |rt| {
        rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Idle) && rt.state.thread("t-0002").is_some_and(|t| t.state.kind() == StateKind::Idle)
    });
    let t1_html = f.home.join("projects/demo/library/artifacts/t-0001/prototype.html");
    assert!(t1_html.is_file(), "t-0001 prototype.html exists at {}", t1_html.display());

    // Safeguard #14: while t-0002 is open, opening t-0001's HTML with hint=t-0002 (as prose.rs transcript links do) binds to session.tid (t-0001).
    rt.update(|s, _| s.open_thread("t-0002"));
    pump_until(&mut rt, 5.0, "t-0002 open", |rt| has(rt, "thread-composer-input"));
    rt.update(|s, tx| {
        let hint = s.open_thread.clone();
        loom_app::view::viewer::open_artifact_or_path(s, tx, &t1_html, hint.as_deref());
    });
    pump_until(&mut rt, 5.0, "html viewer open", |rt| has(rt, "viewer-open-review-bar"));
    let v = rt.state.viewer.as_ref().unwrap();
    assert_eq!((v.project_slug.as_deref(), v.tid_hint.as_deref()), (Some("demo"), Some("t-0001")));
    assert_eq!(v.chat_target, loom_app::view::viewer::ChatTarget::Thread("t-0001".into()));

    // Coordinator /btw in drawer is refused with visible explanation and leaves btw card unset.
    click(&mut rt, "viewer-chat-toggle");
    pump_until(&mut rt, 5.0, "chat drawer open", |rt| has(rt, "viewer-target-coordinator"));
    click(&mut rt, "viewer-target-coordinator");
    click(&mut rt, "viewer-chat-input");
    type_keys(&mut rt, "/btw what changed?");
    assert!(has(&rt, "viewer-chat-better-hint"));
    enter(&mut rt);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.view().unwrap().btw.is_none() && rt.state.draft.text == "/btw what changed?");

    // Safeguard #15: sending from the drawer renders an optimistic pending (Local) bubble on the next frame.
    // A busy coordinator queues the message instead, so wait until it has read both threads' reports.
    pump_until(&mut rt, 20.0, "the coordinator is idle", |rt| {
        !rt.state.view().unwrap().busy && ["t-0001", "t-0002"].iter().all(|t| rt.state.thread(t).is_some_and(|t| !t.last_report.is_empty()))
    });
    rt.update(|s, _| s.draft = rune::TextEdit::new("Tighten card border"));
    click(&mut rt, "viewer-chat-send");
    rt.frame(1.0 / 60.0);
    assert!(screen_text(&rt).contains("Tighten card border"), "just-sent Local message must render immediately in drawer");

    // Safeguard #13: switching to another project closes the viewer so it never retargets the new project.
    rt.update(|s, _| s.select_project("other"));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.viewer.is_none() && rt.state.current.as_deref() == Some("other"));
    loom_app::bridge::shutdown(&mut rt.state);
}

/// The real `pi` CLI as the coordinator: it opens the pasted image with read and describes
/// it. Spends plan usage; run with `cargo test -p loom-app --test ui_flows -- --ignored real_`.
#[test]
#[ignore]
fn real_coordinator_describes_a_pasted_image() {
    let root = std::fs::canonicalize(temp_dir("attach-real")).unwrap();
    let home = root.join("home");
    let dropped = root.join("notes.md");
    std::fs::write(&dropped, "The launch code word is PELICAN.\n").unwrap();
    let mut rt = boot(home.clone(), vec![std::sync::Arc::new(loom_engine::pi::Pi::resolve())]);
    pump_until(&mut rt, 30.0, "the CLI probe", |rt| rt.state.startup.probed);
    create_project(&mut rt, "Demo");
    paste_and_drop(&mut rt, &dropped);
    click(&mut rt, "composer-input");
    type_text(&mut rt, " Name the two colours in the image and the code word in the notes.");
    enter(&mut rt);
    pump_until(&mut rt, 240.0, "the coordinator's reply", |rt| rt.state.view().is_some_and(|v| !v.busy && v.conv.iter().any(|e| matches!(e.body, loom_core::model::ConvBody::Coordinator { .. }) || matches!(e.body, loom_core::model::ConvBody::RouteChoice { .. }))));
    let reply: String = rt.state.view().unwrap().conv.iter().filter(|e| matches!(e.body, loom_core::model::ConvBody::Coordinator { .. })).map(|e| e.text().to_owned()).collect();
    println!("COORDINATOR REPLY: {reply}");
    let low = reply.to_lowercase();
    assert!(low.contains("red") && low.contains("blue") && low.contains("pelican"), "the reply describes the image and the notes: {reply}");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn work_is_routed_to_a_thread_that_asks_permission_and_ends_ready_for_review() {
    let rules = json!([
        coord("flaky login", "Started **Fix flaky login**.", json!([{"type": "start_thread", "title": "Fix flaky login", "prompt": "do the work", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "do the work"}, "script": [
            {"text": "Looking at the test.", "delay_ms": 5},
            {"tool": "Bash", "input": {"command": "touch fix.txt", "description": "Create fix.txt"}, "ask_permission": true, "result": "ok"},
            {"fs": {"write": "fix.txt", "content": "ok\n"}},
            {"git_commit": "fix"},
            {"report": {"status": "done", "summary": "Fixed the flaky login test", "verify": "tests: 50 passed"}}
        ]},
        {"when": {"role": "thread", "contains": "one more thing"}, "script": [{"report": {"status": "done", "summary": "Did one more thing"}}]},
    ]);
    let f = Fake::new("m3", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "The flaky login test needs fixing");

    // A thread card appears in the conversation and the thread shows up in the queue, asking.
    pump_until(&mut rt, 20.0, "the thread card", |rt| has(rt, "thread-card:t-0001"));
    pump_until(&mut rt, 20.0, "waiting on you", |rt| has(rt, "needs-ask:t-0001"));
    assert!(screen_text(&rt).contains("Started"));

    // Open the thread from its card: transcript, tool pill, permission card.
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 10.0, "the permission card", |rt| rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("perm:") && k.ends_with(":allow"))));
    assert!(has(&rt, "thread-back") && has(&rt, "thread-composer-input"));
    assert!(screen_text(&rt).contains("Run command?") && screen_text(&rt).contains("touch fix.txt"));
    let allow = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with("perm:") && k.ends_with(":allow")).unwrap();
    click(&mut rt, &allow);

    // Allowed: the thread finishes and is ready for review, with its report in the transcript.
    pump_until(&mut rt, 20.0, "ready for review", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::ReadyForReview));
    pump_until(&mut rt, 5.0, "the report", |rt| screen_text(rt).contains("Fixed the flaky login test"));
    assert!(screen_text(&rt).contains("Allowed once"));
    assert!(has(&rt, "thread-review"));

    // The thread's own composer goes straight to the thread.
    click(&mut rt, "thread-composer-input");
    type_text(&mut rt, "one more thing please");
    enter(&mut rt);
    pump_until(&mut rt, 20.0, "the direct follow-up", |rt| screen_text(rt).contains("Did one more thing"));
    assert!(!rt.state.view().unwrap().conv.iter().any(|e| e.text().contains("one more thing")), "it never entered the conversation");

    // Back to the coordinator: the thread has a Ready for review card in the queue.
    click(&mut rt, "thread-back");
    pump_until(&mut rt, 5.0, "the queue's card", |rt| has(rt, "needs-ready:t-0001") && rt.state.open_thread.is_none());

    // Open it from the card; Review shows the diff and offers the guarded merge.
    click(&mut rt, "needs-open:t-0001");
    pump_until(&mut rt, 5.0, "thread view", |rt| has(rt, "thread-review"));
    click(&mut rt, "thread-review");
    pump_until(&mut rt, 10.0, "the review page", |rt| rt.state.screen == Screen::Review && has(rt, "review-merge") && has(rt, "review-diff"));
    assert!(text_under(&rt, "review-facts").contains("1 file"), "{}", text_under(&rt, "review-facts"));
    click(&mut rt, "review-merge");
    pump_until(&mut rt, 15.0, "merged", |rt| rt.state.thread("t-0001").is_some_and(|t| t.state.kind() == StateKind::Resolved));
    assert!(f.repo.join("fix.txt").exists(), "the work landed on the base branch locally");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn suggestions_start_from_their_card() {
    let rules = json!([
        coord("where to start", "Two places to start.", json!([{"type": "suggest_threads", "items": [{"title": "First idea", "prompt": "idea one", "repo": null}, {"title": "Second idea", "prompt": "idea two", "repo": null}]}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "idea"}, "script": [{"report": {"status": "done", "summary": "Explored"}}]},
    ]);
    let f = Fake::new("suggest", rules);
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "where to start?");
    pump_until(&mut rt, 10.0, "the suggestion card", |rt| has(rt, "suggest:3:start-all") && has(rt, "suggest:3:start:0"));
    assert!(rt.state.view().unwrap().threads.is_empty());
    click(&mut rt, "suggest:3:start-all");
    pump_until(&mut rt, 20.0, "both started and finished", |rt| rt.state.view().unwrap().threads.len() == 2 && rt.state.view().unwrap().threads.iter().all(|t| t.state.kind() == StateKind::Idle));
    assert!(!has(&rt, "suggest:3:start-all"), "nothing left to start");
    // Both finished without changes: shown as Done (phase 4, R5.17).
    let done_y = rt.elements().iter().find(|e| e.key.as_deref() == Some("needs-done")).expect("needs-done").rect[1];
    for k in ["needs-line:t-0001", "needs-line:t-0002"] {
        assert!(
            rt.elements().iter().any(|e| e.key.as_deref() == Some(k) && e.path.split('/').any(|s| s == "needs-list") && e.rect[1] > done_y),
            "{k} should sit below needs-done ({done_y}) in needs-list"
        );
    }
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn instructions_past_the_limit_cannot_be_saved() {
    let f = Fake::new("settings", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    click(&mut rt, "settings-open");
    pump_until(&mut rt, 5.0, "settings", |rt| rt.state.screen == Screen::Settings && has(rt, "settings-instructions-input"));

    // Phase 4 (R5.18): no Save button; the field saves on Cmd+Enter and on blur.
    assert!(!has(&rt, "settings-instructions-save") && !has(&rt, "settings-instructions-discard"));
    reveal(&mut rt, "settings-instructions-input");
    click(&mut rt, "settings-instructions-input");
    type_text(&mut rt, "Use pnpm.");
    pump_until(&mut rt, 2.0, "counter", |rt| text_under(rt, "settings-instructions-count").contains("9 / 16000"));
    rt.key(KeyEvent { key: Key::Enter, mods: Mods { cmd: true, ..Mods::default() } });
    // The mark shows on commit and lasts 2 s of UI time, so look for it before waiting on the hub.
    pump_until(&mut rt, 2.0, "the Saved mark", |rt| has(rt, "settings-saved:settings-instructions-input"));
    pump_until(&mut rt, 5.0, "saved", |rt| rt.state.view().unwrap().instructions == "Use pnpm.");
    assert_eq!(std::fs::read_to_string(f.home.join("projects/demo/instructions.md")).unwrap(), "Use pnpm.");

    // Past 16,000 characters the counter turns into an error and nothing is saved, on Cmd+Enter
    // or on leaving the field.
    // Click the field again first: with many runtimes in one test process the field can lose
    // focus after Cmd+Enter (never seen alone or in the app), and a paste then reaches nothing.
    click(&mut rt, "settings-instructions-input");
    rt.paste("x".repeat(INSTRUCTIONS_LIMIT));
    pump_until(&mut rt, 5.0, "over the limit", |rt| has(rt, "settings-instructions-over"));
    assert!(text_under(&rt, "settings-instructions-count").contains(&format!("{} / 16000", INSTRUCTIONS_LIMIT + 9)));
    rt.key(KeyEvent { key: Key::Enter, mods: Mods { cmd: true, ..Mods::default() } });
    rt.update(|_, tx| tx.blur());
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(std::fs::read_to_string(f.home.join("projects/demo/instructions.md")).unwrap(), "Use pnpm.", "the over-limit text was not saved");
    // Leaving and coming back keeps the refused text, to be shortened.
    rt.update(|s, _| {
        s.leave_settings();
        s.load_settings_drafts();
        s.screen = Screen::Settings;
    });
    pump_until(&mut rt, 5.0, "still over the limit", |rt| has(rt, "settings-instructions-over"));
    // Escape in the field restores the saved text (and stays on the page).
    click(&mut rt, "settings-instructions-input");
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    pump_until(&mut rt, 2.0, "restored", |rt| rt.state.instr_edit.text == "Use pnpm.");
    assert_eq!(rt.state.screen, Screen::Settings);

    // All four Project Settings tabs render with their controls.
    for (tab, key) in [(SettingsTab::General, "settings-repo-add"), (SettingsTab::General, "settings-memory-enabled"), (SettingsTab::Workflow, "settings-coord-model"), (SettingsTab::Workflow, "settings-max-parallel"), (SettingsTab::Environment, "settings-worktree-root"), (SettingsTab::Manage, "settings-usage"), (SettingsTab::Manage, "settings-pause")] {
        rt.update(move |s, _| s.settings_tab = tab);
        pump_until(&mut rt, 3.0, key, |rt| has(rt, key));
    }
    // Pause from Manage shows the banner over the composer and disables sending.
    click(&mut rt, "settings-pause");
    pump_until(&mut rt, 5.0, "paused", |rt| rt.state.project().is_some_and(|p| p.status == loom_core::model::ProjectStatus::Paused));
    click(&mut rt, "settings-back");
    pump_until(&mut rt, 5.0, "the paused banner", |rt| has(rt, "banner-paused"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn a_file_is_added_to_the_library_through_the_picker_and_a_clash_asks_before_replacing() {
    let f = Fake::new("context", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    let spec = f.root.join("spec.md");
    std::fs::write(&spec, "version one").unwrap();

    // Context lives in the Overview sheet now; a project without threads has no queue footer to click.
    rt.update(|s, _| s.open_overview(loom_app::state::OverviewTab::Context));
    pump_until(&mut rt, 5.0, "the context tab", |rt| has(rt, "context-add") && has(rt, "context-empty"));
    click(&mut rt, "context-add");
    pump_until(&mut rt, 5.0, "the file picker", |rt| rt.file_dialog().is_some());
    rt.resolve_file_dialog_files(Some(vec![spec.clone()])).unwrap();
    pump_until(&mut rt, 10.0, "the library item", |rt| rt.state.view().unwrap().library.len() == 1);
    let id = rt.state.view().unwrap().library[0].id.clone();
    pump_until(&mut rt, 5.0, "its row", |rt| has(rt, &format!("context-item:{id}")));
    // A file you added says its size; only a thread's says where it came from.
    assert!(screen_text(&rt).contains("spec.md") && text_under(&rt, &format!("context-item:{id}:sub")) == "11 B");
    assert!(rt.state.confirm.is_none(), "no clash, no prompt");

    // Adding the same name again asks first, and only Replace overwrites the copy.
    std::fs::write(&spec, "version two").unwrap();
    click(&mut rt, "context-add");
    pump_until(&mut rt, 5.0, "the file picker", |rt| rt.file_dialog().is_some());
    rt.resolve_file_dialog_files(Some(vec![spec.clone()])).unwrap();
    pump_until(&mut rt, 10.0, "the replace prompt", |rt| has(rt, "confirm-replace"));
    let lib = f.home.join("projects/demo/library/files/spec.md");
    assert_eq!(std::fs::read_to_string(&lib).unwrap(), "version one");
    click(&mut rt, "confirm-replace");
    pump_until(&mut rt, 10.0, "replaced", |_| std::fs::read_to_string(&lib).unwrap() == "version two");
    pump_until(&mut rt, 5.0, "prompt closed", |rt| rt.state.confirm.is_none());
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn every_control_on_the_live_main_screen_has_an_accessible_name() {
    let f = Fake::new("a11y", json!([coord("hello", "Hi.", json!([]))]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "hello");
    pump_until(&mut rt, 10.0, "reply", |rt| has(rt, "entry:2"));
    // The send control says Send once the turn has ended (Queue while it runs).
    pump_until(&mut rt, 10.0, "the turn ends", |rt| !rt.state.view().unwrap().busy);
    click(&mut rt, "composer-input");
    type_text(&mut rt, "draft");
    pump_until(&mut rt, 5.0, "the send control", |rt| rt.accessibility_json().to_string().contains("Send"));
    // The whole main screen, the rail included (a project without threads opens with it hidden).
    open_rail(&mut rt);
    let tree = rt.accessibility_json().to_string();
    for name in ["New project", "Message", "Send", "Project Settings", "Loom Settings", "Needs you"] {
        assert!(tree.contains(name), "accessibility tree lacks {name:?}");
    }
    for e in rt.elements().iter().filter(|e| e.focusable && e.role == "button") {
        assert!(e.label.as_deref().is_some_and(|l| !l.is_empty()) || e.text.as_deref().is_some_and(|t| !t.is_empty()), "unnamed button at {}", e.path);
    }
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_dot_shows_when_a_thread_needs_you_and_the_queue_is_closed() {
    let rules = json!([
        coord("audit", "Started **Audit**.", json!([{"type": "start_thread", "title": "Audit", "prompt": "audit job", "repo": null, "kind": "research"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "audit job"}, "script": [{"report": {"status": "needs_input", "summary": "Collected strings", "question": "Which locales?"}}]},
    ]);
    let f = Fake::new("dot", rules);
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    // Closed by hand, so the first thread does not open it (R6.23).
    close_rail_by_hand(&mut rt);
    pump_until(&mut rt, 5.0, "queue closed", |rt| !rt.state.inspector.is_open());
    assert!(!has(&rt, "needs-dot"));
    send_message(&mut rt, "audit the copy");
    pump_until(&mut rt, 20.0, "the dot", |rt| has(rt, "needs-dot"));
    // Opening the queue clears it and shows the thread asking, with its question.
    click(&mut rt, "needs-toggle");
    pump_until(&mut rt, 5.0, "dot cleared, card listed", |rt| !has(rt, "needs-dot") && has(rt, "needs-ask:t-0001"));
    assert!(screen_text(&rt).contains("Which locales?"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn files_dropped_on_the_context_tab_are_added_and_delete_asks_first() {
    let f = Fake::new("drop", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    let notes = f.root.join("notes.md");
    std::fs::write(&notes, "dropped").unwrap();
    // Context lives in the Overview sheet now; a project without threads has no queue footer to click.
    rt.update(|s, _| s.open_overview(loom_app::state::OverviewTab::Context));
    pump_until(&mut rt, 5.0, "the context tab", |rt| has(rt, "context-empty"));
    let at = rt.find("context-empty");
    rt.drop_files(vec![notes], at);
    pump_until(&mut rt, 10.0, "the dropped file in the library", |rt| rt.state.view().unwrap().library.iter().any(|i| i.path == "files/notes.md"));
    assert_eq!(std::fs::read_to_string(f.home.join("projects/demo/library/files/notes.md")).unwrap(), "dropped");

    // Delete lives in Settings > Manage and asks before doing anything.
    click(&mut rt, "close");
    pump_until(&mut rt, 5.0, "the sheet closed", |rt| !has(rt, "overview-dialog"));
    click(&mut rt, "settings-open");
    rt.update(|s, _| s.settings_tab = SettingsTab::Manage);
    pump_until(&mut rt, 5.0, "manage settings", |rt| has(rt, "settings-delete"));
    click(&mut rt, "settings-delete");
    pump_until(&mut rt, 5.0, "the confirm dialog", |rt| has(rt, "confirm-delete") && has(rt, "confirm-cancel"));
    click(&mut rt, "confirm-cancel");
    pump_until(&mut rt, 5.0, "dialog closed", |rt| rt.state.confirm.is_none());
    assert!(f.home.join("projects/demo/project.json").exists(), "cancel deletes nothing");
    click(&mut rt, "settings-delete");
    pump_until(&mut rt, 5.0, "the confirm dialog again", |rt| has(rt, "confirm-delete"));
    click(&mut rt, "confirm-delete");
    pump_until(&mut rt, 10.0, "the project is gone", |rt| rt.state.projects.is_empty() && !f.home.join("projects/demo").exists());
    assert!(has(&rt, "empty-new"), "back to the empty state");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_window_reopens_the_way_it_was_left() {
    let f = Fake::new("prefs", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Alpha");
    create_project(&mut rt, "Beta");
    pump_until(&mut rt, 5.0, "two projects", |rt| has(rt, "project:alpha") && has(rt, "project:beta"));
    click(&mut rt, "project:alpha");
    pump_until(&mut rt, 5.0, "alpha open", |rt| rt.state.current.as_deref() == Some("alpha"));
    // Alpha has no threads, so its rail is hidden but still the user's open rail (R6.23): the
    // user opens it and closes it by hand, and that is what is saved.
    close_rail_by_hand(&mut rt);
    // Pin Beta from its row and sort by recent activity from the Sort menu.
    click(&mut rt, "project:beta:pin");
    pump_until(&mut rt, 5.0, "beta pinned", |rt| rt.state.is_pinned("beta") && has(rt, "sidebar-pinned-label"));
    click(&mut rt, "sidebar-sort");
    pump_until(&mut rt, 5.0, "the Sort menu", |rt| has(rt, "sidebar-sort:recent"));
    click(&mut rt, "sidebar-sort:recent");
    // The layout is handed to the hub about a second later (not on every drag tick).
    let saved = |f: &Fake| std::fs::read_to_string(f.home.join("state.json")).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).unwrap_or_default();
    pump_until(&mut rt, 10.0, "state.json written", |_| {
        let v = saved(&f);
        v["last_project"] == "alpha" && v["inspector_open"] == false && v["pinned"] == json!(["beta"]) && v["project_sort"] == "recent"
    });
    // A change in the last moment before quitting is saved too (the hub writes it as it stops).
    rt.update(|s: &mut loom_app::state::UiState, _| s.project_sort = loom_core::model::ProjectSort::Created);
    loom_app::bridge::shutdown(&mut rt.state);
    drop(rt);
    assert_eq!(saved(&f)["project_sort"], "created");

    let mut rt = f.boot();
    pump_until(&mut rt, 10.0, "alpha reopened with the Overview closed", |rt| rt.state.current.as_deref() == Some("alpha") && !rt.state.inspector.is_open());
    assert!(has(&rt, "composer-input"));
    pump_until(&mut rt, 5.0, "beta still pinned on top", |rt| has(rt, "sidebar-pinned-label") && has(rt, "project:beta"));
    assert_eq!((rt.state.pinned.as_slice(), rt.state.project_sort), (["beta".to_owned()].as_slice(), loom_core::model::ProjectSort::Created));
    assert!(rt.find("project:beta").unwrap().1 < rt.find("project:alpha").unwrap().1, "the pinned project sits above the rest");
    assert!(rt.state.project_filter.text.is_empty(), "a launch starts unfiltered");
    loom_app::bridge::shutdown(&mut rt.state);
}

/// A coordinator reply with prose, a generative UI block and a block that does not parse.
const GENUI_REPLY: &str = r#"Here is where it stands.

```openui
root = Card([Text("Threads: " ), Badge(@Count(lines)), Text(@Round(@Sum(lines, "usd"), 2)), actions], title: "Release status")
lines = [{usd: 1.25}, {usd: 2.5}, {usd: 0.333}]
actions = Row([Button("Merge them", @ToAssistant("Merge the ready threads please"), variant: "contrast"), Button("Open the spec", @OpenUrl("https://example.com/spec"))])
```

And this one is not a view:

```openui
root = Chart([1, 2, 3])
```

```diff
-old line
+new line
```
"#;

#[test]
fn generative_ui_in_a_coordinator_reply_draws_natively_and_acts_only_when_pressed() {
    let f = Fake::new("genui", json!([coord("Merge the ready threads please", "Merging them now.", json!([])), coord("release status", GENUI_REPLY, json!([]))]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "What is the release status?");
    pump_until(&mut rt, 10.0, "the generated view", |rt| has(rt, "entry:2:openui:0") && !rt.state.view().unwrap().busy);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    // Drawn natively, with the built-ins computed; the prose around it is still prose.
    let shown = text_under(&rt, "entry:2:openui:0");
    assert!(shown.contains("Release status") && shown.contains("Threads:") && shown.contains('3') && shown.contains("4.08"), "{shown}");
    assert!(!shown.contains("@Count") && !shown.contains("root ="), "no source in the view: {shown}");
    assert!(screen_text(&rt).contains("Here is where it stands."));
    // The malformed block falls back to plain code, and is not a view.
    assert!(screen_text(&rt).contains("root = Chart([1, 2, 3])"));
    assert!(!has(&rt, "entry:2:openui:1"));
    // Plain code and diff blocks carry a Copy button that copies the block as written; the
    // generated view does not.
    assert!(!has(&rt, "entry:2:code-copy:0"), "a generated view has no Copy button");
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    click(&mut rt, "entry:2:code-copy:1");
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("root = Chart([1, 2, 3])"));
    click(&mut rt, "entry:2:diff-copy:0");
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("-old line\n+new line"));
    // Nothing fired on load: no message sent, no link opened.
    assert_eq!(rt.state.view().unwrap().conv.len(), 2, "{:?}", rt.state.view().unwrap().conv);
    assert!(rt.take_url_requests().is_empty());
    let btn = |rt: &rune::Runtime<loom_app::state::UiState>, k: &str| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(k)).unwrap_or_else(|| panic!("no {k}"));
    assert!(btn(&rt, "entry:2:openui:0:btn:0").focusable && btn(&rt, "entry:2:openui:0:btn:1").focusable, "settled: the buttons can be pressed");
    assert_eq!(btn(&rt, "entry:2:openui:0:btn:1").help.as_deref(), Some("Opens https://example.com/spec"), "the link says where it goes");

    // @OpenUrl opens the web page and sends nothing.
    click(&mut rt, "entry:2:openui:0:btn:1");
    assert_eq!(rt.take_url_requests(), ["https://example.com/spec"]);
    assert_eq!(rt.state.view().unwrap().conv.len(), 2);

    // @ToAssistant sends its message as the user's, and the coordinator answers it.
    click(&mut rt, "entry:2:openui:0:btn:0");
    pump_until(&mut rt, 10.0, "the answer to the button", |rt| screen_text(rt).contains("Merging them now."));
    let conv = rt.state.view().unwrap().conv.clone();
    assert!(conv.iter().any(|e| matches!(e.body, loom_core::model::ConvBody::User { .. }) && e.text() == "Merge the ready threads please"), "{conv:?}");
    assert!(rt.take_url_requests().is_empty());
    loom_app::bridge::shutdown(&mut rt.state);
}

const CONFIRM_REPLY: &str = r#"Two threads are ready.

```openui
root = Row([Button("Merge them", @ToAssistant("Merge the ready threads please"), variant: "danger", confirm: "Merges t-0001 and t-0002 into main")])
```
"#;

#[test]
fn a_generated_button_marked_confirm_asks_first_and_runs_only_when_accepted() {
    let f = Fake::new("genui-confirm", json!([coord("Merge the ready threads please", "Merging them now.", json!([])), coord("is ready", CONFIRM_REPLY, json!([]))]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "What is ready?");
    pump_until(&mut rt, 10.0, "the generated view", |rt| has(rt, "entry:2:openui:0:btn:0") && !rt.state.view().unwrap().busy);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let btn = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("entry:2:openui:0:btn:0")).unwrap();
    assert_eq!(btn.help.as_deref(), Some("Asks you first. Sends \u{201c}Merge the ready threads please\u{201d} to the coordinator"));
    let sent = |rt: &rune::Runtime<loom_app::state::UiState>| rt.state.view().unwrap().conv.iter().any(|e| matches!(e.body, loom_core::model::ConvBody::User { .. }) && e.text() == "Merge the ready threads please");

    // The press asks, saying what the agent claims and what the press does; nothing is sent.
    click(&mut rt, "entry:2:openui:0:btn:0");
    pump_until(&mut rt, 5.0, "the confirmation", |rt| has(rt, "confirm-openui"));
    assert_eq!(text_under(&rt, "confirm-openui-says"), "Merges t-0001 and t-0002 into main");
    assert!(text_under(&rt, "confirm-openui-does").contains("Merge the ready threads please"));
    assert!(screen_text(&rt).contains("Merge them?"));
    assert!(!sent(&rt));

    // Cancel and Escape both leave it unsent.
    click(&mut rt, "confirm-cancel");
    pump_until(&mut rt, 5.0, "closed by Cancel", |rt| rt.state.confirm.is_none());
    click(&mut rt, "entry:2:openui:0:btn:0");
    pump_until(&mut rt, 5.0, "asked again", |rt| rt.state.confirm.is_some());
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    pump_until(&mut rt, 5.0, "closed by Escape", |rt| rt.state.confirm.is_none());
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!sent(&rt));

    // Accepting sends it, and the coordinator answers.
    click(&mut rt, "entry:2:openui:0:btn:0");
    pump_until(&mut rt, 5.0, "asked a third time", |rt| has(rt, "confirm-openui"));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, "confirm-openui");
    pump_until(&mut rt, 10.0, "the answer", |rt| screen_text(rt).contains("Merging them now."));
    assert!(sent(&rt) && rt.state.confirm.is_none());
    loom_app::bridge::shutdown(&mut rt.state);
}

const PHASE1_REPLY: &str = r#"Here is the phase 1 summary.

```openui
root = Card([
  Tabs([
    {label: "Overview", content: Stack([Notice("Canary rollout is ready.", title: "Heads up", tone: "info"), Text("Alpha pane")])},
    {label: "Charts", content: Stack([
      Metrics([{label: "Pass rate", value: "99.4%"}, {label: "Latency", value: "42ms"}]),
      BarChart([{label: "core", value: 200}, {label: "app", value: 100}], height: 100),
      LineChart(["t1", "t2"], [10, 20], height: 100),
      DonutChart([{label: "pass", value: 9}, {label: "fail", value: 1}]),
      Ring(0.75, label: "Coverage"),
      Steps([{title: "Build", status: "done"}, {title: "Deploy", status: "active"}])
    ])},
    {label: "Details", content: Text("Beta pane")}
  ]),
  Disclosure("Hidden notes", Text("Secret detail")),
  DataTable(["Crate", {label: "Ms", align: "end"}], [["core", 200], ["app", 100], ["genui", 50], ["term", 300]], searchable: true, page_size: 2),
  Choice([
    {label: "Deploy canary", description: "10% traffic", message: "Deploy canary now"},
    {label: "Cancel", message: "Cancel deploy"}
  ]),
  Suggestions(["Check logs"]),
  Button("Copy tag", @Copy("v0.12.0"))
], title: "Phase 1")
```
"#;

fn pick_openui_tab(rt: &mut rune::Runtime<loom_app::state::UiState>, prefix: &str, label: &str) {
    let tab = rt
        .elements()
        .into_iter()
        .find(|e| e.path.contains(prefix) && e.label.as_deref() == Some(label));
    assert!(tab.is_some(), "missing {label} tab");
    let Some(tab) = tab else { return };
    let (x, y) = (tab.rect[0] + tab.rect[2] * 0.5, tab.rect[1] + tab.rect[3] * 0.5);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn toggle_openui_disclosure(rt: &mut rune::Runtime<loom_app::state::UiState>) {
    let elements = rt.elements();
    let el = elements
        .iter()
        .find(|e| e.path.contains("/entry:2:openui:0:disc:0/") && e.key.as_deref() == Some("trigger"))
        .or_else(|| elements.iter().find(|e| e.key.as_deref() == Some("entry:2:openui:0:disc:0")));
    assert!(el.is_some(), "missing disclosure trigger");
    let Some(el) = el else { return };
    let (x, y) = (el.rect[0] + el.rect[2] * 0.5, el.rect[1] + el.rect[3] * 0.5);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn assert_choice_lock_unlock_and_retire(rt: &mut rune::Runtime<loom_app::state::UiState>) {
    let is_focusable = |rt: &rune::Runtime<loom_app::state::UiState>, k: &str| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(k)).is_some_and(|e| e.focusable)
    };
    assert!(is_focusable(rt, "entry:2:openui:0:btn:0"));
    reveal(rt, "entry:2:openui:0:btn:0");
    click(rt, "entry:2:openui:0:btn:0");
    pump_until(rt, 10.0, "choice answered", |rt| {
        has(rt, "entry:2:openui:0:answered") && screen_text(rt).contains("Deploying canary.")
    });
    assert!(text_under(rt, "entry:2:openui:0:answered").contains("Sent · Deploy canary"));
    assert!(!is_focusable(rt, "entry:2:openui:0:btn:0"));

    reveal(rt, "entry:2:openui:0:unlock");
    click(rt, "entry:2:openui:0:unlock");
    pump_until(rt, 5.0, "card unlocked", |rt| {
        !has(rt, "entry:2:openui:0:answered") && is_focusable(rt, "entry:2:openui:0:btn:0")
    });

    send_message(rt, "Another question");
    pump_until(rt, 10.0, "card retired", |rt| {
        has(rt, "entry:2:openui:0:retired") && text_under(rt, "entry:2:openui:0:retired").contains("Superseded by a newer message")
    });
}

#[test]
fn generative_ui_phase1_interactive_tabs_disclosure_datatable_choice_and_retirement() {
    let f = Fake::new(
        "genui-phase1",
        json!([
            coord("Deploy canary now", "Deploying canary.", json!([])),
            coord("Another question", "Sure thing.", json!([])),
            coord("phase 1", PHASE1_REPLY, json!([]))
        ]),
    );
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "Show phase 1");
    pump_until(&mut rt, 10.0, "the generated view", |rt| has(rt, "entry:2:openui:0") && !rt.state.view().unwrap().busy);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }

    let shown = text_under(&rt, "entry:2:openui:0");
    assert!(shown.contains("Alpha pane"), "{shown}");
    assert!(!shown.contains("Beta pane"), "{shown}");
    assert!(!shown.contains("Secret detail"), "{shown}");

    pick_openui_tab(&mut rt, "/entry:2:openui:0:tabs:0/", "Charts");
    pump_until(&mut rt, 5.0, "charts tab switched", |rt| {
        let shown = text_under(rt, "entry:2:openui:0");
        shown.contains("99.4%") && shown.contains("Coverage")
    });
    pick_openui_tab(&mut rt, "/entry:2:openui:0:tabs:0/", "Details");
    pump_until(&mut rt, 5.0, "tab switched", |rt| text_under(rt, "entry:2:openui:0").contains("Beta pane"));

    toggle_openui_disclosure(&mut rt);
    pump_until(&mut rt, 5.0, "disclosure opened", |rt| text_under(rt, "entry:2:openui:0").contains("Secret detail"));
    toggle_openui_disclosure(&mut rt);
    pump_until(&mut rt, 5.0, "disclosure closed", |rt| !text_under(rt, "entry:2:openui:0").contains("Secret detail"));

    reveal(&mut rt, "entry:2:openui:0:tbl:0:next");
    click(&mut rt, "entry:2:openui:0:tbl:0:next");
    pump_until(&mut rt, 5.0, "datatable next page", |rt| text_under(rt, "entry:2:openui:0").contains("3–4 of 4"));

    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    reveal(&mut rt, "entry:2:openui:0:btn:3");
    click(&mut rt, "entry:2:openui:0:btn:3");
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("v0.12.0"));
    reveal(&mut rt, "entry:2:openui:0:tbl:0:csv");
    click(&mut rt, "entry:2:openui:0:tbl:0:csv");
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("Crate,Ms\ncore,200\napp,100\ngenui,50\nterm,300"));

    reveal(&mut rt, "entry:2:openui:0:tbl:0:filter");
    click(&mut rt, "entry:2:openui:0:tbl:0:filter");
    type_text(&mut rt, "genui");
    pump_until(&mut rt, 5.0, "datatable filtered", |rt| text_under(rt, "entry:2:openui:0").contains("1 of 4 rows"));
    for _ in 0..5 {
        rt.key(KeyEvent { key: Key::Backspace, mods: Mods::default() });
    }
    pump_until(&mut rt, 5.0, "datatable filter cleared", |rt| text_under(rt, "entry:2:openui:0").contains("1–2 of 4"));

    assert_choice_lock_unlock_and_retire(&mut rt);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn generative_ui_in_a_thread_answers_the_thread_and_waits_while_streaming() {
    let block = "```openui\nroot = Card([Checklist([{label: \"Tests pass\", checked: true}]), Button(\"Approve\", @ToAssistant(\"Approve the fix now\"))], title: \"Fix ready\")\n```\n\n";
    // Streamed in three parts a while apart: the block is whole in the first one.
    let reply = format!("{block}{}", "The rest of this reply is still on its way while the view above is drawn. ".repeat(6));
    let rules = json!([
        coord("check the fix", "Started **Check**.", json!([{"type": "start_thread", "title": "Check", "prompt": "check the fix job", "repo": null, "kind": "research"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "Approve the fix now"}, "script": [{"report": {"status": "done", "summary": "Approved and wrapped up"}}]},
        {"when": {"role": "thread", "contains": "check the fix job"}, "script": [{"text": reply, "delay_ms": 400}, {"report": {"status": "done", "summary": "Checked the fix"}}]},
    ]);
    let f = Fake::new("genui-thread", rules);
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "Please check the fix");
    pump_until(&mut rt, 20.0, "the thread card", |rt| has(rt, "thread-card:t-0001"));
    click(&mut rt, "thread-card:t-0001");

    // While the reply streams the view is drawn, but its button is disabled.
    pump_until(&mut rt, 20.0, "the streamed view", |rt| has(rt, "thread-stream:openui:0:btn:0"));
    let live = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("thread-stream:openui:0:btn:0")).unwrap();
    assert!(!live.focusable, "a streaming view's buttons cannot be pressed");
    click(&mut rt, "thread-stream:openui:0:btn:0");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let items = |rt: &rune::Runtime<loom_app::state::UiState>| rt.state.view().unwrap().transcripts.get("t-0001").cloned().unwrap_or_default();
    assert!(!items(&rt).iter().any(|i| matches!(i.body, loom_core::model::Item::User { .. }) && i.text().contains("Approve the fix now")), "nothing sent mid-stream");

    // Settled: the same view in the transcript item, and its button answers the thread.
    pump_until(&mut rt, 20.0, "the settled reply", |rt| screen_text(rt).contains("Checked the fix") && !has(rt, "thread-stream"));
    let key = rt.elements().into_iter().filter_map(|e| e.key).find(|k| k.starts_with("item:") && k.ends_with(":openui:0:btn:0")).expect("the settled view's button");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    click(&mut rt, &key);
    pump_until(&mut rt, 20.0, "the thread's answer", |rt| screen_text(rt).contains("Approved and wrapped up"));
    assert!(items(&rt).iter().any(|i| matches!(i.body, loom_core::model::Item::User { .. }) && i.text() == "Approve the fix now"), "sent to the thread");
    assert!(!rt.state.view().unwrap().conv.iter().any(|e| e.text().contains("Approve the fix now")), "not to the coordinator");
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn the_command_palette_opens_runs_a_command_and_closes() {
    let f = Fake::new("palette", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    pump_until(&mut rt, 5.0, "the project", |rt| has(rt, "project:demo") && has(rt, "sidebar-palette"));
    assert!(!has(&rt, "palette"));

    click(&mut rt, "sidebar-palette");
    pump_until(&mut rt, 5.0, "the palette", |rt| has(rt, "palette") && has(rt, "palette-input") && has(rt, "palette-item:0"));
    let text = screen_text(&rt);
    assert!(text.contains("Loom Settings") && text.contains("Project Settings") && text.contains("Toggle Needs you") && text.contains("New project") && text.contains("Demo"));
    assert!(!text.contains("Prompt library"));
    assert!(!text.contains("Inbox"));

    type_text(&mut rt, "Project Settings");
    pump_until(&mut rt, 5.0, "the filtered list", |rt| rt.state.palette_query.text == "Project Settings" && !has(rt, "palette-item:1"));
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "Settings", |rt| rt.state.screen == Screen::Settings && !rt.state.palette_open);
    assert!(!has(&rt, "palette"));

    // Back on the main screen, Cmd+K opens it and Escape closes it.
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    pump_until(&mut rt, 5.0, "the main screen", |rt| rt.state.screen == Screen::Main);
    rt.key(KeyEvent { key: Key::Command('k'), mods: Mods { cmd: true, ..Mods::default() } });
    pump_until(&mut rt, 5.0, "the palette again", |rt| has(rt, "palette"));
    type_text(&mut rt, "zzzz");
    pump_until(&mut rt, 5.0, "the empty state", |rt| has(rt, "palette-empty"));
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    pump_until(&mut rt, 5.0, "closed", |rt| !has(rt, "palette") && !rt.state.palette_open);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn latest_shows_when_the_conversation_is_scrolled_up_and_jumps_back_to_the_end() {
    let long: String = (1..=120).map(|n| format!("Line {n} of a long answer about the checkout flow.\n\n")).collect();
    let f = Fake::new("latest", json!([coord("long answer", &long, json!([]))]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "Give me the long answer");
    pump_until(&mut rt, 10.0, "the long reply", |rt| has(rt, "entry:2") && screen_text(rt).contains("Line 120 of"));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    // At the end: following it, no pill.
    assert!(rt.state.follow.conv && !has(&rt, "conv-latest"));

    // The reader scrolls up: Rune reports it once, and "Latest" shows.
    rt.update(|_, tx| tx.scroll_to_y("conv", 0.0));
    pump_until(&mut rt, 3.0, "the Latest pill", |rt| !rt.state.follow.conv && has(rt, "conv-latest"));
    let help = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("conv-latest")).and_then(|e| e.help);
    assert_eq!(help.as_deref(), Some("Jump to the latest message"));

    // Pressing it goes back to the end and it goes away; the viewport stays at the end.
    click(&mut rt, "conv-latest");
    pump_until(&mut rt, 3.0, "the pill gone", |rt| rt.state.follow.conv && !has(rt, "conv-latest"));
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.follow.conv && !has(&rt, "conv-latest"), "it landed at the end and stays hidden");
    loom_app::bridge::shutdown(&mut rt.state);
}

/// A memory clipboard for this runtime, so Cmd+C and the Copy menu can be read back.
fn memory_clipboard(rt: &mut rune::Runtime<loom_app::state::UiState>) -> rune::clipboard::MemoryClipboard {
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    clipboard
}

/// The keyboard focus is in the element keyed `key` (or inside it).
fn focus_in(rt: &mut rune::Runtime<loom_app::state::UiState>, key: &str) -> bool {
    let mut inside = false;
    rt.update(|_, tx| inside = tx.focus_within(key));
    inside
}

fn copy_shortcut(rt: &mut rune::Runtime<loom_app::state::UiState>) {
    rt.key(KeyEvent { key: Key::Command('c'), mods: Mods { cmd: true, ..Mods::default() } });
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_selection_shows_only_the_cite_chip_and_copying_still_works() {
    let rules = json!([coord("release", "[[Ready]] The release is on **Friday**. It moved so the payments review can finish.", json!([]))]);
    let f = Fake::new("cite-copy", rules);
    let mut rt = f.boot();
    let clipboard = memory_clipboard(&mut rt);
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "When is the release?");
    pump_until(&mut rt, 10.0, "the reply", |rt| has(rt, "entry:2:p0"));
    pump_until(&mut rt, 10.0, "idle", |rt| !rt.state.view().unwrap().busy);
    assert!(!has(&rt, "annotate:entry:2"), "no per-message annotate button");

    // With focus in the composer, a selection shows the chip and leaves the focus there.
    click(&mut rt, "composer-input");
    assert!(focus_in(&mut rt, "composer-input"));
    rt.update(|_, tx| tx.select_all_text("entry:2:p0"));
    pump_until(&mut rt, 3.0, "the Cite chip", |rt| has(rt, "cite-chip"));
    assert!(focus_in(&mut rt, "composer-input"), "showing the chip moves no focus");
    assert!(!has(&rt, "cite-popover") && !has(&rt, "cite-input"), "no form until Cite is pressed");
    rt.update(|_, tx| tx.clear_text_selection());
    pump_until(&mut rt, 3.0, "the chip gone after clearing", |rt| !has(rt, "cite-chip"));

    // A drag selects; on release only the small Cite chip shows. Focus and the selection stay.
    drag_across(&mut rt, "entry:2:p0", (-200.0, 0.0), (150.0, 0.0));
    pump_until(&mut rt, 3.0, "the Cite chip", |rt| has(rt, "cite-chip"));
    let selected = rt.selected_text().expect("the drag selected words");
    assert!(selected.len() > 10, "{selected:?}");
    assert!(!has(&rt, "cite-popover") && !focus_in(&mut rt, "cite-chip"));
    let focus_before = common::a11y::focused(&rt);

    // Cmd+C copies exactly the selection, with the chip on screen, and the chip stays.
    clipboard.set_text("stale");
    copy_shortcut(&mut rt);
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some(selected.as_str()), "Cmd+C copies the selection");
    assert_eq!(rt.selected_text().as_deref(), Some(selected.as_str()));
    assert!(has(&rt, "cite-chip"));

    // Right-click Copy inside the selection copies it too, and keeps it.
    clipboard.set_text("stale");
    let (x, y) = rt.find("entry:2:p0").unwrap();
    rt.pointer_move(x - 100.0, y);
    rt.secondary_down(x - 100.0, y);
    rt.secondary_up(x - 100.0, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.selected_text().as_deref(), Some(selected.as_str()), "a right-click inside the selection keeps it");
    let copy = rt.popup_menu().and_then(|m| m.find("copy")).expect("a Copy menu");
    assert!(copy.is_enabled());
    rt.resolve_popup(Some("copy")).unwrap();
    rt.frame(1.0 / 60.0);
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some(selected.as_str()), "the Copy menu copies the selection");
    assert_eq!(common::a11y::focused(&rt), focus_before);

    // Escape hides the chip and leaves the selection.
    common::a11y::key(&mut rt, Key::Escape);
    pump_until(&mut rt, 3.0, "the chip gone", |rt| !has(rt, "cite-chip"));
    assert_eq!(rt.selected_text().as_deref(), Some(selected.as_str()), "Escape leaves the selection");

    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn a_citation_on_a_coordinator_reply_is_numbered_over_the_composer_and_sent_before_the_message() {
    // The follow-up quotes the reply, so its rule comes first.
    let rules = json!([coord("Cited from your earlier", "Noted.", json!([])), coord("release", "[[Ready]] The release is on **Friday**. It moved so the payments review can finish.", json!([]))]);
    let f = Fake::new("cite-conv", rules);
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "When is the release?");
    pump_until(&mut rt, 10.0, "the reply", |rt| has(rt, "entry:2:p0"));
    pump_until(&mut rt, 10.0, "idle", |rt| !rt.state.view().unwrap().busy);
    let cite_all = |rt: &mut rune::Runtime<loom_app::state::UiState>| {
        rt.update(|_, tx| tx.clear_text_selection());
        rt.frame(1.0 / 60.0);
        rt.update(|_, tx| tx.select_all_text("entry:2:p0"));
        pump_until(rt, 3.0, "the Cite chip", |rt| has(rt, "cite-chip"));
        click(rt, "cite-chip");
        pump_until(rt, 3.0, "the Cite popover", |rt| has(rt, "cite-popover") && !has(rt, "cite-chip"));
        pump_until(rt, 3.0, "focus in the commentary", |rt| focus_in(rt, "cite-input"));
    };

    // Cite opens the popover on the selection, with pills as plain words; only now does the
    // commentary field take focus. Add citation with no commentary cites the quote alone.
    cite_all(&mut rt);
    assert_eq!(text_under(&rt, "cite-quote"), "\u{201c}Ready The release is on Friday. It moved so the payments review can finish.\u{201d}");
    for gone in ["explain", "verify", "example", "shorter", "remove"] {
        assert!(!has(&rt, &format!("annotate-action:{gone}")), "no quick action {gone}");
    }
    click(&mut rt, "cite-add");
    pump_until(&mut rt, 3.0, "the bare citation over the composer", |rt| !has(rt, "cite-popover") && inside(rt, "conv-notes", "note-chip:1"));
    assert_eq!(text_under(&rt, "note-chip:1:n"), "1");
    assert!(text_under(&rt, "note-chip:1:quote").starts_with("\u{201c}Ready The release"));
    assert!(!has(&rt, "note-chip:1:summary"), "no commentary, no commentary text");
    assert_eq!(rt.selected_text(), None, "adding the citation clears the selection it came from");

    // With commentary: Enter adds it.
    cite_all(&mut rt);
    type_text(&mut rt, "Check the release calendar.");
    enter(&mut rt);
    pump_until(&mut rt, 3.0, "citation 2", |rt| has(rt, "note-chip:2"));
    assert_eq!(text_under(&rt, "note-chip:2:summary"), "Check the release calendar.");

    // A third, then removed: only the first two are sent.
    cite_all(&mut rt);
    click(&mut rt, "cite-add");
    pump_until(&mut rt, 3.0, "citation 3", |rt| has(rt, "note-chip:3"));
    click(&mut rt, "note-chip:3:remove");
    pump_until(&mut rt, 3.0, "citation 3 removed", |rt| !has(rt, "note-chip:3") && rt.state.conv_notes.len() == 2);

    // Cancel closes the popover and adds nothing.
    cite_all(&mut rt);
    click(&mut rt, "cite-cancel");
    pump_until(&mut rt, 3.0, "the popover closed", |rt| !has(rt, "cite-popover"));
    assert_eq!(rt.state.conv_notes.len(), 2);
    // Escape in the commentary field cancels too.
    cite_all(&mut rt);
    common::a11y::key(&mut rt, Key::Escape);
    pump_until(&mut rt, 3.0, "the popover closed by Escape", |rt| !has(rt, "cite-popover"));
    assert_eq!(rt.state.conv_notes.len(), 2);

    // With the composer empty the citations alone can be sent; they go first, numbered.
    assert!(rt.state.draft.text.is_empty());
    click(&mut rt, "composer-send");
    let sent = |rt: &rune::Runtime<loom_app::state::UiState>| rt.state.view().unwrap().conv.iter().find(|e| matches!(e.body, loom_core::model::ConvBody::User { .. }) && e.text().starts_with("Cited from your earlier")).map(|e| e.text().to_owned());
    pump_until(&mut rt, 10.0, "the citations sent to the coordinator", |rt| sent(rt).is_some());
    let quote = "The release is on Friday. It moved so the payments review can finish.";
    assert_eq!(sent(&rt).unwrap(), format!("Cited from your earlier messages:\n\n1. \"Ready {quote}\"\n\n2. \"Ready {quote}\"\n   Check the release calendar."));
    assert!(rt.state.conv_notes.is_empty() && !has(&rt, "conv-notes"), "sent once, then gone");
    pump_until(&mut rt, 10.0, "the coordinator's answer", |rt| screen_text(rt).contains("Noted."));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn selecting_words_in_a_thread_reply_cites_them_and_the_citation_goes_before_the_message() {
    let rules = json!([
        coord("look into", "Started **Totals**.", json!([{"type": "start_thread", "title": "Totals", "prompt": "check the totals", "repo": null, "kind": "research"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "check the totals"}, "script": [{"text": "The total rounds half cents down in applyTax."}, {"report": {"status": "done", "summary": "Checked"}}]},
        {"when": {"role": "thread", "contains": "Cited from your earlier"}, "script": [{"report": {"status": "done", "summary": "Explained the rounding"}}]},
    ]);
    let f = Fake::new("cite-thread", rules);
    let mut rt = f.boot();
    let clipboard = memory_clipboard(&mut rt);
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "look into the totals");
    pump_until(&mut rt, 20.0, "the thread card", |rt| has(rt, "thread-card:t-0001"));
    click(&mut rt, "thread-card:t-0001");
    let reply = |rt: &rune::Runtime<loom_app::state::UiState>| rt.state.view().unwrap().transcripts.get("t-0001").and_then(|items| items.iter().find(|i| matches!(i.body, loom_core::model::Item::Assistant { .. })).map(|i| i.n));
    pump_until(&mut rt, 20.0, "the thread's reply", |rt| reply(rt).is_some_and(|n| has(rt, &format!("item:{n}:p0"))) && rt.state.thread("t-0001").is_some_and(|t| t.state.kind() != StateKind::Working));
    let n = reply(&rt).unwrap();
    assert!(!has(&rt, &format!("annotate:item:{n}")), "no per-message annotate button");

    // A selection inside the reply shows the chip; Cmd+C still copies it.
    let p0 = format!("item:{n}:p0");
    rt.update(move |_, tx| tx.select_text(p0.clone(), 4..25));
    pump_until(&mut rt, 3.0, "the Cite chip", |rt| has(rt, "cite-chip"));
    assert!(!has(&rt, "cite-popover"));
    copy_shortcut(&mut rt);
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("total rounds half cen"));

    // The chip keeps the selection when pressed, and opens the popover under the message.
    click(&mut rt, "cite-chip");
    pump_until(&mut rt, 3.0, "the popover on the selection", |rt| has(rt, "cite-popover"));
    assert_eq!(text_under(&rt, "cite-quote"), "\u{201c}total rounds half cen\u{201d}");
    assert!(inside(&rt, "thread-list", "cite-popover"), "under the thread's message");
    pump_until(&mut rt, 3.0, "focus in the commentary", |rt| focus_in(rt, "cite-input"));
    type_text(&mut rt, "Why down?");
    click(&mut rt, "cite-add");
    pump_until(&mut rt, 3.0, "the citation over the thread composer", |rt| !has(rt, "cite-popover") && inside(rt, "thread-notes", "note-chip:1"));
    assert_eq!(text_under(&rt, "note-chip:1:summary"), "Why down?");
    assert!(!has(&rt, "conv-notes"), "a thread's citation waits in that thread's composer only");

    // Sent with a message: the citation first, then the words typed.
    click(&mut rt, "thread-composer-input");
    type_text(&mut rt, "Then fix it.");
    enter(&mut rt);
    let sent = |rt: &rune::Runtime<loom_app::state::UiState>| rt.state.view().unwrap().transcripts.get("t-0001").and_then(|items| items.iter().find(|i| matches!(i.body, loom_core::model::Item::User { .. }) && i.text().starts_with("Cited from your earlier")).map(|i| i.text().to_owned()));
    pump_until(&mut rt, 10.0, "the citation sent to the thread", |rt| sent(rt).is_some());
    assert_eq!(sent(&rt).unwrap(), "Cited from your earlier message:\n\n1. \"total rounds half cen\"\n   Why down?\n\nThen fix it.");
    assert!(rt.state.thread_notes.is_empty() && !has(&rt, "thread-notes"));
    assert!(!rt.state.view().unwrap().conv.iter().any(|e| e.text().contains("Cited from your earlier")), "it never went to the coordinator");
    pump_until(&mut rt, 20.0, "the thread's answer", |rt| screen_text(rt).contains("Explained the rounding"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn a_setting_that_cannot_be_saved_says_so_beside_it_until_retried_or_left() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fake::new("write-error", json!([]));
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    let dir = f.home.join("projects/demo");
    let lock = |mode: u32| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
    click(&mut rt, "settings-open");
    pump_until(&mut rt, 5.0, "settings", |rt| rt.state.screen == Screen::Settings && has(rt, "settings-name"));

    // The project folder cannot be written: the rename is refused on disk, and said beside Name.
    lock(0o555);
    click(&mut rt, "settings-name");
    type_text(&mut rt, " two");
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "the inline error", |rt| has(rt, "write-error:settings-name"));
    assert!(text_under(&rt, "write-error:settings-name").contains("Could not save project"));
    assert!(!has(&rt, "settings-saved:settings-name"), "a failed save never says Saved");
    assert!(inside(&rt, "settings-general", "write-error:settings-name"));

    // Retried once it can be written: the line goes and the name is on disk.
    lock(0o755);
    type_text(&mut rt, "!");
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "the error cleared", |rt| !has(rt, "write-error:settings-name") && rt.state.writes.is_empty());
    pump_until(&mut rt, 5.0, "saved on disk", |_| std::fs::read_to_string(dir.join("project.json")).is_ok_and(|s| s.contains("Demo two!")));

    // Failing again, then leaving Settings: nothing lingers for the next visit.
    lock(0o555);
    type_text(&mut rt, "?");
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "the inline error again", |rt| has(rt, "write-error:settings-name"));
    lock(0o755);
    click(&mut rt, "settings-back");
    pump_until(&mut rt, 5.0, "back on the main screen", |rt| rt.state.screen == Screen::Main);
    assert!(rt.state.writes.is_empty() && !has(&rt, "write-error:settings-name"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn quiet_reports_toggle_in_thread_menu_persists_and_shows_pill() {
    let rules = json!([
        coord("start", "Started.", json!([{"type": "start_thread", "title": "Poller", "prompt": "do poll", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread"}, "script": [{"report": {"status": "done", "summary": "Done"}}]},
    ]);
    let f = Fake::new("quiet-toggle-ui", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "start");
    // The turn must end first: the header moves its buttons then, and a click could miss them.
    pump_until(&mut rt, 15.0, "thread finished", |rt| rt.state.thread("t-0001").is_some_and(|t| !t.last_report.is_empty() && !matches!(t.state.kind(), StateKind::Queued | StateKind::Working)));
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "thread details trigger", |rt| has(rt, "thread-details"));
    click(&mut rt, "thread-menu");
    pump_until(&mut rt, 5.0, "thread menu open", |rt| has(rt, "thread-menu-copy-id"));
    assert!(!has(&rt, "thread-menu-quiet"), "Quiet reports toggle moved into Details");
    rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "thread-details");
    pump_until(&mut rt, 5.0, "quiet toggle in details", |rt| has(rt, "thread-details-quiet-toggle"));
    click(&mut rt, "thread-details-quiet-toggle");
    pump_until(&mut rt, 5.0, "quiet enabled", |rt| rt.state.thread("t-0001").is_some_and(|t| t.quiet) && text_under(rt, "thread-details-quiet").contains("On"));

    click(&mut rt, "thread-details-quiet-toggle");
    pump_until(&mut rt, 5.0, "quiet disabled", |rt| rt.state.thread("t-0001").is_some_and(|t| !t.quiet) && text_under(rt, "thread-details-quiet").contains("Off"));
}

#[test]
fn a_settings_visit_never_undoes_a_change_made_elsewhere() {
    let f = Fake::new("settings-stale-drafts", json!([]));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    let elsewhere = |rt: &mut rune::Runtime<loom_app::state::UiState>, goal: &str, setup: &str| {
        let mut repos = rt.state.project().unwrap().repos.clone();
        repos[0].setup_cmd = setup.into();
        for edit in [ProjectEdit::Goal(goal.into()), ProjectEdit::Repos(repos)] {
            rt.update(|s, _| s.send(Command::UpdateProject { slug: "demo".into(), edit: edit.clone() }));
        }
        pump_until(rt, 5.0, "the change arrived", |rt| rt.state.project().is_some_and(|p| p.goal == goal && p.repos[0].setup_cmd == setup));
    };
    let open = |rt: &mut rune::Runtime<loom_app::state::UiState>| {
        rt.update(|s, _| {
            s.load_settings_drafts();
            s.screen = Screen::Settings;
        });
        rt.frame(1.0 / 60.0);
    };
    let saved = |rt: &mut rune::Runtime<loom_app::state::UiState>| {
        // A later edit that lands proves that nothing sent on leaving is still on its way.
        for name in ["Later", "Demo"] {
            rt.update(|s, _| s.send(Command::UpdateProject { slug: "demo".into(), edit: ProjectEdit::Name(name.into()) }));
            pump_until(rt, 5.0, "the hub caught up", |rt| rt.state.project().is_some_and(|p| p.name == name));
        }
        let p = rt.state.project().unwrap();
        (p.goal.clone(), p.repos[0].setup_cmd.clone())
    };

    // Changed between two visits.
    open(&mut rt);
    rt.update(|s, _| s.leave_settings());
    elsewhere(&mut rt, "Ship it", "npm ci");
    open(&mut rt);
    rt.update(|s, _| s.leave_settings());
    assert_eq!(saved(&mut rt), ("Ship it".into(), "npm ci".into()));

    // Changed during a visit: clean fields follow, and the user's own edit still wins.
    open(&mut rt);
    rt.update(|s, _| s.goal_edit = rune::TextEdit::new("Mine"));
    elsewhere(&mut rt, "Theirs", "make deps");
    rt.update(|s, _| s.leave_settings());
    pump_until(&mut rt, 5.0, "the user's edit saved", |rt| rt.state.project().is_some_and(|p| p.goal == "Mine"));
    assert_eq!(saved(&mut rt), ("Mine".into(), "make deps".into()));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn each_repository_has_its_own_setup_command() {
    let f = Fake::new("setup-per-repo", json!([]));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    // A second repository, added from Settings > Environment.
    let second = f.root.join("second");
    std::fs::create_dir_all(&second).unwrap();
    git(&second, &["init", "-q", "-b", "main"]);
    git(&second, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
    rt.update(|s, _| {
        s.load_settings_drafts();
        s.screen = Screen::Settings;
        s.settings_tab = SettingsTab::General;
    });
    pump_until(&mut rt, 3.0, "the general tab", |rt| has(rt, "settings-repo-add"));
    reveal(&mut rt, "settings-repo-add");
    click(&mut rt, "settings-repo-add");
    pump_until(&mut rt, 5.0, "folder picker", |rt| rt.file_dialog().is_some());
    rt.resolve_file_dialog(Some(second.clone())).unwrap();
    pump_until(&mut rt, 5.0, "two repositories", |rt| rt.state.project().is_some_and(|p| p.repos.len() == 2));
    let names: Vec<String> = rt.state.project().unwrap().repos.iter().map(|r| r.name.clone()).collect();
    let key = |i: usize| -> &'static str { Box::leak(loom_app::state::setup_key(&names[i]).into_boxed_str()) };
    pump_until(&mut rt, 3.0, "a setup field per repository", |rt| has(rt, key(0)) && has(rt, key(1)));
    assert!(!has(&rt, "settings-setup"), "the old first-repository-only field is gone");

    // Each field saves into its own repository, and says so beside it.
    for (i, cmd) in [(1, "make deps"), (0, "npm ci")] {
        reveal(&mut rt, key(i));
        click(&mut rt, key(i));
        type_text(&mut rt, cmd);
        enter(&mut rt);
        pump_until(&mut rt, 5.0, "saved", |rt| rt.state.project().is_some_and(|p| p.repos[i].setup_cmd == cmd));
    }
    let p = rt.state.project().unwrap().clone();
    assert_eq!((p.repos[0].setup_cmd.as_str(), p.repos[1].setup_cmd.as_str()), ("npm ci", "make deps"));
    let saved: loom_core::model::Project = serde_json::from_str(&std::fs::read_to_string(f.home.join("projects/demo/project.json")).unwrap()).unwrap();
    assert_eq!(saved.repos[1].setup_cmd, "make deps", "on disk too");

    // Escape puts back the saved command of that repository only.
    click(&mut rt, key(1));
    type_text(&mut rt, " --typo");
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    pump_until(&mut rt, 2.0, "restored", |rt| rt.state.setup_edits.get(&names[1]).is_some_and(|e| e.text == "make deps"));
    assert_eq!(rt.state.screen, Screen::Settings);

    // Two fields changed and not yet saved: leaving the page saves both, neither undoes the other.
    rt.update(|s, _| {
        for (name, cmd) in s.setup_edits.iter_mut() {
            *cmd = rune::TextEdit::new(format!("setup {name}"));
        }
    });
    rt.update(|s, _| s.leave_settings());
    pump_until(&mut rt, 5.0, "both saved", |rt| rt.state.project().is_some_and(|p| p.repos.iter().all(|r| r.setup_cmd == format!("setup {}", r.name))));
    rt.update(|s, _| {
        s.screen = Screen::Settings;
        s.settings_tab = SettingsTab::General;
    });
    pump_until(&mut rt, 3.0, "back on the tab", |rt| has(rt, key(1)));

    // A repository without a worktree runs no setup, so it has no field.
    reveal(&mut rt, Box::leak(format!("settings-repo-worktree:{}", names[1]).into_boxed_str()));
    click(&mut rt, &format!("settings-repo-worktree:{}", names[1]));
    pump_until(&mut rt, 5.0, "no worktree", |rt| rt.state.project().is_some_and(|p| !p.repos[1].use_worktree));
    pump_until(&mut rt, 2.0, "the field goes", |rt| !has(rt, key(1)) && has(rt, key(0)));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn palette_messages_scope_tab_search_and_jump_to_coordinator_and_unloaded_thread() {
    let f = Fake::new(
        "palette-msg-jump",
        json!([
            coord("route checkout work", "Coordinator started the checkout worker with cobalt-beacon.", json!([
                {"type": "start_thread", "title": "Checkout worker", "prompt": "audit payment retries", "repo": null, "kind": "research"}
            ])),
            {"when": {"role": "thread", "contains": "audit payment retries"}, "script": [
                {"text": "Worker found amber-lantern retry bug in checkout."},
                {"report": {"status": "done", "summary": "Completed amber-lantern analysis."}}
            ]},
            quiet_reports(),
        ]),
    );
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "route checkout work");
    pump_until(&mut rt, 15.0, "thread finished", |rt| {
        rt.state.view().is_some_and(|v| {
            v.conv.iter().any(|e| e.text().contains("cobalt-beacon"))
                && v.threads.iter().any(|t| {
                    t.title == "Checkout worker"
                        && t.last_report.contains("amber-lantern")
                        && !matches!(t.state.kind(), StateKind::Working | StateKind::Queued)
                })
        })
    });
    let tid = rt.state.view().unwrap().threads.iter().find(|t| t.title == "Checkout worker").unwrap().id.clone();

    // Ensure the thread transcript is NOT loaded in UiState yet so we exercise `pending_reveal`.
    rt.update(|s, _| {
        if let Some(v) = s.view_mut() {
            v.transcripts.remove(&tid);
        }
    });
    assert!(!rt.state.view().unwrap().transcripts.contains_key(&tid));

    // Open ⌘K, press Tab to switch to Messages scope, search for thread assistant text, press Enter.
    rt.key(KeyEvent { key: Key::Command('k'), mods: Mods { cmd: true, ..Mods::default() } });
    pump_until(&mut rt, 5.0, "palette open", |rt| has(rt, "palette") && has(rt, "palette-scope"));
    rt.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
    pump_until(&mut rt, 5.0, "messages scope", |rt| rt.state.palette_scope == loom_app::state::PaletteScope::Messages);

    type_text(&mut rt, "amber-lantern");
    pump_until(&mut rt, 5.0, "message search hit", |rt| has(rt, "palette-item:0") && screen_text(rt).contains("amber-lantern"));
    // Row must never draw the raw thread id.
    assert!(!screen_text(&rt).contains(&tid), "message row must show thread title, never raw tid");

    enter(&mut rt);
    pump_until(&mut rt, 5.0, "jumped to thread and loaded transcript", |rt| {
        !rt.state.palette_open
            && rt.state.open_thread.as_deref() == Some(tid.as_str())
            && rt.state.view().is_some_and(|v| v.transcripts.contains_key(&tid))
            && rt.state.pending_reveal.is_none()
    });
    assert!(screen_text(&rt).contains("amber-lantern"));

    // Now search for a Coordinator message from inside the thread and verify jump back to Coordinator entry:{n}.
    rt.key(KeyEvent { key: Key::Command('k'), mods: Mods { cmd: true, ..Mods::default() } });
    pump_until(&mut rt, 5.0, "palette reopened", |rt| has(rt, "palette"));
    rt.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
    pump_until(&mut rt, 5.0, "messages scope again", |rt| rt.state.palette_scope == loom_app::state::PaletteScope::Messages);
    type_text(&mut rt, "cobalt-beacon");
    pump_until(&mut rt, 5.0, "coordinator hit", |rt| has(rt, "palette-item:0") && screen_text(rt).contains("cobalt-beacon"));
    enter(&mut rt);
    pump_until(&mut rt, 5.0, "jumped to coordinator entry", |rt| {
        !rt.state.palette_open && rt.state.open_thread.is_none() && rt.state.pending_reveal.is_none() && screen_text(rt).contains("cobalt-beacon")
    });
    loom_app::bridge::shutdown(&mut rt.state);
}

const PHASE2_FORM_REPLY: &str = r#"Configure the release.

```openui
root = Card([Form([
  Input("Service", bind: $service, required: true, pattern: "^[a-z0-9-]+$"),
  Select("Environment", [{label: "Staging", value: "staging"}, {label: "Live", value: "production"}], bind: $env, value: "staging"),
  Stepper("Replicas", bind: $replicas, min: 1, max: 5, value: 1),
  Toggle("Dry run", bind: $dry_run, value: false),
  Submit("Deploy", message: "Deploy $service to $env x$replicas dry=$dry_run", variant: "contrast")
])], title: "Release form", expandable: true)
```
"#;

fn assert_phase2_form_validation_and_submit(rt: &mut rune::Runtime<loom_app::state::UiState>) {
    reveal(rt, "entry:2:openui:0:btn:0");
    click(rt, "entry:2:openui:0:btn:0");
    pump_until(rt, 5.0, "required error", |rt| text_under(rt, "entry:2:openui:0").contains("Required"));

    click(rt, "entry:2:openui:0:field:service");
    type_text(rt, "Bad!");
    click(rt, "entry:2:openui:0:btn:0");
    pump_until(rt, 5.0, "pattern error", |rt| {
        text_under(rt, "entry:2:openui:0").contains("Does not match expected format")
    });

    click(rt, "entry:2:openui:0:field:service");
    rt.key(KeyEvent { key: Key::End, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    for _ in 0..4 {
        rt.key(KeyEvent { key: Key::Backspace, mods: Mods::default() });
        rt.frame(1.0 / 60.0);
    }
    type_text(rt, "api-v2");
    click(rt, "entry:2:openui:0:field:env");
    pump_until(rt, 5.0, "select options", |rt| has(rt, "entry:2:openui:0:field:env:opt:1"));
    click(rt, "entry:2:openui:0:field:env:opt:1");
    pump_until(rt, 5.0, "the option's label shown", |rt| text_under(rt, "entry:2:openui:0:field:env").contains("Live"));
    click(rt, "entry:2:openui:0:field:replicas:inc");
    click(rt, "entry:2:openui:0:field:dry_run");
    reveal(rt, "entry:2:openui:0:btn:0");
    click(rt, "entry:2:openui:0:btn:0");
    let card_txt = text_under(rt, "entry:2:openui:0");
    assert!(!card_txt.contains("Fix "), "unexpected validation errors after submit: {card_txt}");
    assert!(has(rt, "entry:2:openui:0:answered") && has(rt, "entry:2:openui:0:unlock"), "card not locked; card_txt={card_txt}");
    assert!(text_under(rt, "entry:2:openui:0:answered").contains("Sent · Deploy"));
    assert!(text_under(rt, "entry:2:openui:0:unlock").contains("Change"));
    pump_until(rt, 5.0, "user message recorded", |rt| rt.state.view().is_some_and(|v| v.conv.len() >= 3));
    // The reply can land in the same frame, so look for the last user message, not the last entry.
    let sent = rt.state.view().and_then(|v| v.conv.iter().rfind(|e| matches!(e.body, loom_core::model::ConvBody::User { .. }))).map(|e| e.text().to_owned());
    assert_eq!(sent.as_deref(), Some("Deploy api-v2 to production x2 dry=yes"));
    pump_until(rt, 10.0, "form reply landed", |rt| rt.state.view().is_some_and(|v| v.conv.iter().any(|e| e.text().contains("Deploying api-v2."))));
}

fn assert_phase2_expand_modal(rt: &mut rune::Runtime<loom_app::state::UiState>) {
    reveal(rt, "entry:2:openui:0:expand");
    click(rt, "entry:2:openui:0:expand");
    pump_until(rt, 5.0, "expand dialog opened", |rt| has(rt, "openui-expand-dialog"));
    click(rt, "close");
    pump_until(rt, 5.0, "expand dialog closed", |rt| !has(rt, "openui-expand-dialog"));
}

#[test]
fn generative_ui_phase2_form_validation_controls_submit_and_expand_modal() {
    let f = Fake::new(
        "genui-phase2-form",
        json!([
            coord("Deploy api-v2 to production x2 dry=yes", "Deploying api-v2.", json!([])),
            coord("configure release", PHASE2_FORM_REPLY, json!([]))
        ]),
    );
    let mut rt = f.boot();
    create_project(&mut rt, "Demo");
    send_message(&mut rt, "Please configure release");
    pump_until(&mut rt, 10.0, "phase2 form rendered", |rt| {
        has(rt, "entry:2:openui:0:btn:0") && !rt.state.view().unwrap().busy
    });
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }

    assert_phase2_form_validation_and_submit(&mut rt);
    assert_phase2_expand_modal(&mut rt);
    loom_app::bridge::shutdown(&mut rt.state);
}
