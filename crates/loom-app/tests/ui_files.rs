//! The Files tab: what each thread made shows beside the library, with titles read from the
//! documents, a search, and a fold at five.

mod common;
use common::*;
use loom_app::state::OverviewTab;
use serde_json::json;

#[test]
fn the_files_tab_lists_what_a_research_thread_wrote() {
    let mut script: Vec<serde_json::Value> = vec![json!({"fs": {"write": "incidents.md", "content": "# Checkout incidents, Q3\n\nFour incidents; two from rounding.\n"}})];
    for i in 0..6 {
        script.push(json!({"fs": {"write": format!("notes/n{i}.txt"), "content": format!("note {i}\n")}}));
    }
    script.push(json!({"report": {"status": "done", "summary": "Wrote the incident summary"}}));
    let rules = json!([
        coord("incidents", "Started.", json!([{"type": "start_thread", "title": "Summarise incidents", "prompt": "summarise the incidents", "kind": "research"}])),
        quiet_reports(),
        {"when": {"role": "thread", "contains": "summarise the incidents"}, "script": script},
    ]);
    let f = Fake::new("files-tab", rules);
    let mut rt = f.boot();
    create_project_with_repo(&mut rt, "Demo", &f.repo);
    send_message(&mut rt, "Summarise last quarter's incidents");
    pump_until(&mut rt, 20.0, "the report", |rt| rt.state.view().is_some_and(|v| v.threads.iter().any(|t| !t.last_report.is_empty())));

    // The footer opens the Files tab; the thread's section lists its files, newest first.
    click(&mut rt, "needs-sheet-context");
    pump_until(&mut rt, 10.0, "the thread's files", |rt| has(rt, "files-thread:t-0001"));
    assert_eq!(rt.state.tab, OverviewTab::Context);
    assert_eq!(text_under(&rt, "files-thread:t-0001:count"), "7");
    // A document leads with its title, not its file name.
    assert_eq!(text_under(&rt, "files-file:t-0001:incidents.md:name"), "Checkout incidents, Q3");
    // The second line keeps one order: its size, then its folder, then its name when a title leads.
    let sub = text_under(&rt, "files-file:t-0001:incidents.md:sub");
    assert!(sub.ends_with(" B · incidents.md"), "{sub}");
    // Seven files fold at five; "Show all 7" opens the rest.
    assert!(has(&rt, "files-thread:t-0001:all"));
    click(&mut rt, "files-thread:t-0001:all");
    pump_until(&mut rt, 2.0, "every file", |rt| (0..6).all(|i| has(rt, &format!("files-file:t-0001:notes/n{i}.txt"))));
    assert_eq!(text_under(&rt, "files-file:t-0001:notes/n5.txt:sub"), "7 B · notes");

    // The search keeps what matches every word, in names, titles and folders.
    click(&mut rt, "files-search");
    type_text(&mut rt, "INCIDENTS q3");
    pump_until(&mut rt, 2.0, "one match", |rt| text_under(rt, "files-count") == "1 file matches \u{201c}INCIDENTS q3\u{201d}");
    assert!(!has(&rt, "files-file:t-0001:notes/n0.txt"));
    type_text(&mut rt, " nothing");
    pump_until(&mut rt, 2.0, "no match", |rt| has(rt, "context-empty"));
    assert!(screen_text(&rt).contains("No files match") && screen_text(&rt).contains("No file name or text matches"));

    // A word only inside a file: found by what it holds, and the line that matched says why.
    rt.update(|s, _| s.files.query = rune::TextEdit::new("rounding"));
    pump_until(&mut rt, 5.0, "found inside", |rt| has(rt, "files-file:t-0001:incidents.md"));
    assert_eq!(text_under(&rt, "files-file:t-0001:incidents.md:sub"), "Four incidents; two from rounding.");
    assert!(!has(&rt, "files-file:t-0001:notes/n0.txt"));

    // "Open" goes to the thread.
    rt.update(|s, _| s.files.query = rune::TextEdit::new(""));
    pump_until(&mut rt, 2.0, "the section again", |rt| has(rt, "files-thread:t-0001:open"));
    click(&mut rt, "files-thread:t-0001:open");
    pump_until(&mut rt, 5.0, "the thread", |rt| !rt.state.overview_open && rt.state.open_thread.as_deref() == Some("t-0001"));
    loom_app::bridge::shutdown(&mut rt.state);
}

