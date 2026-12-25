//! Loom Dev › Rebuild & Relaunch: only a dev bundle draws it, a compile error shows in a toast
//! without quitting, busy threads ask first, a good build stages and starts the relauncher, and
//! the checkout first takes newer remote commits but never loses local work.
//! `scripts/dev.sh` is a fake in a temp checkout: nothing builds, bundles, quits or launches.

mod common;
use common::*;
use loom_app::devbuild::{Dev, DevInfo, Phase};
use loom_app::state::{Confirm, UiState};
use rune::{App, Env, Key, KeyEvent, Mods, Runtime};
use std::path::Path;

#[cfg(test)]
fn boot_with(dev: Option<Dev>, scene: Option<&'static str>) -> Runtime<UiState> {
    let mut slot = Some(dev);
    let mut rt = App::new(loom_app::spec())
        .chrome(loom_app::chrome())
        .init(move || {
            let mut s = UiState::blank();
            match scene {
                Some(name) => (loom_app::scenes::SCENES.iter().find(|(n, _)| *n == name).expect("named scene").1)(&mut s),
                None => {
                    s.harness.fixture = true;
                    s.startup.probed = true;
                }
            }
            s.dev = slot.take().flatten();
            s
        })
        .headless_runtime(loom_app::SIZE, Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn rebuild_chord(rt: &mut Runtime<UiState>) {
    rt.key(KeyEvent { key: Key::Command('r'), mods: Mods { cmd: true, shift: true, ..Mods::default() } });
    rt.frame(1.0 / 60.0);
}

/// The text of the toast that says `needle`.
fn toast_with(rt: &Runtime<UiState>, needle: &str) -> Option<String> {
    rt.state.toasts.iter().map(|t| t.text.clone()).find(|t| t.contains(needle))
}

/// Every toast's text, one per line.
fn said(rt: &Runtime<UiState>) -> String {
    rt.state.toasts.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
/// A checkout whose `scripts/dev.sh` logs each call to `calls` and fails `--stage` while `fail`
/// exists.
fn fake_repo(tag: &str) -> std::path::PathBuf {
    let repo = temp_dir(tag);
    std::fs::create_dir_all(repo.join("scripts")).expect("create fake scripts dir");
    let script = r#"#!/bin/bash
cd "$(dirname "$0")/.."
echo "$*" >> calls
case "$1" in
  --stage)
    echo "   Compiling loom-app v0.1.0"
    if [ -f fail ]; then
      echo "error[E0425]: cannot find value \`widht\` in this scope" >&2
      echo "   --> crates/loom-app/src/view/sidebar.rs:212:31" >&2
      echo "error: could not compile \`loom-app\` (lib) due to 1 previous error" >&2
      exit 101
    fi
    echo "dev.sh: staged Loom Dev.app." ;;
esac
exit 0
"#;
    std::fs::write(repo.join("scripts/dev.sh"), script).expect("write fake dev.sh");
    repo
}

fn calls(repo: &Path) -> String {
    std::fs::read_to_string(repo.join("calls")).unwrap_or_default()
}

fn dev_for(repo: &Path) -> Dev {
    let mut dev = Dev::new(DevInfo { repo: repo.to_path_buf(), target: None, path: None });
    // The relauncher would wait for this pid; the fake never waits.
    dev.pid = 1;
    dev
}

#[test]
fn the_installed_loom_never_shows_rebuild() {
    let mut rt = boot_with(None, Some("welcome-threads"));
    assert!(!has(&rt, "dev-rebuild"), "no toolbar button");
    assert!(loom_app::devbuild::menu_items(None).is_empty(), "no menu item");
    rebuild_chord(&mut rt);
    assert!(rt.state.confirm.is_none() && !has(&rt, "dev-build"), "the chord does nothing");
}

#[test]
fn a_compile_error_shows_in_a_toast_and_a_good_build_relaunches() {
    let repo = fake_repo("devbuild");
    std::fs::write(repo.join("fail"), "").unwrap();
    let mut rt = boot_with(Some(dev_for(&repo)), None);
    assert!(has(&rt, "dev-rebuild"), "a dev bundle draws the toolbar button");

    click(&mut rt, "dev-rebuild");
    assert!(toast_with(&rt, "Building Loom Dev…").is_some() || toast_with(&rt, "Checking for newer commits…").is_some(), "a toast at once");
    pump_until(&mut rt, 15.0, "the build error", |rt| toast_with(rt, "Build failed").is_some());
    let toast = rt.state.toasts.iter().find(|t| t.text.starts_with("Build failed")).expect("Build failed toast");
    let log = toast.text.strip_prefix("Build failed\n").expect("the excerpt follows the title");
    assert!(log.starts_with("error[E0425]") && !log.contains("Compiling"), "the headline starts at the error: {log}");
    assert!(toast.error_loc.as_deref().is_some_and(|l| l.contains("sidebar.rs:212:31")), "middle-truncated file:line location: {:?}", toast.error_loc);
    assert!(toast.copy_error.as_deref().is_some_and(|e| e.contains("error[E0425]") && e.contains("sidebar.rs:212:31")), "full error stored for Copy error");
    assert!(has(&rt, "toast-copy-error"), "Copy error recovery button mounts");
    assert!(has(&rt, "toast-loc"), "middle-truncated file:line renders");
    assert_eq!(rt.state.toasts.len(), 1, "the progress toast became the error toast");
    assert_eq!(rt.state.dev.as_ref().unwrap().phase, Phase::Idle, "Loom Dev keeps running");
    assert_eq!(calls(&repo).trim(), "--stage", "build and stage are one call");

    // Fix the error and rebuild with the chord.
    std::fs::remove_file(repo.join("fail")).unwrap();
    rebuild_chord(&mut rt);
    pump_until(&mut rt, 15.0, "the relaunch", |rt| rt.state.dev.as_ref().is_some_and(|d| d.phase == Phase::Relaunching));
    pump_until(&mut rt, 10.0, "the relauncher's call", |_| calls(&repo).contains("--relaunch=1"));
    assert_eq!(calls(&repo).lines().collect::<Vec<_>>(), ["--stage", "--stage", "--relaunch=1"]);
    assert!(toast_with(&rt, "Relaunching Loom Dev…").is_some());
}

#[test]
fn busy_threads_ask_before_anything_builds() {
    let repo = fake_repo("devbuild-busy");
    let mut rt = boot_with(Some(dev_for(&repo)), Some("welcome-threads"));
    let busy = loom_app::devbuild::busy_threads(&rt.state);
    assert!(busy > 0, "the scene has a thread mid-turn");
    rebuild_chord(&mut rt);
    pump_until(&mut rt, 5.0, "the dialog", |rt| has(rt, "confirm-dev-relaunch"));
    assert_eq!(rt.state.confirm, Some(Confirm::DevRelaunch { busy }));
    assert!(text_under(&rt, "confirm-dev-body").contains("mid-turn"));
    assert_eq!(rt.state.dev.as_ref().unwrap().phase, Phase::Idle, "nothing runs before the answer");

    click(&mut rt, "confirm-cancel");
    pump_until(&mut rt, 5.0, "the dialog to close", |rt| !has(rt, "confirm-dev-relaunch"));
    assert!(calls(&repo).is_empty());

    // Accepting builds, stages and relaunches without asking again.
    rebuild_chord(&mut rt);
    pump_until(&mut rt, 5.0, "the dialog", |rt| has(rt, "confirm-dev-relaunch"));
    click(&mut rt, "confirm-dev-relaunch");
    pump_until(&mut rt, 15.0, "the relaunch", |rt| rt.state.dev.as_ref().is_some_and(|d| d.phase == Phase::Relaunching));
    assert!(rt.state.confirm.is_none());
}

#[cfg(test)]
/// git with no user or system config, so test commits never open a signing prompt.
fn git(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run git command");
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

#[cfg(test)]
/// [`fake_repo`] as a clone of a bare `origin`, plus a second clone that pushes `commits` new
/// commits to origin (a pull request merged on GitHub). Returns the checkout and the other clone.
fn fake_clone(tag: &str, commits: usize) -> (std::path::PathBuf, std::path::PathBuf) {
    let seed = fake_repo(tag);
    let root = temp_dir(&format!("{tag}-root"));
    git(&root, &["init", "-q", "--bare", "origin.git"]);
    let origin = root.join("origin.git");
    let origin_str = origin.to_str().expect("UTF-8 bare origin path");
    git(&seed, &["init", "-q"]);
    git(&seed, &["add", "scripts"]);
    git(&seed, &["commit", "-q", "-m", "seed"]);
    git(&seed, &["push", "-q", origin_str, "main"]);
    git(&root, &["clone", "-q", origin_str, "repo"]);
    git(&root, &["clone", "-q", origin_str, "other"]);
    let other = root.join("other");
    for i in 0..commits {
        std::fs::write(other.join(format!("merged-{i}")), "x").expect("write merged commit file");
        git(&other, &["add", "."]);
        git(&other, &["commit", "-q", "-m", "merged on GitHub"]);
    }
    git(&other, &["push", "-q", "origin", "main"]);
    (root.join("repo"), other)
}

fn relaunched(rt: &mut Runtime<UiState>) {
    click(rt, "dev-rebuild");
    pump_until(rt, 20.0, "the relaunch", |rt| rt.state.dev.as_ref().is_some_and(|d| d.phase == Phase::Relaunching));
}

#[test]
fn newer_remote_commits_are_pulled_before_the_build() {
    let (repo, other) = fake_clone("devbuild-pull", 2);
    let mut rt = boot_with(Some(dev_for(&repo)), None);
    relaunched(&mut rt);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), git(&other, &["rev-parse", "HEAD"]), "fast-forwarded to origin/main");
    assert!(said(&rt).ends_with("· Pulled 2 commits from origin/main."), "{}", said(&rt));
    pump_until(&mut rt, 10.0, "the relauncher's call", |_| calls(&repo).contains("--relaunch=1"));
    assert_eq!(calls(&repo).lines().collect::<Vec<_>>(), ["--stage", "--relaunch=1"]);
}

#[cfg(test)]
fn sync_blocked(rt: &mut Runtime<UiState>) {
    click(rt, "dev-rebuild");
    pump_until(rt, 20.0, "the sync-blocked dialog", |rt| has(rt, "confirm-dev-build-local"));
    assert_eq!(rt.state.confirm, Some(Confirm::DevSyncBlocked));
    assert_eq!(rt.state.dev.as_ref().expect("dev state").phase, Phase::SyncBlocked);
}

#[test]
fn local_work_is_kept_and_said() {
    // Uncommitted changes: stops before building, names the dirty file, and lets the user cancel
    // or explicitly build local.
    let (repo, other) = fake_clone("devbuild-dirty", 1);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    std::fs::write(repo.join("scripts/dev.sh"), std::fs::read_to_string(repo.join("scripts/dev.sh")).unwrap() + "# my edit\n").unwrap();
    let mut rt = boot_with(Some(dev_for(&repo)), None);
    sync_blocked(&mut rt);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    assert!(calls(&repo).is_empty(), "nothing builds while sync is blocked");
    let body = text_under(&rt, "confirm-dev-sync-body");
    assert!(body.contains("scripts/dev.sh") && body.contains("1 commit ahead"), "{body}");

    // Cancel leaves Loom Dev idle and builds nothing.
    click(&mut rt, "confirm-cancel");
    pump_until(&mut rt, 5.0, "the dialog to close", |rt| !has(rt, "confirm-dev-build-local"));
    assert_eq!(rt.state.dev.as_ref().unwrap().phase, Phase::Idle);
    assert!(calls(&repo).is_empty());

    // Choosing "Build local" builds the dirty checkout as-is and relaunches.
    sync_blocked(&mut rt);
    click(&mut rt, "confirm-dev-build-local");
    pump_until(&mut rt, 20.0, "the relaunch", |rt| rt.state.dev.as_ref().is_some_and(|d| d.phase == Phase::Relaunching));
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    assert!(std::fs::read_to_string(repo.join("scripts/dev.sh")).unwrap().ends_with("# my edit\n"));
    assert!(said(&rt).ends_with("· Kept local main: 1 file uncommitted (scripts/dev.sh). origin/main is 1 commit ahead."), "{}", said(&rt));

    // A local commit as well as the remote one: diverged, so it stops and explains why.
    git(&repo, &["commit", "-q", "-am", "my local commit"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let mut rt = boot_with(Some(dev_for(&repo)), None);
    sync_blocked(&mut rt);
    let body = text_under(&rt, "confirm-dev-sync-body");
    assert!(body.contains("diverged from origin/main (1 local, 1 remote)"), "{body}");
    click(&mut rt, "confirm-dev-build-local");
    pump_until(&mut rt, 20.0, "the relaunch", |rt| rt.state.dev.as_ref().is_some_and(|d| d.phase == Phase::Relaunching));
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    assert!(said(&rt).ends_with("· Kept local main: it has diverged from origin/main (1 local, 1 remote)."), "{}", said(&rt));

    // Local only ahead: built in one click with no dialog.
    git(&other, &["reset", "-q", "--hard", "HEAD~1"]);
    git(&other, &["push", "-q", "--force", "origin", "main"]);
    let mut rt = boot_with(Some(dev_for(&repo)), None);
    relaunched(&mut rt);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    assert!(said(&rt).ends_with("· Building local main: 1 commit ahead of origin/main."), "{}", said(&rt));

    // Offline: stops and explains why, then "Build local" builds from local commits.
    std::fs::rename(repo.parent().unwrap().join("origin.git"), repo.parent().unwrap().join("gone.git")).unwrap();
    let mut rt = boot_with(Some(dev_for(&repo)), None);
    sync_blocked(&mut rt);
    let body = text_under(&rt, "confirm-dev-sync-body");
    assert!(body.contains("Could not fetch main from origin"), "{body}");
    click(&mut rt, "confirm-dev-build-local");
    pump_until(&mut rt, 20.0, "the relaunch", |rt| rt.state.dev.as_ref().is_some_and(|d| d.phase == Phase::Relaunching));
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    assert!(said(&rt).contains("· Kept local main: could not reach origin"), "{}", said(&rt));
    // The relauncher is detached: wait for its call rather than race it.
    pump_until(&mut rt, 10.0, "the relauncher's call", |_| calls(&repo).ends_with("--relaunch=1\n"));
}

#[test]
fn advanced_tot_card_active_thread_guard_lists_titles_and_dirty_tree_note() {
    use loom_app::state::{LoomTab, Screen};
    use loom_app::totbuild::{RepoProbe, RepoSource, TotAction, TotPhase};
    use loom_core::build_identity::{BuildChannel, BuildIdentity};

    let mut rt = boot_with(None, Some("welcome-threads"));
    rt.update(|s, _| {
        s.app_settings = Some(loom_core::hub::AppSettings {
            cfg: loom_core::model::Config::default(),
            home: "/tmp/loom-test-home".into(),
            worktree_root: "/tmp/loom-test-wt".into(),
            gh: Some(Ok("/opt/homebrew/bin/gh".into())),
        });
        s.screen = Screen::LoomSettings;
        s.loom_tab = LoomTab::Advanced;
        s.tot.identity = BuildIdentity {
            channel: BuildChannel::Release,
            has_channel_key: false,
            version: "0.10.0".into(),
            sha: None,
            branch: None,
            dirty: false,
            bundle_id: Some("dev.loom.app".into()),
        };
        s.tot.repo_probe = Some(RepoProbe {
            path: "/Users/you/Developer/loom".into(),
            source: RepoSource::DefaultDeveloper,
            valid: true,
            branch: Some("main".into()),
            sha: Some("3f8a9c1".into()),
            dirty_count: 2,
            ahead_of_tag: Some((4, "v0.10.0".into())),
            error: None,
        });
    });
    reveal(&mut rt, "loom-settings-tot-build");

    // Release state renders channel pill, dirty banner, and Build & Swap CTA.
    assert!(has(&rt, "loom-settings-tot-card"));
    assert!(text_under(&rt, "loom-settings-tot-channel-pill").contains("Official Release · 0.10.0"));
    assert!(has(&rt, "loom-settings-tot-dirty-banner"));
    assert!(has(&rt, "loom-settings-tot-build"));

    // Clicking Build & Swap opens the active-thread confirmation guard listing titles (never raw t-NNNN).
    let active = loom_app::totbuild::active_threads(&rt.state);
    assert!(!active.is_empty(), "welcome-threads scene should have active threads");
    click(&mut rt, "loom-settings-tot-build");
    assert_eq!(rt.state.confirm, Some(Confirm::TotSwap { kind: TotAction::BuildTot }));
    assert!(has(&rt, "confirm-tot-busy-banner"));
    assert!(has(&rt, "confirm-tot-active-threads"));
    assert!(has(&rt, "confirm-tot-dirty-note"));
    let list_text = text_under(&rt, "confirm-tot-active-threads");
    for t in &active {
        assert!(list_text.contains(&t.title), "expected thread title `{}` in `{list_text}`", t.title);
    }
    assert!(!list_text.contains("t-000"), "raw thread IDs must not appear in confirmation list: {list_text}");
    assert!(text_under(&rt, "confirm-tot-dirty-note").contains("2 uncommitted changes"));

    // Cancelling closes the guard and leaves state standing by.
    click(&mut rt, "confirm-cancel");
    assert!(rt.state.confirm.is_none());
    assert_eq!(rt.state.tot.phase, TotPhase::StandingBy);
}

#[cfg(test)]
fn setup_failing_tot_runtime(dir: &std::path::Path) -> (rune::Runtime<loom_app::state::UiState>, std::path::PathBuf) {
    use loom_app::state::{LoomTab, Screen};
    use loom_app::totbuild::{RepoProbe, RepoSource};

    let (repo, apps) = (dir.join("loom-repo"), dir.join("Apps"));
    std::fs::create_dir_all(repo.join("scripts")).expect("create scripts dir");
    std::fs::create_dir_all(apps.join("Loom.app/Contents")).expect("create app contents dir");
    std::fs::write(repo.join("Cargo.toml"), "[workspace]\nmembers = [\"crates/loom-app\", \"crates/loomctl\"]\n").expect("write Cargo.toml");
    std::fs::write(repo.join("scripts/bundle.sh"), "#!/bin/bash\n# dev.loom.app\necho 'error[E0425]: cannot find value `tot_repo_path`' >&2\nexit 1\n").expect("write bundle.sh");
    std::fs::write(apps.join("Loom.app/Contents/Info.plist"), "<plist><dict><key>CFBundleIdentifier</key><string>dev.loom.app</string><key>CFBundleShortVersionString</key><string>0.10.0</string></dict></plist>").expect("write Info.plist");
    std::fs::write(apps.join("Loom.app/Contents/marker.txt"), "release-untouched").expect("write marker.txt");

    let mut rt = boot_with(None, None);
    let (home, wt, app_path) = (dir.join("home"), dir.join("wt"), apps.join("Loom.app"));
    rt.update(move |s, _| {
        s.harness.fixture = false;
        s.app_settings = Some(loom_core::hub::AppSettings {
            cfg: loom_core::model::Config { tot_repo_path: Some(repo.to_string_lossy().into_owned()), ..Default::default() },
            home,
            worktree_root: wt,
            gh: Some(Ok("/opt/homebrew/bin/gh".into())),
        });
        s.screen = Screen::LoomSettings;
        s.loom_tab = LoomTab::Advanced;
        s.tot.app_path = app_path;
        s.tot.repo_probe = Some(RepoProbe {
            path: repo,
            source: RepoSource::Configured,
            valid: true,
            branch: Some("main".into()),
            sha: Some("3f8a9c1".into()),
            dirty_count: 0,
            ahead_of_tag: None,
            error: None,
        });
    });
    (rt, apps)
}

fn assert_tot_fixture_states(rt: &mut rune::Runtime<loom_app::state::UiState>, dir: &std::path::Path) {
    use loom_app::totbuild::{BackupInfo, TotPhase};
    use loom_core::build_identity::{BuildChannel, BuildIdentity};

    rt.update(|s, _| {
        s.harness.fixture = true;
        s.tot.phase = TotPhase::Building;
        s.tot.started = s.clock - 42.0;
        s.tot.pct = 62;
        s.tot.step = "Compiling loom-app (release)…".into();
        s.tot.log_lines = vec!["   Compiling loom-app v0.10.0".into()];
        s.tot.disclosures.log_open = false;
    });
    reveal(rt, "loom-settings-tot-log-toggle");
    assert!(has(rt, "loom-settings-tot-progress-bar"));
    assert!(text_under(rt, "loom-settings-tot-progress-elapsed").contains("42s"));
    assert!(!has(rt, "loom-settings-tot-log-well"), "build log starts collapsed");
    click(rt, "loom-settings-tot-log-toggle");
    assert!(has(rt, "loom-settings-tot-log-well"), "build log expands on toggle");
    reveal(rt, "loom-settings-tot-cancel");
    click(rt, "loom-settings-tot-cancel");
    assert_eq!(rt.state.tot.phase, TotPhase::StandingBy);

    let backup_path = dir.join("home/backups/Loom.app.prev");
    rt.update(move |s, _| {
        s.tot.identity = BuildIdentity { channel: BuildChannel::Tot, has_channel_key: true, version: "0.10.0".into(), sha: Some("3f8a9c1".into()), branch: Some("main".into()), dirty: false, bundle_id: Some("dev.loom.app".into()) };
        s.tot.backup = Some(BackupInfo {
            path: backup_path,
            identity: BuildIdentity { channel: BuildChannel::Release, has_channel_key: false, version: "0.10.0".into(), sha: None, branch: None, dirty: false, bundle_id: Some("dev.loom.app".into()) },
            size_bytes: Some(42 * 1024 * 1024),
        });
        s.tot.disclosures.backup_open = false;
    });
    reveal(rt, "loom-settings-tot-backup-toggle");
    assert!(text_under(rt, "loom-settings-tot-channel-pill").contains("Local ToT · 3f8a9c1"));
    assert!(has(rt, "loom-settings-tot-revert") && has(rt, "loom-settings-tot-rebuild"));
    assert!(!has(rt, "loom-settings-tot-backup-restore"), "backup restore starts collapsed");
    click(rt, "loom-settings-tot-backup-toggle");
    reveal(rt, "loom-settings-tot-backup-restore");
    assert!(has(rt, "loom-settings-tot-backup-restore"), "backup restore expands on toggle");

    rt.update(|s, _| {
        s.tot.phase = TotPhase::Reverting;
        s.tot.sha256_verified = true;
        s.tot.pct = 75;
        s.tot.step = "Verified SHA-256 · Mounting Loom-0.10.0.dmg…".into();
    });
    reveal(rt, "loom-settings-tot-progress-bar");
    assert!(text_under(rt, "loom-settings-tot-channel-pill").contains("SHA-256 verified"));
    assert!(has(rt, "loom-settings-tot-progress-bar"));
}

#[test]
fn advanced_tot_card_states_building_running_tot_reverting_and_failed_isolation() {
    use loom_app::totbuild::{TotAction, TotPhase};

    let dir = temp_dir("tot-ui-fail");
    let (mut rt, apps) = setup_failing_tot_runtime(&dir);
    reveal(&mut rt, "loom-settings-tot-build");

    // 1. Trigger failing Phase 1 build -> must transition to Failed without quitting or modifying Loom.app.
    click(&mut rt, "loom-settings-tot-build");
    click(&mut rt, "confirm-tot-swap");
    pump_until(&mut rt, 15.0, "tot build failure", |rt| {
        matches!(rt.state.tot.phase, TotPhase::Failed { kind: TotAction::BuildTot, .. })
    });
    reveal(&mut rt, "loom-settings-tot-error-well");
    assert!(has(&rt, "loom-settings-tot-error-well"));
    assert!(text_under(&rt, "loom-settings-tot-error-well").contains("error[E0425]"));
    assert!(has(&rt, "loom-settings-tot-copy-error") && has(&rt, "loom-settings-tot-open-terminal") && has(&rt, "loom-settings-tot-retry"));
    assert_eq!(std::fs::read_to_string(apps.join("Loom.app/Contents/marker.txt")).unwrap(), "release-untouched");

    assert_tot_fixture_states(&mut rt, &dir);
}

#[test]
fn refused_second_hub_shows_non_dismissible_blocking_dialog_with_quit() {
    let mut rt = boot_with(None, Some("welcome-threads"));
    rt.update(|s, _| {
        s.apply(loom_core::hub::UiEvent::HubLocked {
            home: "/Users/you/Library/Application Support/Loom".into(),
            holder_pid: Some(4242),
        });
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.hub.is_none(), "hub handle cleared when refused");
    assert!(loom_app::layers::has_blocking_modal(&rt.state));
    assert!(has(&rt, "confirm-hub-locked-body"));
    assert!(has(&rt, "confirm-hub-locked-quit"));
    assert!(text_under(&rt, "confirm-hub-locked-body").contains("pid 4242"));

    // Escape must NOT dismiss the blocking HubLocked dialog into a dead workspace.
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "confirm-hub-locked-quit"), "Escape must not dismiss HubLocked");
}

#[test]
fn post_startup_swapped_receipt_is_consumed_during_tick_window() {
    use loom_core::build_identity::{BuildChannel, SwapOutcome, SwapResult, write_swap_result};

    let home = temp_dir("tot-post-startup-receipt");
    let mut rt = boot_with(None, None);
    let h = home.clone();
    rt.update(move |s, _| {
        s.harness.fixture = false;
        s.home = h;
        loom_app::totbuild::consume_startup_receipt(s);
    });
    // No receipt on disk yet -> polling window armed.
    assert!(rt.state.tot.receipt_poll_until.is_some());
    assert!(toast_with(&rt, "Swapped to Local ToT").is_none());

    // Detached loomctl swap finishes 15s health check & writes Swapped receipt at t=3s.
    write_swap_result(
        &home,
        &SwapResult {
            outcome: SwapOutcome::Swapped,
            message: "Swapped to Local ToT (3f8a9c1).".into(),
            detail: None,
            target_channel: Some(BuildChannel::Tot),
            target_sha: Some("3f8a9c1".into()),
            target_version: Some("0.10.0".into()),
            backup_available: true,
            ts: 1,
        },
    )
    .unwrap();

    // Advance clock past the next second tick -> tick consumes receipt and shows toast in THIS session.
    rt.frame(3.1);
    assert!(toast_with(&rt, "Swapped to Local ToT (3f8a9c1).").is_some());
    assert!(rt.state.tot.receipt_poll_until.is_none());
    assert!(!loom_core::build_identity::swap_result_path(&home).exists());
}
