//! The slash-skill picker on both composers, driven through the real app (headless, real hub,
//! fake CLI). The skill list is pinned so the test never reads the user's own skill folders.

mod common;
use common::*;
use loom_app::state::{Screen, UiState};
use loom_app::view::mention;
use loom_app::compose::Target;
use loom_core::model::StateKind;
use loom_core::skills::{Catalog, Skill};
use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::json;

fn key(rt: &mut Runtime<UiState>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
}

fn cmd_enter(rt: &mut Runtime<UiState>) {
    rt.key(KeyEvent { key: Key::Enter, mods: Mods { cmd: true, ..Mods::default() } });
    rt.frame(1.0 / 60.0);
}

fn skill(name: &str, description: &str, providers: &[&'static str]) -> Skill {
    Skill { name: name.into(), description: description.into(), providers: providers.to_vec() }
}

/// `sk-01` .. `sk-12` (more than the list shows at once), then `rex` and a plugin skill.
fn pin_skills(rt: &mut Runtime<UiState>) -> Vec<String> {
    let mut all: Vec<Skill> = (1..=12).map(|i| skill(&format!("sk-{i:02}"), &format!("Skill number {i}."), &["pi"])).collect();
    all.push(skill("devtools:prep-pr", "Prepare a PR.", &["pi"]));
    all.push(skill("rex", "Drive Rex terminals.", &["pi"]));
    all.sort_by_key(|a| a.name.to_lowercase());
    let names = all.iter().map(|s| s.name.clone()).collect();
    rt.update(move |s, _| s.slash.catalog = Catalog::pinned(all));
    rt.frame(1.0 / 60.0);
    names
}

fn clear_draft(rt: &mut Runtime<UiState>) {
    rt.update(|s, _| {
        s.draft.clear();
        s.thread_draft.clear();
        s.slash.close();
    });
    rt.frame(1.0 / 60.0);
}

fn item_keys(rt: &Runtime<UiState>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with("slash-item:")).collect()
}

fn sel(rt: &Runtime<UiState>) -> Option<usize> {
    rt.state.slash.open.map(|(_, i)| i)
}

fn assert_slash_dismiss_hide_and_submit(rt: &mut Runtime<UiState>) {
    clear_draft(rt);
    click(rt, "composer-input");
    type_text(rt, "/s");
    assert!(has(rt, "slash"));
    key(rt, Key::Escape);
    assert!(!has(rt, "slash") && rt.state.slash.dismissed.is_some());
    type_text(rt, "k");
    assert_eq!(rt.state.draft.text, "/sk");
    assert!(!has(rt, "slash"));
    for _ in 0..3 { key(rt, Key::Backspace); }
    assert_eq!(rt.state.draft.text, "");
    assert!(rt.state.slash.dismissed.is_none());
    type_text(rt, "/");
    assert!(has(rt, "slash"));

    click(rt, "settings-open");
    assert_eq!(rt.state.screen, Screen::Settings);
    assert!(!has(rt, "slash"));
    click(rt, "settings-back");
    assert_eq!(rt.state.screen, Screen::Main);
    clear_draft(rt);
    click(rt, "composer-input");
    type_text(rt, "/");
    assert!(has(rt, "slash"));
    rt.update(|s, _| s.confirm = Some(loom_app::state::Confirm::Delete { slug: "demo".into(), name: "Demo".into(), worktrees: 0, remove_worktrees: false }));
    rt.frame(1.0 / 60.0);
    assert!(!has(rt, "slash"));
    rt.update(|s, _| s.confirm = None);
    rt.frame(1.0 / 60.0);

    clear_draft(rt);
    click(rt, "composer-input");
    type_text(rt, "/sk-0");
    assert!(has(rt, "slash"));
    cmd_enter(rt);
    assert!(rt.state.draft.text.is_empty() && rt.state.slash.open.is_none() && !has(rt, "slash"));
}