#[test]
fn f04_overview_files_excludes_build_cache_dirs_from_counts_and_rows() {
    use loom_app::bridge::{Boot, initial_state};
    use loom_core::files::{Change, FileEntry};
    use loom_core::model::LibItem;

    let build = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "overview-files").expect("overview-files scene").1;
    let mut rt = rune::App::new(loom_app::spec()).chrome(loom_app::chrome())
        .init(move || { let mut s = initial_state(Boot { home: None, providers: None, hub: false }); build(&mut s); s })
        .headless_runtime(loom_app::SIZE, rune::Env::new(true, 2.0));
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    let slug = rt.state.current.clone().unwrap();
    rt.update(|s, _| {
        let v = s.views.get_mut(&slug).unwrap();
        v.library.push(LibItem { id: "lib-user-output".into(), path: "files/output/summary.md".into(), origin: "user".into(), thread: None, size: 1024, sha256: "abc".into(), added: 1, versions: Vec::new() });
        let tid = v.threads[0].id.clone();
        let entry = |rel: &str, name: &str, change: Option<Change>| FileEntry { abs: std::path::PathBuf::from(format!("/tmp/{rel}")), rel: rel.into(), name: name.into(), title: None, excerpt: None, size: 12, modified: 10, change };
        s.files.by_project.insert(slug.clone(), vec![(tid, vec![
            entry("report.md", "report.md", None),
            entry("pkg/server/handler.go", "handler.go", None),
            entry("dist/tracked.txt", "tracked.txt", Some(Change::Changed)),
            entry("DerivedData/Index/a.db", "a.db", None),
            entry("target-bench/debug/bin", "bin", None),
            entry(".cache/tmp.json", "tmp.json", None),
        ])]);
    });
    rt.frame(1.0 / 60.0);
    let v = rt.state.view().unwrap();
    let expected = v.library.len() + 3;
    assert_eq!(loom_app::view::context::total_count(&rt.state, &slug, v), expected);
    assert!(has(&rt, "context-item:lib-user-output"), "user-added Library item must never be filtered out");
    let tid = &v.threads[0].id;
    for kept in ["report.md", "pkg/server/handler.go", "dist/tracked.txt"] { assert!(has(&rt, &format!("files-file:{tid}:{kept}")), "expected {kept}"); }
    for hidden in ["DerivedData/Index/a.db", "target-bench/debug/bin", ".cache/tmp.json"] { assert!(!has(&rt, &format!("files-file:{tid}:{hidden}")), "unexpected {hidden}"); }
    assert!(text_under(&rt, "overview-tabs").contains(&format!("Files {expected}")));

    // F27: typing in Search files reveals an inline clear button; no-match shows Outline "Clear search".
    click(&mut rt, "files-search");
    type_text(&mut rt, "zzzz-no-match");
    pump_until(&mut rt, 2.0, "empty state with Clear search", |rt| has(rt, "context-empty") && has(rt, "files-search-clear"));
    assert_eq!(text_under(&rt, "files-search-clear").trim(), "Clear search");
    assert!(rt.elements().iter().any(|e| e.role == "button" && e.label.as_deref().is_some_and(|l| l.to_ascii_lowercase().contains("clear")) && e.key.as_deref() != Some("files-search-clear")), "Search files must expose an inline Clear (×) button when non-empty");
    click(&mut rt, "files-search-clear");
    pump_until(&mut rt, 2.0, "search cleared and files restored", |rt| rt.state.files.query.text.is_empty() && has(rt, "context-item:lib-user-output"));
}

#[test]
fn library_artifact_with_multiple_turn_versions_shows_version_count_in_files_tab() {
    use loom_app::bridge::{Boot, initial_state};
    use loom_core::model::{LibItem, LibVersion};

    let build = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "overview-files").expect("overview-files scene").1;
    let mut rt = rune::App::new(loom_app::spec()).chrome(loom_app::chrome())
        .init(move || { let mut s = initial_state(Boot { home: None, providers: None, hub: false }); build(&mut s); s })
        .headless_runtime(loom_app::SIZE, rune::Env::new(true, 2.0));
    rt.frame(0.0);
    rt.settle_all();
    let slug = rt.state.current.clone().unwrap();
    rt.update(|s, _| {
        let v = s.views.get_mut(&slug).unwrap();
        let tid = v.threads[0].id.clone();
        v.library.push(LibItem {
            id: "lib-multi-ver".into(),
            path: format!("artifacts/{tid}/prototype.html"),
            origin: "thread".into(),
            thread: Some(tid.clone()),
            size: 4096,
            sha256: "a".repeat(64),
            added: 9_999_999_999,
            versions: vec![
                LibVersion { version: 1, turn: 1, path: format!("artifacts/{tid}/versions/v1/prototype.html"), sha256: "1".repeat(64), size: 3000, added: 100 },
                LibVersion { version: 2, turn: 2, path: format!("artifacts/{tid}/versions/v2/prototype.html"), sha256: "2".repeat(64), size: 4096, added: 200 },
            ],
        });
        v.library.push(LibItem {
            id: "lib-single-ver".into(),
            path: format!("artifacts/{tid}/single.html"),
            origin: "thread".into(),
            thread: Some(tid.clone()),
            size: 2048,
            sha256: "b".repeat(64),
            added: 9_999_999_998,
            versions: vec![
                LibVersion { version: 1, turn: 1, path: format!("artifacts/{tid}/versions/v1/single.html"), sha256: "3".repeat(64), size: 2048, added: 100 },
            ],
        });
    });
    rt.frame(1.0 / 60.0);
    let multi_sub = text_under(&rt, "context-item:lib-multi-ver:sub");
    assert!(multi_sub.contains(" · 2 versions"), "expected ' · 2 versions' in {multi_sub:?}");
    let single_sub = text_under(&rt, "context-item:lib-single-ver:sub");
    assert!(!single_sub.contains("version"), "single-version item should stay quiet: {single_sub:?}");
}

