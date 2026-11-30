//! Phase 3 lane C driven flows (Q3 session import): the real app, headless, with a real hub, the
//! fake CLI, and fixture session stores in the CLIs' real formats.

mod common;
use common::*;
use loom_app::state::UiState;
use loom_fakeagent::native;
use rune::Runtime;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const CLAUDE_ID: &str = "c1a0de00-0000-4000-8000-0000000000c1";
const GONE_ID: &str = "c1a0de00-0000-4000-8000-0000000000c3";
const PI_ID: &str = "01a22a48-0000-7000-8000-0000000000p1";
const T: i64 = 1_800_000_000;

struct Stores {
    claude: PathBuf,
    pi: PathBuf,
}

/// The app with claude and pi (both the fake CLI), reading and writing the test's own stores.
fn boot_with_stores(f: &Fake) -> (Runtime<UiState>, Stores) {
    let stores = Stores { claude: f.root.join("claude-config"), pi: f.root.join("pi-agent") };
    let (sc, lg) = (f.scenario.to_string_lossy().into_owned(), f.log.to_string_lossy().into_owned());
    let (cr, pr) = (stores.claude.to_string_lossy().into_owned(), stores.pi.to_string_lossy().into_owned());
    let claude: Arc<dyn loom_engine::Provider> = Arc::new(loom_engine::testing::WithEnv::new(Arc::new(loom_engine::claude::Claude::at(loom_fakeagent::bin_path()).with_store(&stores.claude)), &[("FAKEAGENT_SCENARIO", &sc), ("FAKEAGENT_LOG", &lg), ("CLAUDE_CONFIG_DIR", &cr)]));
    let pi: Arc<dyn loom_engine::Provider> = Arc::new(loom_engine::testing::WithEnv::new(Arc::new(loom_engine::pi::Pi::at(loom_fakeagent::bin_path()).with_store(&stores.pi)), &[("FAKEAGENT_SCENARIO", &sc), ("FAKEAGENT_LOG", &lg), ("PI_CODING_AGENT_DIR", &pr)]));
    (boot(f.home.clone(), vec![claude, pi]), stores)
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn age(p: &Path, secs: u64) {
    std::fs::OpenOptions::new().append(true).open(p).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(secs)).unwrap();
}

/// Sessions "the user made earlier": claude in the repository (newest), pi in a subfolder,
/// claude in a folder that no longer exists (oldest).
fn seed(f: &Fake, st: &Stores) -> (PathBuf, PathBuf, PathBuf) {
    std::fs::create_dir_all(f.repo.join("docs")).unwrap();
    let a = native::write_claude_session(&st.claude, &s(&f.repo), CLAUDE_ID, &[("Fix the flaky checkout test", "Pinned the clock; it was midnight UTC."), ("Keep it behind a flag", "Done: roundingV2, default off.")], T, 0.2);
    let b = native::write_pi_session(&st.pi, &s(&f.repo.join("docs")), PI_ID, &[("Draft the release notes", "Drafted in docs/RELEASE.md.")], T, 0.001);
    let c = native::write_claude_session(&st.claude, &s(&f.repo.join("old-tool")), GONE_ID, &[("Write the migration tool", "Started tools/migrate.")], T, 0.1);
    age(&a, 300);
    age(&b, 3 * 3600);
    age(&c, 2 * 86_400);
    (a, b, c)
}

fn open_imports(rt: &mut Runtime<UiState>) {
    if !rt.state.inspector.is_open() {
        click(rt, "overview-toggle");
    }
    pump_until(rt, 5.0, "the Import session button", |rt| has(rt, "overview-import"));
    click(rt, "overview-import");
    pump_until(rt, 10.0, "the import rows", |rt| has(rt, &format!("import-row:{CLAUDE_ID}")));
}

fn row_key(id: &str) -> String {
    format!("import-row:{id}")
}