#[test]
fn the_coordinator_picker_opens_moves_picks_dismisses_hides_and_clears_on_submit() {
    let f = Fake::new("slash-coord", json!([coord("sk-", "Noted.", json!([])), quiet_reports()]));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    let names = pin_skills(&mut rt);
    let n = names.len();
    assert!(!has(&rt, "slash"));

    click(&mut rt, "composer-input");
    type_text(&mut rt, "/");
    assert!(has(&rt, "slash") && has(&rt, "slash-list"));
    assert_eq!(rt.state.slash.open, Some((Target::Coordinator, 0)));
    assert_eq!(item_keys(&rt).len(), loom_app::view::slash::ROWS);
    assert_eq!(item_keys(&rt)[0], "slash-item:btw");
    assert_eq!(item_keys(&rt)[1], "slash-item:better");
    assert_eq!(item_keys(&rt)[2], format!("slash-item:{}", names[0]));
    assert!(text_under(&rt, "slash-count").contains(&format!("{n} skills")));

    let total = n + 2;
    key(&mut rt, Key::Down); key(&mut rt, Key::Down);
    assert_eq!(sel(&rt), Some(2));
    key(&mut rt, Key::Up); key(&mut rt, Key::Up);
    assert_eq!(sel(&rt), Some(0));
    key(&mut rt, Key::Up);
    assert_eq!(sel(&rt), Some(total - 1));
    assert!(has(&rt, &format!("slash-item:{}", names[n - 1])) && !has(&rt, "slash-item:btw"));
    key(&mut rt, Key::Up);
    assert_eq!(sel(&rt), Some(total - 2));
    assert!(has(&rt, &format!("slash-item:{}", names[n - 1])));
    key(&mut rt, Key::Down); key(&mut rt, Key::Down);
    assert_eq!(sel(&rt), Some(0));
    assert!(has(&rt, "slash-item:btw") && rt.state.draft.text == "/");

    let conv_before = rt.state.view().unwrap().conv.len();
    key(&mut rt, Key::Down); key(&mut rt, Key::Down); key(&mut rt, Key::Down);
    enter(&mut rt);
    assert_eq!(rt.state.draft.text, format!("/{} ", names[1]));
    assert!(!has(&rt, "slash") && rt.state.slash.open.is_none() && rt.state.view().unwrap().conv.len() == conv_before);

    clear_draft(&mut rt);
    click(&mut rt, "composer-input");
    type_text(&mut rt, "/rex");
    assert_eq!(item_keys(&rt), ["slash-item:rex"]);
    key(&mut rt, Key::Tab);
    assert_eq!(rt.state.draft.text, "/rex ");
    assert!(!has(&rt, "slash"));

    assert_slash_dismiss_hide_and_submit(&mut rt);
}

fn reopen_slash_at(rt: &mut Runtime<UiState>, text: &str, caret_prefix: &str) {
    clear_draft(rt);
    click(rt, "composer-input");
    type_text(rt, text);
    let pos = caret_prefix.len();
    rt.update(move |s, _| {
        s.draft.set_caret(pos);
        loom_app::view::slash::edited(s, Target::Coordinator);
    });
    rt.frame(1.0 / 60.0);
    assert!(has(rt, "slash"), "caret after `{caret_prefix}` in `{text}` should open slash");
}

#[test]
fn the_picker_opens_mid_message_and_replaces_only_its_word() {
    let f = Fake::new("slash-mid", json!([coord("review", "Noted.", json!([])), quiet_reports()]));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    pin_skills(&mut rt);

    click(&mut rt, "composer-input");
    type_text(&mut rt, "Please review this /re");
    assert!(has(&rt, "slash") && item_keys(&rt)[0] == "slash-item:rex");
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.draft.text, "Please review this /rex ");
    assert_eq!(rt.state.draft.focus, rt.state.draft.text.len());
    assert!(!has(&rt, "slash"));

    type_text(&mut rt, "then\n/devtools:pr");
    assert_eq!(item_keys(&rt), ["slash-item:devtools:prep-pr"]);
    key(&mut rt, Key::Tab);
    assert_eq!(rt.state.draft.text, "Please review this /rex then\n/devtools:prep-pr ");

    for (draft, prefix, use_enter, want_text, want_focus) in [
        ("run /re now", "run /re", false, "run /rex now", "run /rex "),
        ("foo /bar", "foo /", false, "foo /rex bar", "foo /rex "),
        ("/re, now", "/re", true, "/rex , now", "/rex "),
        ("run /rx now", "run /r", false, "run /rex x now", "run /rex "),
        ("first /re\nsecond line", "first /re", true, "first /rex \nsecond line", "first /rex "),
    ] {
        reopen_slash_at(&mut rt, draft, prefix);
        if use_enter { key(&mut rt, Key::Enter); } else { click(&mut rt, "slash-item:rex"); }
        assert_eq!(rt.state.draft.text, want_text);
        assert_eq!(rt.state.draft.focus, want_focus.len());
    }

    for typed in ["see /Users/derek/shot.png", "open https://x.y/z", "either foo/bar", "a //comment"] {
        clear_draft(&mut rt);
        click(&mut rt, "composer-input");
        type_text(&mut rt, typed);
        assert!(!has(&rt, "slash") && rt.state.slash.open.is_none(), "{typed}");
    }

    clear_draft(&mut rt);
    click(&mut rt, "composer-input");
    type_text(&mut rt, "try /s");
    assert!(has(&rt, "slash"));
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.slash.dismissed, Some((Target::Coordinator, 4)));
    type_text(&mut rt, "k");
    assert!(!has(&rt, "slash"));
    type_text(&mut rt, " and /");
    assert!(has(&rt, "slash"));

    clear_draft(&mut rt);
    click(&mut rt, "composer-input");
    type_text(&mut rt, "ask @");
    assert!(rt.state.slash.open.is_none() && !has(&rt, "slash"));
    type_text(&mut rt, " /");
    assert!(has(&rt, "slash") && !has(&rt, "mention"));

    clear_draft(&mut rt);
    click(&mut rt, "composer-input");
    type_text(&mut rt, "review it with /re");
    key(&mut rt, Key::Enter); key(&mut rt, Key::Enter);
    pump_until(&mut rt, 10.0, "the sent message", |rt| rt.state.view().is_some_and(|v| v.conv.iter().any(|e| matches!(e.body, loom_core::model::ConvBody::User { .. }) && e.text().trim_end() == "review it with /rex")));
    loom_app::bridge::shutdown(&mut rt.state);
}