/// The open Files tab over one idle thread whose work folder is `dir`, scanning for real.
fn one_idle_thread(dir: &std::path::Path) -> rune::Runtime<loom_app::state::UiState> {
    use loom_app::bridge::{Boot, initial_state};
    use loom_core::model::{StateKind, ThreadState, Workspace};

    let cwd = dir.to_string_lossy().into_owned();
    rune::App::new(loom_app::spec()).chrome(loom_app::chrome())
        .init(move || {
            let mut s = initial_state(Boot { home: None, providers: None, hub: false });
            loom_app::scenes::SCENES.iter().filter(|(n, _)| *n == "overview-files").for_each(|(_, build)| build(&mut s));
            s.harness.fixture = false;
            s.files.by_project.clear();
            if let Some(v) = s.view_mut() {
                v.threads.truncate(1);
                let t = &mut v.threads[0];
                (t.id, t.cwd, t.workspace, t.state) = ("t-0001".into(), cwd, Workspace::Research, ThreadState::from(StateKind::Idle));
            }
            s
        })
        .headless_runtime(loom_app::SIZE, rune::Env::new(true, 2.0))
}

/// An idle thread's folder is not read again and again, but what someone else changes in it shows
/// at the next tick, also after the tab closed and opened, and after another project was shown.
#[test]
fn an_idle_threads_files_stay_right_while_the_tab_rests() {
    let dir = std::env::temp_dir().join(format!("loom-files-rest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    let mut rt = one_idle_thread(&dir);
    let slug = rt.state.current.clone().unwrap();
    let names = |rt: &rune::Runtime<loom_app::state::UiState>| -> Vec<String> {
        let mut v: Vec<String> = rt.state.files.by_project.get(&slug).into_iter().flatten().flat_map(|(_, f)| f.iter().map(|e| e.rel.clone())).collect();
        v.sort();
        v
    };
    // Each frame is one tick of the tab; the pause lets the scan's thread and the events come.
    let ticks = |rt: &mut rune::Runtime<loom_app::state::UiState>, n: usize| {
        for _ in 0..n {
            rt.frame(loom_app::view::files::RESCAN_SECS + 0.1);
            std::thread::sleep(std::time::Duration::from_millis(150));
            rt.frame(0.01);
        }
    };
    let until = |rt: &mut rune::Runtime<loom_app::state::UiState>, want: &[&str]| {
        for _ in 0..40 {
            if names(rt) == want {
                return;
            }
            ticks(rt, 1);
        }
        panic!("{:?} is not {want:?}", names(rt));
    };
    until(&mut rt, &["a.txt"]);
    ticks(&mut rt, 4);
    std::fs::write(dir.join("b.txt"), "b").unwrap();
    until(&mut rt, &["a.txt", "b.txt"]);
    ticks(&mut rt, 4);

    rt.update(|s, _| s.overview_open = false);
    ticks(&mut rt, 2);
    std::fs::write(dir.join("c.txt"), "c").unwrap();
    std::fs::remove_file(dir.join("a.txt")).unwrap();
    rt.update(|s, _| s.open_overview(OverviewTab::Context));
    until(&mut rt, &["b.txt", "c.txt"]);
    ticks(&mut rt, 4);

    rt.update(|s, _| s.current = None);
    ticks(&mut rt, 1);
    std::fs::rename(dir.join("b.txt"), dir.join("d.txt")).unwrap();
    let back = slug.clone();
    rt.update(move |s, _| {
        s.current = Some(back);
        s.open_overview(OverviewTab::Context);
    });
    until(&mut rt, &["c.txt", "d.txt"]);

    std::fs::remove_dir_all(&dir).unwrap();
    until(&mut rt, &[]);
}

mod bench {
    use loom_app::bridge::{Boot, initial_state};
    use loom_app::state::{OverviewTab, UiState};
    use loom_core::model::{StateKind, ThreadState, Workspace};
    use std::time::{Duration, Instant};

    fn cpu_secs(who: libc::c_int) -> f64 {
        // SAFETY: `getrusage` fills the zeroed struct it is given, which plain integers make valid.
        let u = unsafe {
            let mut u = std::mem::zeroed::<libc::rusage>();
            libc::getrusage(who, &raw mut u);
            u
        };
        let secs = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        secs(u.ru_utime) + secs(u.ru_stime)
    }

    /// CPU used while the Files tab stays open, and the time from opening it until the files show.
    /// Ignored: it needs a folder of worktrees (`CTX_DIR`, with `w0`, `w1`, … and the base commit in
    /// `base`) and runs in real time. `CTX_N` worktrees, `CTX_SECS` seconds measured after `CTX_WARM`
    /// seconds with the tab open, `CTX_MODE` = `idle`, `busy` (one thread in four is Working and writes a file each second) or `closed` (tab shut).
    #[test]
    #[ignore = "a measurement: needs CTX_DIR and a minute"]
    fn context_tab_cpu() {
        let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_owned());
        let dir = std::path::PathBuf::from(var("CTX_DIR", ""));
        let (n, secs, mode) = (var("CTX_N", "20").parse::<usize>().unwrap(), var("CTX_SECS", "60").parse::<f64>().unwrap(), var("CTX_MODE", "idle"));
        let base = std::fs::read_to_string(dir.join("base")).unwrap().trim().to_owned();
        let build = loom_app::scenes::SCENES.iter().find(|(n, _)| *n == "overview-files").unwrap().1;
        let (d, m) = (dir.clone(), mode.clone());
        let mut rt = rune::App::new(loom_app::spec())
            .chrome(loom_app::chrome())
            .init(move || {
                let mut s: UiState = initial_state(Boot { home: None, providers: None, hub: false });
                build(&mut s);
                s.harness.fixture = false;
                s.files.by_project.clear();
                let v = s.view_mut().unwrap();
                let t = v.threads[0].clone();
                v.threads = (0..n)
                    .map(|i| {
                        let mut t = t.clone();
                        t.id = format!("t-{i:04}");
                        t.cwd = d.join(format!("w{i}")).to_string_lossy().into_owned();
                        t.workspace = Workspace::Worktree { repo: "main".into(), branch: format!("b{i}"), base: "main".into(), base_oid: Some(base.clone()) };
                        t.state = if m == "busy" && i % 4 == 0 { ThreadState::Working } else { ThreadState::from(StateKind::Idle) };
                        t
                    })
                    .collect();
                s.overview_open = m != "closed";
                s.tab = OverviewTab::Context;
                s
            })
            .headless_runtime(loom_app::SIZE, rune::Env::new(false, 2.0));
        let (start, mut last) = (Instant::now(), Instant::now());
        let mut frame = |rt: &mut rune::Runtime<UiState>| {
            std::thread::sleep(Duration::from_millis(20));
            let now = Instant::now();
            rt.frame((now - last).as_secs_f64());
            last = now;
        };
        let slug = rt.state.current.clone().unwrap();
        let mut shown = None;
        while shown.is_none() && mode != "closed" {
            frame(&mut rt);
            shown = rt.state.files.by_project.get(&slug).map(|f| (start.elapsed().as_secs_f64(), f.len(), f.iter().map(|(_, e)| e.len()).sum::<usize>()));
        }
        let warm = Instant::now() + Duration::from_secs(var("CTX_WARM", "0").parse().unwrap());
        while Instant::now() < warm {
            frame(&mut rt);
        }
        let (t0, me, kids) = (Instant::now(), cpu_secs(libc::RUSAGE_SELF), cpu_secs(libc::RUSAGE_CHILDREN));
        let mut wrote = 0;
        while t0.elapsed().as_secs_f64() < secs {
            frame(&mut rt);
            if mode == "busy" && t0.elapsed().as_secs() > wrote {
                wrote += 1;
                (0..n).step_by(4).for_each(|i| std::fs::write(dir.join(format!("w{i}/busy.txt")), format!("{wrote}")).unwrap());
            }
        }
        let wall = t0.elapsed().as_secs_f64();
        let (me, kids) = (cpu_secs(libc::RUSAGE_SELF) - me, cpu_secs(libc::RUSAGE_CHILDREN) - kids);
        let (open, threads, files) = shown.unwrap_or_default();
        println!("n={n} mode={mode} open_ms={:.0} threads={threads} files={files} app_cpu={me:.2}s git_cpu={kids:.2}s wall={wall:.1}s core={:.2}%", open * 1e3, (me + kids) / wall * 100.0);
    }
}