#[test]
fn the_import_list_opens_from_the_overview_with_its_rows_in_words() {
    let f = Fake::new("q3-ui-list", json!([quiet_reports()]));
    let (mut rt, st) = boot_with_stores(&f);
    seed(&f, &st);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    open_imports(&mut rt);
    // Newest first.
    let order: Vec<String> = rt.elements().into_iter().filter_map(|e| e.key).filter(|k| k.starts_with("import-row:") && k.matches(':').count() == 1).collect();
    assert_eq!(order, [row_key(CLAUDE_ID), row_key(PI_ID), row_key(GONE_ID)]);
    let claude = text_under(&rt, &row_key(CLAUDE_ID));
    // R2: the directory reads relative to the project root; the project folder itself is its
    // folder's name, and the absolute path is not on screen.
    let folder = f.repo.file_name().unwrap().to_string_lossy().into_owned();
    assert!(claude.contains("Fix the flaky checkout test") && claude.contains("active 5m ago") && claude.contains(&folder) && !claude.contains(&s(&f.repo)) && claude.contains("claude") && claude.contains("Resumes the claude session"), "{claude}");
    assert!(!claude.contains("differs from the project folder"), "the project folder itself: {claude}");
    let pi = text_under(&rt, &row_key(PI_ID));
    assert!(pi.contains("Draft the release notes") && pi.contains("pi") && pi.contains("Resumes the pi session") && pi.contains("differs from the project folder (subfolder)") && pi.contains("active 3h ago"), "{pi}");
    let gone = text_under(&rt, &row_key(GONE_ID));
    assert!(gone.contains("Read-only: its folder no longer exists") && gone.contains("Import read-only") && gone.contains("differs from the project folder"), "{gone}");
    assert!(text_under(&rt, "import-note").contains("sends nothing"));
    // Each row reads as one sentence to VoiceOver.
    let label = rt.elements().into_iter().find(|e| e.key.as_deref() == Some(&*row_key(PI_ID))).and_then(|e| e.label).unwrap_or_default();
    assert!(label.contains("Draft the release notes") && label.contains("pi") && label.contains("differs from the project folder"), "{label}");
    click(&mut rt, "import-close");
    pump_until(&mut rt, 5.0, "closed", |rt| !has(rt, "import-list"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn importing_shows_the_transcript_and_a_turn_resumes_the_session() {
    let f = Fake::new("q3-ui-import", json!([quiet_reports()]));
    let (mut rt, st) = boot_with_stores(&f);
    let (a, _, _) = seed(&f, &st);
    let before = std::fs::read_to_string(&a).unwrap().lines().count();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    open_imports(&mut rt);
    click(&mut rt, &format!("{}:import", row_key(CLAUDE_ID)));
    // The thread opens with its imported transcript and says where it works.
    pump_until(&mut rt, 10.0, "the imported thread", |rt| has(rt, "thread-imported") && !has(rt, "import-list"));
    pump_until(&mut rt, 10.0, "the transcript from the record", |rt| {
        let screen = screen_text(rt);
        screen.contains("Keep it behind a flag") && screen.contains("Done: roundingV2, default off.") && screen.contains("Pinned the clock; it was midnight UTC.")
    });
    let note = text_under(&rt, "thread-imported");
    assert!(note.contains("resumed in place") && note.contains("the project folder") && note.contains("chat only") && note.contains("never creates, removes or cleans"), "{note}");
    let tid = rt.state.open_thread.clone().unwrap();
    assert!(loom_fakeagent::invocations(&f.log).is_empty(), "importing sent nothing");
    // A turn from the thread composer resumes that same session.
    click(&mut rt, "thread-composer-input");
    type_text(&mut rt, "What did we decide about the flag?");
    enter(&mut rt);
    pump_until(&mut rt, 20.0, "the turn", |rt| rt.state.thread(&tid).is_some_and(|t| t.turns == 1 && t.state != loom_core::model::ThreadState::Working));
    let calls = loom_fakeagent::invocations(&f.log);
    let argv: Vec<String> = calls[0]["argv"].as_array().unwrap().iter().filter_map(|x| x.as_str().map(str::to_owned)).collect();
    assert!(argv.windows(2).any(|w| w[0] == "--resume" && w[1] == CLAUDE_ID), "{argv:?}");
    assert!(std::fs::read_to_string(&a).unwrap().lines().count() > before, "the CLI's record grew");
    pump_until(&mut rt, 5.0, "the reply", |rt| screen_text(rt).contains("ack: What did we decide"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn a_read_only_import_has_a_disabled_composer_and_continues_as_a_new_thread() {
    let summary = json!({"goal": "Write the migration tool", "decisions": [], "state": "Started tools/migrate", "open_questions": []});
    let f = Fake::new("q3-ui-readonly", json!([quiet_reports(), {"when": {"role": "handoff"}, "envelope": summary}]));
    let (mut rt, st) = boot_with_stores(&f);
    seed(&f, &st);
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    open_imports(&mut rt);
    click(&mut rt, &format!("{}:import", row_key(GONE_ID)));
    pump_until(&mut rt, 10.0, "the read-only thread", |rt| has(rt, "thread-readonly"));
    let banner = text_under(&rt, "thread-readonly");
    assert!(banner.contains("Read-only import") && banner.contains("its folder no longer exists") && banner.contains("cannot be sent messages"), "{banner}");
    pump_until(&mut rt, 10.0, "the transcript", |rt| text_under(rt, "item:1").contains("Write the migration tool") && has(rt, "item:2"));
    let tid = rt.state.open_thread.clone().unwrap();
    // The composer is there but disabled: typing goes nowhere and nothing is sent.
    click(&mut rt, "thread-composer-input");
    type_text(&mut rt, "hello?");
    assert!(rt.state.thread_draft.text.is_empty(), "a disabled composer takes no text");
    assert!(!has(&rt, "thread-composer-send"));
    // Continue as new thread.
    click(&mut rt, "thread-continue-import");
    pump_until(&mut rt, 30.0, "the new thread's first turn", |rt| rt.state.view().is_some_and(|v| v.threads.iter().any(|t| t.id != tid && t.turns == 1)));
    let new = rt.state.view().unwrap().threads.iter().find(|t| t.id != tid).cloned().unwrap();
    assert!(new.title.ends_with("(continued)") && new.imported.is_none());
    // R3.11 (re-pointed): the same two-line shape as a handoff card, with its own wording.
    pump_until(&mut rt, 10.0, "the event on the import", |rt| screen_text(rt).contains("Continued as a new thread") && screen_text(rt).contains(&format!("to claude, as {}", new.id)));
    loom_app::bridge::shutdown(&mut rt.state);
}