fn assert_thread_slash_guards_and_send(rt: &mut Runtime<UiState>, f: &Fake) {
    for typed in ["see /Users/derek/shot.png", "open https://x.y/z", "either foo/bar"] {
        clear_draft(rt);
        click(rt, "thread-composer-input");
        type_text(rt, typed);
        assert!(!has(rt, "slash") && rt.state.slash.open.is_none(), "{typed}");
    }
    clear_draft(rt);
    click(rt, "thread-composer-input");
    type_text(rt, "try /s");
    key(rt, Key::Escape);
    assert_eq!(rt.state.slash.dismissed, Some((Target::Thread, 4)));
    type_text(rt, "k and /");
    assert!(has(rt, "slash"));
    clear_draft(rt);

    click(rt, "thread-composer-input");
    type_text(rt, "/sk-0");
    assert_eq!(rt.state.slash.open.map(|(t, _)| t), Some(Target::Thread));
    cmd_enter(rt);
    assert_eq!(rt.state.slash.open, None);
    assert!(rt.state.thread_draft.text.is_empty());

    pump_until(rt, 20.0, "the first skill turn", |rt| rt.state.thread("t-0001").is_some_and(|t| !matches!(t.state.kind(), StateKind::Working | StateKind::Queued)));
    click(rt, "thread-composer-input");
    type_text(rt, "Check the diff, then /re");
    key(rt, Key::Enter);
    assert_eq!(rt.state.thread_draft.text, "Check the diff, then /rex ");
    type_text(rt, "sk-02 last");
    key(rt, Key::Enter);
    pump_until(rt, 20.0, "the worker got the mid-message skill", |_| f.sent_texts().iter().any(|t| t.ends_with("\nCheck the diff, then /rex sk-02 last")));
}

#[test]
fn the_thread_picker_follows_its_composer_and_its_tab_and_closes_when_the_other_composer_is_used() {
    let rules = json!([
        coord("build", "Started **Build it**.", json!([{"type": "start_thread", "title": "Build it", "prompt": "turn one", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "turn one"}, "script": [{"report": {"status": "done", "summary": "Did turn one"}}]},
        {"when": {"role": "thread", "contains": "sk-"}, "script": [{"report": {"status": "done", "summary": "Did the skill"}}]},
    ]);
    let f = Fake::new("slash-thread", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Please build it");
    pump_until(&mut rt, 20.0, "the thread finished its turn", |rt| rt.state.thread("t-0001").is_some_and(|t| !matches!(t.state.kind(), StateKind::Working | StateKind::Queued)));
    let names = pin_skills(&mut rt);
    click(&mut rt, "thread-card:t-0001");
    pump_until(&mut rt, 5.0, "the thread composer", |rt| has(rt, "thread-composer-input"));

    click(&mut rt, "thread-composer-input");
    type_text(&mut rt, "/");
    assert!(has(&rt, "slash") && rt.state.slash.open == Some((Target::Thread, 0)));
    assert_eq!(item_keys(&rt)[0], "slash-item:better");
    key(&mut rt, Key::Down); key(&mut rt, Key::Down);
    assert_eq!(sel(&rt), Some(2));
    key(&mut rt, Key::Tab);
    assert_eq!(rt.state.thread_draft.text, format!("/{} ", names[1]));
    assert!(rt.state.draft.text.is_empty() && !has(&rt, "slash"));

    type_text(&mut rt, "and then /sk-1");
    assert_eq!(rt.state.slash.open.map(|(t, _)| t), Some(Target::Thread));
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.thread_draft.text, format!("/{} and then /sk-10 ", names[1]));

    clear_draft(&mut rt);
    click(&mut rt, "thread-composer-input");
    type_text(&mut rt, "/");
    assert!(has(&rt, "slash"));
    rt.update(|s, _| s.checkpoints = Some("t-0001".into()));
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "slash"));
    rt.update(|s, _| s.checkpoints = None);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "slash"));

    click(&mut rt, "thread-back");
    pump_until(&mut rt, 5.0, "the coordinator composer", |rt| has(rt, "composer-input"));
    click(&mut rt, "composer-input");
    type_text(&mut rt, "/");
    assert_eq!(rt.state.slash.open, Some((Target::Coordinator, 0)));
    assert!(has(&rt, "slash"));

    rt.update(|s, _| s.open_thread("t-0001"));
    assert_eq!(rt.state.slash.open, None);
    clear_draft(&mut rt);

    assert_thread_slash_guards_and_send(&mut rt, &f);
    loom_app::bridge::shutdown(&mut rt.state);
}

/// Let rows that left the list finish leaving, so only the shown rows are counted.
fn settle(rt: &mut Runtime<UiState>) {
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

fn mention_keys(rt: &Runtime<UiState>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with("mention-item:")).collect()
}

#[cfg(test)]
fn el(rt: &Runtime<UiState>, key: &str) -> rune::ElementInfo {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("no element {key}"))
}

#[cfg(test)]
/// Press the text link whose id is `id` (a mention is `loom-thread:<tid>`).
fn press_link(rt: &mut Runtime<UiState>, id: &str) {
    let (x, y) = rt.find(id).unwrap_or_else(|| panic!("no link {id}"));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
}

#[cfg(test)]
fn assert_mention_send_and_thread_picker(rt: &mut Runtime<UiState>) {
    clear_draft(rt); click(rt, "composer-input"); type_text(rt, "me@t");
    assert!(!has(rt, "mention"));
    clear_draft(rt); click(rt, "composer-input"); type_text(rt, "ask @");
    assert!(has(rt, "mention"));
    key(rt, Key::Escape);
    assert!(!has(rt, "mention") && rt.state.mention.dismissed.is_some());
    type_text(rt, "bu");
    assert!(!has(rt, "mention"));
    type_text(rt, " @");
    assert!(has(rt, "mention"));
    click(rt, "mention-item:t-0001");
    assert_eq!(rt.state.draft.text, "ask @bu Build it ");
    assert_eq!(mention::wire(&rt.state.draft), "ask @bu @t-0001 ");
    assert!(!has(rt, "mention"));

    clear_draft(rt);
    click(rt, "composer-input");
    type_text(rt, "see @queue");
    key(rt, Key::Enter);
    type_text(rt, "now");
    key(rt, Key::Enter);
    pump_until(rt, 10.0, "the sent chip", |rt| rt.state.view().is_some_and(|v| v.conv.iter().any(|e| matches!(e.body, loom_core::model::ConvBody::User { .. }) && e.text() == "see @t-0002 now")));
    pump_until(rt, 10.0, "the sent mention", |rt| rt.find("loom-thread:t-0002").is_some());
    let user = rt.state.view().expect("project view").conv.iter().rev().find(|e| matches!(e.body, loom_core::model::ConvBody::User { .. })).expect("user entry").n;
    let bubble = text_under(rt, &format!("entry:{user}"));
    assert!(bubble.starts_with("see Research the queue now") && !bubble.contains("t-0002"), "{bubble}");

    clear_draft(rt);
    send_message(rt, "see @t-0002 now");
    pump_until(rt, 10.0, "the sent mention", |rt| rt.find("loom-thread:t-0002").is_some());
    assert!(rt.find("loom-thread:t-9999").is_none());
    press_link(rt, "loom-thread:t-0002");
    assert_eq!(rt.state.open_thread.as_deref(), Some("t-0002"));

    pump_until(rt, 5.0, "the thread composer", |rt| has(rt, "thread-composer-input"));
    click(rt, "thread-composer-input");
    type_text(rt, "@build");
    settle(rt);
    assert_eq!(rt.state.mention.open, Some((Target::Thread, 0)));
    assert_eq!(mention_keys(rt), ["mention-item:t-0001"]);
    key(rt, Key::Enter);
    assert_eq!(rt.state.thread_draft.text, "Build it ");
    assert_eq!(mention::wire(&rt.state.thread_draft), "@t-0001 ");
    assert!(rt.state.draft.text.is_empty());
}

#[test]
fn the_mention_picker_filters_moves_picks_dismisses_and_sent_mentions_open_their_thread() {
    let rules = json!([
        coord("two threads", "Started both.", json!([
            {"type": "start_thread", "title": "Build it", "prompt": "turn one", "repo": "demo", "kind": "code"},
            {"type": "start_thread", "title": "Research the queue", "prompt": "turn two", "repo": "demo", "kind": "research"},
        ])),
        coord("see @", "Noted.", json!([])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "turn"}, "script": [{"report": {"status": "done", "summary": "Did it"}}]},
    ]);
    let f = Fake::new("mention", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Start two threads please");
    pump_until(&mut rt, 20.0, "both threads", |rt| rt.state.thread("t-0001").is_some() && rt.state.thread("t-0002").is_some());
    assert!(!has(&rt, "mention"));

    click(&mut rt, "composer-input");
    type_text(&mut rt, "@");
    assert!(has(&rt, "mention") && has(&rt, "mention-list") && rt.state.mention.open == Some((Target::Coordinator, 0)));
    let mut keys = mention_keys(&rt);
    keys.sort();
    assert_eq!(keys, ["mention-item:t-0001", "mention-item:t-0002"]);
    assert!(has(&rt, "mention-state:t-0001") && text_under(&rt, "mention-title:t-0001") == "Build it");
    assert!(!text_under(&rt, "mention-item:t-0001").contains("t-0001") && !has(&rt, "mention-id:t-0001"));
    assert_eq!(el(&rt, "mention-title:t-0001").help.as_deref(), Some("Build it · t-0001"));
    assert!(text_under(&rt, "mention-count").contains("2 threads"));

    type_text(&mut rt, "queue");
    settle(&mut rt);
    assert_eq!(mention_keys(&rt), ["mention-item:t-0002"]);
    clear_draft(&mut rt);
    click(&mut rt, "composer-input");
    type_text(&mut rt, "Compare @t-000");
    settle(&mut rt);
    assert_eq!(mention_keys(&rt).len(), 2);
    assert_eq!(text_under(&rt, "mention-id:t-0001"), "t-0001");
    let second = mention_keys(&rt)[1].trim_start_matches("mention-item:").to_owned();
    let second_title = rt.state.thread(&second).unwrap().title.clone();
    key(&mut rt, Key::Up);
    assert_eq!(rt.state.mention.open, Some((Target::Coordinator, 1)));
    key(&mut rt, Key::Down); key(&mut rt, Key::Down); key(&mut rt, Key::Enter);
    assert_eq!(rt.state.draft.text, format!("Compare {second_title} "));
    assert_eq!(rt.state.draft.pills().map(|(_, id)| id.to_owned()).collect::<Vec<_>>(), [format!("loom-thread:{second}")]);
    assert_eq!(mention::wire(&rt.state.draft), format!("Compare @{second} "));
    assert!(!has(&rt, "mention"));

    type_text(&mut rt, "and @1");
    key(&mut rt, Key::Tab);
    assert_eq!(rt.state.draft.text, format!("Compare {second_title} and Build it "));
    assert_eq!(mention::wire(&rt.state.draft), format!("Compare @{second} and @t-0001 "));

    assert_mention_send_and_thread_picker(&mut rt);
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn coordinator_prose_thread_links_render_live_state_chips_and_tooltips() {
    let rules = json!([
        coord("start", "Started both.", json!([
            {"type": "start_thread", "title": "Build UI", "prompt": "job one", "repo": "demo", "kind": "code"},
            {"type": "start_thread", "title": "Fix API", "prompt": "job two", "repo": "demo", "kind": "code"}
        ])),
        coord("status", "Look at @t-0001 and [Fix API](loom-thread:t-0002); ignore @t-9999.", json!([])),
        quiet_reports(),
        {"when": {"role": "thread"}, "script": [{"report": {"status": "done", "summary": "Done"}}]},
    ]);
    let f = Fake::new("live-thread-links", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "start");
    pump_until(&mut rt, 15.0, "both threads exist", |rt| rt.state.thread("t-0001").is_some() && rt.state.thread("t-0002").is_some());

    send_message(&mut rt, "status");
    pump_until(&mut rt, 10.0, "live thread links in coordinator reply", |rt| {
        rt.find("loom-thread:t-0001").is_some() && rt.find("loom-thread:t-0002").is_some()
    });
    assert!(rt.find("loom-thread:t-9999").is_none(), "unknown @t-9999 stays plain text");

    // Check the ACTUAL drawn link tooltip in the element tree, and verify it tracks live state changes.
    let drawn_help = |rt: &Runtime<UiState>, url: &str| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(url)).and_then(|e| e.help)
    };
    let h1 = drawn_help(&rt, "loom-thread:t-0001").expect("t-0001 link has drawn tooltip");
    assert!(h1.starts_with("Open · Build UI · ") && h1.ends_with(" · t-0001"), "{h1}");
    // The hub puts its own state back with each update to this thread, so set it again until it draws.
    pump_until(&mut rt, 5.0, "the tooltip follows the state", |rt| {
        if drawn_help(rt, "loom-thread:t-0001").as_deref() == Some("Open · Build UI · Waiting on you · t-0001") {
            return true;
        }
        rt.update(|s, _| {
            if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
                t.state = loom_core::model::ThreadState::from(loom_core::model::StateKind::WaitingOnYou);
            }
        });
        false
    });
    // The link's drawn rect sits on a single line (height <= one line height).
    let link_rect = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("loom-thread:t-0001")).unwrap().rect;
    assert!(link_rect[3] <= 26.0, "thread link stays on one line: {link_rect:?}");

    // Clicking the live link opens its thread.
    press_link(&mut rt, "loom-thread:t-0002");
    assert_eq!(rt.state.open_thread.as_deref(), Some("t-0002"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn f19_pickers_cap_slash_descriptions_use_option_roles_and_unify_footer_hints() {
    let f = Fake::new("picker-ax-polish", json!([
        coord("start", "Started.", json!([{"type": "start_thread", "title": "Fix API", "prompt": "job", "repo": "demo", "kind": "code"}])),
        quiet_reports(),
        {"when": {"role": "thread"}, "script": [{"report": {"status": "done", "summary": "Done"}}]},
    ]));
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    let long_desc = format!("{} end-marker-not-shown.", "Long skill description sentence explaining many edge cases. ".repeat(15));
    assert!(long_desc.len() > 800);
    rt.update(move |s, _| {
        s.slash.catalog = Catalog::pinned(vec![Skill { name: "giant-skill".into(), description: long_desc, providers: vec!["pi"] }]);
    });
    rt.frame(1.0 / 60.0);

    click(&mut rt, "composer-input");
    type_text(&mut rt, "/giant");
    settle(&mut rt);
    let row = el(&rt, "slash-item:giant-skill");
    assert_eq!(row.role, "option");
    let desc_text = text_under(&rt, "slash-item:giant-skill");
    assert!(desc_text.chars().count() <= 190 && desc_text.contains('\u{2026}'), "800-char skill description must be capped: len={}", desc_text.chars().count());
    assert!(text_under(&rt, "slash").contains("↑↓ move · ↩ pick · Esc close"), "slash footer hint unified");
    for e in rt.elements() {
        if let Some(h) = &e.help
            && h.contains("Long skill description")
        {
            assert!(h.chars().count() <= 170, "slash tooltip must not be an 800-char wall: len={}", h.chars().count());
        }
    }

    // Mention picker also uses option role and unified footer hint.
    clear_draft(&mut rt);
    send_message(&mut rt, "start");
    pump_until(&mut rt, 15.0, "thread created", |rt| rt.state.thread("t-0001").is_some());
    click(&mut rt, "composer-input");
    type_text(&mut rt, "@");
    settle(&mut rt);
    assert_eq!(el(&rt, "mention-item:t-0001").role, "option");
    assert!(text_under(&rt, "mention").contains("↑↓ move · ↩ pick · Esc close"), "mention footer hint unified");
    loom_app::bridge::shutdown(&mut rt.state);
}

