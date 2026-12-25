//! The Files tab's thread sections: what each thread made, read off the UI thread (a research
//! thread's work folder, a code thread's changed and new files), with a search over names and
//! titles. The library (files you added) is the tab's first section (`context.rs`).

use crate::fswatch::Watch;
use crate::state::{ProjectView, UiState};
use crate::theme;
use crate::trunc;
use loom_core::files::{Change, FileEntry, HeadCache};
use loom_core::model::ThreadMeta;
use rune::{El, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Estimated row height in points for virtualizing the Files tab (`context-list`).
pub(super) const FILES_ROW_ESTIMATE: f32 = 48.0;

/// Lightweight descriptor for one row in the virtualized Files tab (`context-list`).
#[derive(Hash)]
pub(super) enum FilesRow {
    Count { total: usize },
    PrinciplesHead { count: usize },
    PrincipleItem { prin_idx: usize, id: String },
    LibraryHead { count: usize },
    LibraryItem { lib_idx: usize, id: String },
    ThreadHead { thread_idx: usize, tid: String, count: usize },
    ThreadFile { scan_idx: usize, file_idx: usize, tid: String, rel: String },
    ThreadMore { tid: String, total: usize },
}

impl FilesRow {
    pub(super) fn key(&self) -> Cow<'static, str> {
        match self {
            FilesRow::Count { .. } => Cow::Borrowed("files-count-row"),
            FilesRow::PrinciplesHead { .. } => Cow::Borrowed("files-principles:head"),
            FilesRow::PrincipleItem { id, .. } => Cow::Owned(format!("context-principle:{id}")),
            FilesRow::LibraryHead { .. } => Cow::Borrowed("files-library:head"),
            FilesRow::LibraryItem { id, .. } => Cow::Owned(format!("context-item:{id}")),
            FilesRow::ThreadHead { tid, .. } => Cow::Owned(format!("files-thread:{tid}")),
            FilesRow::ThreadFile { tid, rel, .. } => Cow::Owned(format!("files-file:{tid}:{rel}")),
            FilesRow::ThreadMore { tid, .. } => Cow::Owned(format!("files-thread:{tid}:all-row")),
        }
    }
}

/// How often the tab reads the threads' files again while it shows.
pub const RESCAN_SECS: f64 = 10.0;
/// How often a thread is read even when nothing says it changed, for what [`Watch`] cannot see:
/// a write through a memory map, or a change to git's own settings.
pub const RESCAN_QUIET_SECS: u64 = 120;
/// Rows a thread's section shows before "Show all N".
pub const SHOWN: usize = 5;

/// One thread's files, newest first.
pub type ThreadFiles = (String, Vec<FileEntry>);

/// A background scan's answer for the query it was made for, handed over to the UI thread.
type Handoff<T> = Arc<Mutex<Option<(String, T)>>>;

#[derive(Default)]
pub struct Files {
    /// By project: each thread with files, as last read.
    pub by_project: HashMap<String, Vec<ThreadFiles>>,
    /// The search field.
    pub query: rune::TextEdit,
    /// Threads whose section shows every file.
    pub open: HashSet<String>,
    /// A scan's answer, handed over from its thread.
    answer: Handoff<Vec<ThreadFiles>>,
    /// Titles and excerpts already read, kept across scans.
    cache: Arc<Mutex<HeadCache>>,
    /// What the last scans read, while the tab shows.
    kept: Arc<Mutex<Kept>>,
    /// When the last scan started (UI clock), and whether one is running.
    scanned_at: Option<f64>,
    scanning: bool,
    /// Content search: the query its hits are for, and the hits (file → the matching line).
    pub content_for: String,
    pub content: HashMap<PathBuf, String>,
    content_answer: Handoff<HashMap<PathBuf, String>>,
    content_running: bool,
    /// The query as last seen, and when it changed (searching waits for typing to pause).
    typed: (String, f64),
}

fn visible_entry(e: &FileEntry) -> bool {
    e.change.is_some() || !loom_core::files::is_excluded_rel_path(&e.rel)
}

impl Files {
    pub fn count(&self, slug: &str) -> usize {
        self.by_project.get(slug).map_or(0, |v| v.iter().map(|(_, f)| f.iter().filter(|e| visible_entry(e)).count()).sum())
    }
    pub fn count_in(&self, slug: &str, v: &ProjectView) -> usize {
        self.by_project.get(slug).map_or(0, |s| s.iter().filter(|(tid, _)| v.threads.iter().any(|t| &t.id == tid)).map(|(_, f)| f.iter().filter(|e| visible_entry(e)).count()).sum())
    }
}

fn source(t: &ThreadMeta, repo_roots: &[PathBuf]) -> Option<(PathBuf, Option<String>)> {
    let cwd = PathBuf::from(&t.cwd);
    match (t.repo(), t.base_oid()) {
        (Some(_), Some(base)) if cwd.join(".git").exists() => Some((cwd, Some(base.to_owned()))),
        (None, _) if cwd.is_dir() && !cwd.join(".git").exists() && !repo_roots.iter().any(|r| r == &cwd) => Some((cwd, None)),
        _ => None,
    }
}

pub fn showing(s: &UiState) -> bool { s.overview_open && s.tab == crate::state::OverviewTab::Context }

type ScanJob = (String, PathBuf, Option<String>);

/// One thread's last scan: when, for which job, what it gave, and whether the scan before it gave
/// the same. One scan alone is not trusted: git may have failed.
struct Read { at: Instant, job: ScanJob, files: Vec<FileEntry>, settled: bool }

/// What the threads' folders held when last read, and the watch that says which changed since.
#[derive(Default)]
struct Kept { paths: Vec<PathBuf>, watch: Option<Watch>, read: HashMap<String, Read> }

impl Kept {
    /// The files of each thread that has some, in the jobs' order. Reads only the folders that may
    /// have changed.
    fn scan(&mut self, jobs: Vec<ScanJob>, heads: &mut HeadCache) -> Vec<ThreadFiles> {
        let paths: Vec<PathBuf> = jobs.iter().map(|(_, p, _)| p.clone()).collect();
        // Taken before the scan, so a change during it counts for the next one.
        let changed = self.watch.as_ref().filter(|_| self.paths == paths).map(Watch::take_changed);
        if self.paths != paths {
            self.watch = Watch::new(&paths);
            self.paths = paths;
        }
        let at = Instant::now();
        let quiet = |i: usize, job: &ScanJob, r: &Read| changed.as_ref().is_some_and(|c| !c[i]) && r.settled && r.job == *job && r.at.elapsed().as_secs() < RESCAN_QUIET_SECS && r.files.iter().all(|f| crate::fswatch::stamp(&f.abs) == (f.size, f.modified));
        let due: Vec<ScanJob> = jobs.iter().enumerate().filter(|(i, j)| !self.read.get(&j.0).is_some_and(|r| quiet(*i, j, r))).map(|(_, j)| j.clone()).collect();
        let mut found = scan_jobs(&due, heads);
        for job in due {
            let files = found.remove(&job.0).unwrap_or_default();
            let settled = self.read.get(&job.0).is_some_and(|r| r.job == job && r.files == files);
            self.read.insert(job.0.clone(), Read { at, job, files, settled });
        }
        self.read.retain(|tid, _| jobs.iter().any(|(t, ..)| t == tid));
        jobs.into_iter().filter_map(|(tid, ..)| self.read.get(&tid).filter(|r| !r.files.is_empty()).map(|r| (tid, r.files.clone()))).collect()
    }
}

fn scan_one(path: &std::path::Path, base: Option<&str>, heads: &mut HeadCache) -> Vec<FileEntry> {
    match base { Some(b) => loom_core::files::scan_worktree(path, b, heads), None => loom_core::files::scan_folder(path, heads) }
}

/// Each job's files by its thread, none included.
fn scan_jobs(jobs: &[ScanJob], heads: &mut HeadCache) -> HashMap<String, Vec<FileEntry>> {
    let workers = jobs.len().min(8);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let existing = &*heads;
    let new_heads: std::sync::Mutex<HeadCache> = std::sync::Mutex::new(HeadCache::new());
    let results = std::sync::Mutex::new(HashMap::new());
    std::thread::scope(|sc| {
        for _ in 0..workers {
            sc.spawn(|| {
                let mut local_cache = existing.clone();
                loop {
                    let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((tid, path, base)) = jobs.get(idx) else { break };
                    let files = scan_one(path, base.as_deref(), &mut local_cache);
                    results.lock().unwrap_or_else(|e| e.into_inner()).insert(tid.clone(), files);
                }
                new_heads.lock().unwrap_or_else(|e| e.into_inner()).extend(local_cache.into_iter().filter(|(k, _)| !existing.contains_key(k)));
            });
        }
    });
    heads.extend(new_heads.into_inner().unwrap_or_else(|e| e.into_inner()));
    results.into_inner().unwrap_or_else(|e| e.into_inner())
}

fn wake(waker: &Mutex<Option<rune::Waker>>) {
    let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
    w.into_iter().for_each(|w| w());
}

/// Run every frame. While the tab shows, read the threads' files when it opens and those that may
/// have changed every [`RESCAN_SECS`] after, on a thread of its own; show the answer when it
/// comes. True when what the tab draws changed. A fixture scene sets the files itself and never
/// scans.
pub fn tick(s: &mut UiState, clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some((slug, threads)) = s.files.answer.lock().unwrap_or_else(|e| e.into_inner()).take() {
        s.files.by_project.insert(slug, threads);
        s.files.scanning = false;
        changed = true;
    }
    if !showing(s) || s.harness.fixture {
        if !showing(s) {
            s.files.scanned_at = None;
            // Never waits for a scan: the frame after it clears this.
            if let Ok(mut kept) = s.files.kept.try_lock() { *kept = Kept::default(); }
        }
        return changed;
    }
    let Some(slug) = s.current.clone() else { return changed };
    changed |= content_tick(s, &slug, clock, tx);
    let due = s.files.scanned_at.is_none_or(|at| clock - at >= RESCAN_SECS);
    if due && !s.files.scanning {
        let repo_roots: Vec<PathBuf> = s.project().map(|p| p.repos.iter().map(|r| PathBuf::from(&r.path)).collect()).unwrap_or_default();
        let jobs: Vec<ScanJob> = s.view().map(|v| v.threads.iter().filter_map(|t| source(t, &repo_roots).map(|(p, b)| (t.id.clone(), p, b))).collect()).unwrap_or_default();
        s.files.scanned_at = Some(clock);
        s.files.scanning = true;
        let (answer, cache, kept, waker) = (s.files.answer.clone(), s.files.cache.clone(), s.files.kept.clone(), s.waker.clone());
        if std::thread::Builder::new()
            .name("loom-files".into())
            .spawn(move || {
                let mut heads = std::mem::take(&mut *cache.lock().unwrap_or_else(|e| e.into_inner()));
                let out = kept.lock().unwrap_or_else(|e| e.into_inner()).scan(jobs, &mut heads);
                *cache.lock().unwrap_or_else(|e| e.into_inner()) = heads;
                *answer.lock().unwrap_or_else(|e| e.into_inner()) = Some((slug, out));
                wake(&waker);
            })
            .is_err()
        {
            s.files.scanning = false;
        }
    }
    tx.wake_at(s.files.scanned_at.unwrap_or(clock) + RESCAN_SECS);
    changed
}

/// How long typing must pause before the search looks inside files.
pub const CONTENT_PAUSE: f64 = 0.3;

/// Look inside the files for the query, on a thread of its own, once typing pauses. A stale
/// answer (the query moved on) is dropped.
fn content_tick(s: &mut UiState, slug: &str, clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    let query = s.files.query.text.trim().to_owned();
    if let Some((q, hits)) = s.files.content_answer.lock().unwrap_or_else(|e| e.into_inner()).take() {
        s.files.content_running = false;
        if q == query {
            s.files.content_for = q;
            s.files.content = hits;
            changed = true;
        }
    }
    if query != s.files.typed.0 {
        s.files.typed = (query.clone(), clock);
    }
    if query.is_empty() {
        if !s.files.content.is_empty() {
            s.files.content.clear();
            s.files.content_for.clear();
            changed = true;
        }
        return changed;
    }
    if query == s.files.content_for || s.files.content_running {
        return changed;
    }
    let due = s.files.typed.1 + CONTENT_PAUSE;
    if clock < due {
        tx.wake_at(due);
        return changed;
    }
    let mut paths: Vec<PathBuf> = s.files.by_project.get(slug).map(|v| v.iter().flat_map(|(_, f)| f.iter().filter(|e| e.change != Some(Change::Deleted) && visible_entry(e)).map(|e| e.abs.clone())).collect()).unwrap_or_default();
    let lib_dir = s.home.join("projects").join(slug).join("library");
    if let Some(v) = s.view() {
        paths.extend(v.library.iter().map(|it| lib_dir.join(&it.path)));
    }
    s.files.content_running = true;
    let (answer, waker) = (s.files.content_answer.clone(), s.waker.clone());
    if std::thread::Builder::new()
        .name("loom-files-search".into())
        .spawn(move || {
            let hits = loom_core::files::content_hits(&paths, &query);
            *answer.lock().unwrap_or_else(|e| e.into_inner()) = Some((query, hits));
            wake(&waker);
        })
        .is_err()
    {
        s.files.content_running = false;
    }
    changed
}

/// A file row's leading tile, in points.
pub const TILE: (f32, f32) = (34.0, 28.0);
/// A file row's side padding: the list bleeds this far past the sheet's content edge, so a row's
/// hover fill has room and its content starts on the edge.
pub const ROW_PAD: f32 = 8.0;
/// How far in from a Regular icon button's right edge the folder glyph's ink ends (its 16 pt
/// glyph sits 4 pt in, and draws to 1 pt from its own edge).
const REVEAL_INK: f32 = 5.0;
/// A file row's trailing padding: Reveal is always the row's last control, and its ink ends on
/// the content edge, where the head's buttons, the library's note and a section's Open end too.
pub const ROW_TRAIL: f32 = ROW_PAD - REVEAL_INK;

/// A file's tile: an image's own picture, cropped to fill; any other file a drawn page with its
/// extension on it, as Finder draws a generic document.
pub fn kind_tile(s: &UiState, k: &Kit, path: &std::path::Path, name: &str) -> El {
    if crate::images::is_image(path) && path.exists() {
        let img = s.thumbs.get(path);
        if img.error().is_none() {
            return rune::el().size(TILE.0, TILE.1).radius(6.0).clip_rounded(6.0).fill(k.c.layer_01).border(1.0, k.c.border_weak).a11y_hidden().pixels_fit(img.pixels(), rune::SurfaceFit::Fill);
        }
    }
    document(k, name)
}

/// The page tile: the document icon, and the extension ("MD", "JSON") on its lower half.
pub fn document(k: &Kit, name: &str) -> El {
    let ext = loom_core::files::badge(name);
    let mut t = rune::el().size(TILE.0, TILE.1).center().a11y_hidden().child(rune::icon(&theme::DOCUMENT, TILE.1).color(k.c.text_faint));
    if !ext.is_empty() {
        let n = ext.chars().count();
        t = t.child(text(ext).font(theme::kind_label(k, n)).color(k.c.text_muted).nowrap().align(rune::Align::Center).pin(Some(0.0), None, Some(0.0), Some(5.0)));
    }
    t
}

/// A file row's second line: words in Faint, sizes and ids in Tech, parts split by " · ".
/// Every row says the same things in the same order: how it changed (or its size), then where
/// it is, then its file name when a title took the first line.
#[derive(Default)]
pub struct Sub {
    text: String,
    spans: Vec<rune::Span>,
}

impl Sub {
    /// Starts the next part.
    pub fn then(mut self) -> Self {
        if !self.text.is_empty() {
            self.text.push_str(" · ");
        }
        self
    }
    pub fn word(mut self, w: &str) -> Self {
        self.text.push_str(w);
        self
    }
    /// A figure or an id, in Tech.
    pub fn tech(mut self, w: &str) -> Self {
        let a = self.text.len();
        self.text.push_str(w);
        self.spans.push(rune::Span::new(a, self.text.len()).mono());
        self
    }
    /// A folder, when there is one, as the next part.
    pub fn folder(self, folder: &str) -> Self {
        if folder.is_empty() { self } else { self.then().word(folder) }
    }
    /// A line in words only (the line a content search matched).
    pub fn plain(line: String) -> Self {
        Sub { text: line, spans: Vec::new() }
    }
}

/// One file row, the same object in the library and in a thread's section.
pub struct FileRow {
    /// The row's key; its parts are keyed `<key>:name` and `<key>:sub`.
    pub key: String,
    pub abs: PathBuf,
    /// The file's own name (for its tile and its controls' names).
    pub file_name: String,
    /// The first line: the document's title, else its name.
    pub lead: String,
    pub sub: Sub,
    pub help: String,
    /// Gone from the thread's checkout: nothing to open or reveal.
    pub deleted: bool,
    pub reveal_key: String,
    /// Library rows: the quiet remove control.
    pub remove: Option<El>,
    /// Owning thread id when known, so thread-owned HTML opens through the review bar.
    pub tid_hint: Option<String>,
}

/// A file row: its tile, title or name, and second line. A press opens the file. Reveal in
/// Finder (and Remove, for the library) show only while the pointer is on the row or keyboard
/// focus is in it, so a list at rest is just the files.
pub fn file_row(s: &UiState, k: &Kit, f: FileRow) -> El {
    let FileRow { key, abs, file_name, lead, sub, help, deleted, reveal_key, remove, tid_hint } = f;
    let full = sub.text.clone();
    let sub_el = trunc::middle(theme::faint(k, sub.text).spans(sub.spans).key(format!("{key}:sub")), full);
    let lines = col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(trunc::end(text(lead.clone()).key(format!("{key}:name")).font(k.ty.ui).color(if deleted { k.c.text_muted } else { k.c.text_base }), lead.clone())).child(sub_el);
    let r = row().key(key).w_full().pl(ROW_PAD).pr(ROW_TRAIL).py(5.0).gap(10.0).center_y().radius(k.radius.md).role(if deleted { "listitem" } else { "button" }).label(lead).help(help).child(kind_tile(s, k, &abs, &file_name)).child(lines);
    if deleted {
        return r;
    }
    let reveal = abs.clone();
    // Reveal is last in every row, so it is in the same place in each; Remove comes before it.
    let actions = row()
        .gap(2.0)
        .center_y()
        .group_opacity(0.0, 1.0)
        .children(remove)
        .child(theme::icon_button(k, &rune_kit::glyphs::FOLDER, format!("Reveal {file_name} in Finder")).help("Reveal in Finder").row().on_press(move |s: &mut UiState, tx: &mut Tx| {
            if tx.reveal_path(&reveal).is_err() {
                s.toast("Could not reveal the file.");
            }
        }).build().key(reveal_key));
    k.interactive(r.hover_group().child(actions)).focusable(true).on_press(move |s: &mut UiState, tx: &mut Tx| {
        super::viewer::open_artifact_or_path(s, tx, &abs, tid_hint.as_deref());
    })
}

/// Append flat row descriptors for every thread with files (newest work first), filtered by the
/// search. Returns how many matched thread files were found.
pub(super) fn push_thread_rows(s: &UiState, v: &ProjectView, query: &str, out: &mut Vec<FilesRow>) -> usize {
    let Some(slug) = s.current.as_deref() else { return 0 };
    let Some(scanned) = s.files.by_project.get(slug) else { return 0 };
    let searching = !query.trim().is_empty();
    let mut threads: Vec<(usize, usize, Vec<usize>)> = scanned
        .iter()
        .enumerate()
        .filter_map(|(scan_idx, (tid, files))| {
            let thread_idx = v.threads.iter().position(|t| &t.id == tid)?;
            let hits: Vec<usize> = files
                .iter()
                .enumerate()
                .filter(|(_, f)| visible_entry(f) && (loom_core::files::matches(f, query) || (searching && s.files.content.contains_key(&f.abs))))
                .map(|(fi, _)| fi)
                .collect();
            (!hits.is_empty()).then_some((thread_idx, scan_idx, hits))
        })
        .collect();
    threads.sort_by(|a, b| v.threads[b.0].updated.cmp(&v.threads[a.0].updated).then_with(|| v.threads[a.0].id.cmp(&v.threads[b.0].id)));
    let mut total = 0;
    for (thread_idx, scan_idx, hits) in threads {
        total += hits.len();
        let tid = v.threads[thread_idx].id.clone();
        let open = searching || s.files.open.contains(&tid);
        let n = loom_core::files::shown(hits.len(), SHOWN, open);
        out.push(FilesRow::ThreadHead { thread_idx, tid: tid.clone(), count: hits.len() });
        let files = &scanned[scan_idx].1;
        for &file_idx in &hits[..n] {
            out.push(FilesRow::ThreadFile { scan_idx, file_idx, tid: tid.clone(), rel: files[file_idx].rel.clone() });
        }
        if n < hits.len() {
            out.push(FilesRow::ThreadMore { tid, total: hits.len() });
        }
    }
    total
}

pub(super) fn thread_head(k: &Kit, t: &ThreadMeta, file_count: usize) -> El {
    let tid = t.id.clone();
    // Bordered like the head's Add buttons, so its edge is on the same trailing line as theirs
    // and the row icons' ink.
    let open_thread = Button::new("Open").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| {
        s.overview_open = false;
        s.open_thread(&tid);
    });
    let head = row()
        .key(format!("files-thread:{}:head", t.id))
        .w_full()
        .px(ROW_PAD)
        .pt(14.0)
        .pb(4.0)
        .gap(8.0)
        .center_y()
        .role("heading")
        .label(format!("{}, {}, {}", t.title, t.display_state().label(), loom_core::words::plural(file_count, "file")))
        .child(theme::dot(theme::state_color(k, t.display_state())))
        .child(trunc::end(text(t.title.clone()).font(k.ty.ui_medium).color(k.c.text_base), t.title.clone()).shrink())
        .child(theme::tech(k, loom_core::words::number(file_count)).key(format!("files-thread:{}:count", t.id)))
        .child(spacer())
        .child(open_thread.build(k).label(format!("Open {}", t.title)).press_scale(theme::motion::PRESS_SCALE).key(format!("files-thread:{}:open", t.id)));
    col().key(format!("files-thread:{}", t.id)).w_full().child(head)
}

pub(super) fn thread_more(k: &Kit, tid: &str, total: usize) -> El {
    let tid_press = tid.to_owned();
    // Its label starts under the names above it.
    row()
        .key(format!("files-thread:{tid}:all-row"))
        .w_full()
        .pl(ROW_PAD + TILE.0 + 10.0 - 12.0)
        .child(
            Button::new(format!("Show all {}", loom_core::words::number(total)))
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut UiState| {
                    s.files.open.insert(tid_press.clone());
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key(format!("files-thread:{tid}:all")),
        )
}

pub(super) fn thread_file_row(s: &UiState, k: &Kit, slug: &str, scan_idx: usize, file_idx: usize, tid: &str) -> El {
    let Some(f) = s.files.by_project.get(slug).and_then(|sc| sc.get(scan_idx)).and_then(|(_, fs)| fs.get(file_idx)) else {
        return col();
    };
    let query = s.files.query.text.trim();
    let searching = !query.is_empty();
    // Found by what is inside it, not by its name: the line that matched says why.
    let inside = (searching && !loom_core::files::matches(f, query)).then(|| s.files.content.get(&f.abs).cloned()).flatten();
    thread_file(s, k, tid, f, inside)
}

fn thread_file(s: &UiState, k: &Kit, tid: &str, f: &FileEntry, inside: Option<String>) -> El {
    // How it changed (or its size), its folder, and its name when a title leads.
    let folder = f.rel.rsplit_once('/').map(|(d, _)| d).unwrap_or_default();
    let lead = match f.change {
        Some(c) => Sub::default().word(c.word()),
        None => Sub::default().tech(&theme::bytes(f.size)),
    };
    let mut sub = lead.folder(folder);
    if f.title.is_some() {
        sub = sub.then().word(&f.name);
    }
    if let Some(line) = inside {
        sub = Sub::plain(line);
    }
    let key = format!("files-file:{tid}:{}", f.rel);
    file_row(s, k, FileRow {
        reveal_key: format!("{key}:reveal"),
        key,
        abs: f.abs.clone(),
        file_name: f.name.clone(),
        lead: f.display_name().to_owned(),
        sub,
        help: f.excerpt.clone().map(|e| format!("{}\n{e}", f.rel)).unwrap_or_else(|| f.rel.clone()),
        deleted: f.change == Some(Change::Deleted),
        remove: None,
        tid_hint: Some(tid.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::path::Path;
    use std::time::Duration;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// A repository, three worktrees of it and a plain folder, scanned both ways after each step.
    struct Bench {
        root: PathBuf,
        jobs: Vec<ScanJob>,
        kept: Kept,
        heads: HeadCache,
        old_heads: HeadCache,
    }

    impl Bench {
        fn new(tag: &str) -> Bench {
            let root = std::env::temp_dir().join(format!("loom-context-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let main = root.join("main");
            std::fs::create_dir_all(main.join("src")).unwrap();
            for i in 0..20 {
                std::fs::write(main.join(format!("src/f{i}.rs")), format!("fn f{i}() {{}}\n")).unwrap();
            }
            std::fs::write(main.join(".gitignore"), "*.log\n").unwrap();
            git(&main, &["init", "-q", "-b", "main"]);
            git(&main, &["add", "-A"]);
            git(&main, &["commit", "-qm", "base"]);
            let base = git(&main, &["rev-parse", "HEAD"]);
            let mut jobs = Vec::new();
            for i in 0..3 {
                let w = root.join(format!("w{i}"));
                git(&main, &["worktree", "add", "-q", "-b", &format!("b{i}"), w.to_str().unwrap()]);
                jobs.push((format!("t{i}"), w, Some(base.clone())));
            }
            let plain = root.join("plain");
            std::fs::create_dir_all(plain.join("notes")).unwrap();
            std::fs::write(plain.join("notes/a.md"), "# A\n\nText.\n").unwrap();
            jobs.push(("plain".into(), plain, None));
            let mut b = Bench { root, jobs, kept: Kept::default(), heads: HeadCache::new(), old_heads: HeadCache::new() };
            b.settle();
            b
        }
        fn scan(&mut self) -> Vec<ThreadFiles> {
            self.kept.scan(self.jobs.clone(), &mut self.heads)
        }
        /// The new scan says what reading every folder, as before, says. An event takes some
        /// milliseconds to come, so a scan right after a write may be one too early.
        fn same(&mut self, step: &str) {
            let mut all = scan_jobs(&self.jobs, &mut self.old_heads);
            let old: Vec<ThreadFiles> = self.jobs.iter().filter_map(|(t, ..)| all.remove(t).filter(|f| !f.is_empty()).map(|f| (t.clone(), f))).collect();
            let started = Instant::now();
            loop {
                let new = self.scan();
                if new == old {
                    return;
                }
                assert!(started.elapsed() < Duration::from_secs(20), "after {step}: {new:#?}\nis not\n{old:#?}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        /// Scans until no thread is read any more, so that only a new event can show a change.
        fn settle(&mut self) {
            self.same("nothing");
            if cfg!(target_os = "macos") {
                self.until_reads(&[]);
                std::thread::sleep(Duration::from_millis(100));
                self.until_reads(&[]);
            }
        }
        fn until_reads(&mut self, want: &[&str]) {
            let started = Instant::now();
            while self.reads() != want {
                assert!(started.elapsed() < Duration::from_secs(20), "{want:?} was never what a scan read");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        /// Which threads the next scan reads.
        fn reads(&mut self) -> Vec<String> {
            let before: HashMap<String, Instant> = self.kept.read.iter().map(|(t, r)| (t.clone(), r.at)).collect();
            self.scan();
            let mut out: Vec<String> = self.kept.read.iter().filter(|(t, r)| before.get(*t) != Some(&r.at)).map(|(t, _)| t.clone()).collect();
            out.sort();
            out
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn every_change_shows_in_the_next_scan() {
        let mut b = Bench::new("cases");
        let (main, w, plain) = (b.root.join("main"), b.root.join("w0"), b.root.join("plain"));
        type Step<'a> = (&'a str, Box<dyn Fn() + 'a>);
        let put = |p: PathBuf, s: &'static str| move || std::fs::write(&p, s).unwrap();
        let run = |d: PathBuf, a: &'static [&'static str]| move || drop(git(&d, a));
        let steps: Vec<Step<'_>> = vec![
            ("an edit", Box::new(put(w.join("src/f1.rs"), "fn changed() {}\n"))),
            ("an edit that keeps the size", Box::new(put(w.join("src/f2.rs"), "fn g2() {}\n"))),
            ("the same file, edited again at the same size", Box::new(put(w.join("src/f2.rs"), "fn h2() {}\n"))),
            ("an edit undone", Box::new(put(w.join("src/f2.rs"), "fn f2() {}\n"))),
            ("an untracked file", Box::new(put(w.join("note.md"), "# Note\n\nText.\n"))),
            ("an ignored file", Box::new(put(w.join("x.log"), "x"))),
            ("a file saved by rename, as editors do", Box::new(|| { std::fs::write(w.join("src/.f3.tmp"), "fn e() {}\n").unwrap(); std::fs::rename(w.join("src/.f3.tmp"), w.join("src/f3.rs")).unwrap(); })),
            ("a tracked file renamed", Box::new(|| std::fs::rename(w.join("src/f4.rs"), w.join("src/g4.rs")).unwrap())),
            ("a tracked file deleted", Box::new(|| std::fs::remove_file(w.join("src/f5.rs")).unwrap())),
            ("a new folder", Box::new(|| { std::fs::create_dir_all(w.join("a/b")).unwrap(); std::fs::write(w.join("a/b/c.rs"), "x").unwrap(); })),
            ("a folder moved", Box::new(|| std::fs::rename(w.join("a"), w.join("z")).unwrap())),
            ("a new ignore rule", Box::new(put(w.join(".gitignore"), "*.log\nz/\n"))),
            ("an exclude rule for the repository", Box::new(put(main.join(".git/info/exclude"), "note.md\n"))),
            ("no exclude rule", Box::new(put(main.join(".git/info/exclude"), ""))),
            ("an ignored file added by force", Box::new(run(w.clone(), &["add", "-f", "x.log"]))),
            ("a commit", Box::new(run(w.clone(), &["commit", "-qam", "work"]))),
            ("a file taken out of the index", Box::new(run(w.clone(), &["rm", "-q", "--cached", "src/f6.rs"]))),
            ("a hard reset", Box::new(run(w.clone(), &["reset", "-q", "--hard"]))),
            ("a branch switch", Box::new(run(w.clone(), &["switch", "-q", "-c", "other", "main"]))),
            ("the branch again", Box::new(run(w.clone(), &["switch", "-q", "b0"]))),
            ("a new file in a plain folder", Box::new(put(plain.join("b.txt"), "b"))),
            ("an edit in a plain folder", Box::new(put(plain.join("b.txt"), "longer"))),
            ("a deleted file in a plain folder", Box::new(|| std::fs::remove_file(plain.join("b.txt")).unwrap())),
            ("a plain folder made a repository", Box::new(run(plain.clone(), &["init", "-q"]))),
        ];
        for (name, step) in &steps {
            step();
            b.same(name);
            b.settle();
        }
    }

    #[test]
    fn threads_bases_and_folders_that_come_and_go() {
        let mut b = Bench::new("jobs");
        let main = b.root.join("main");
        std::fs::write(b.root.join("w1/src/f1.rs"), "fn w1() {}\n").unwrap();
        b.settle();
        // The base moves: the job names another commit.
        git(&b.root.join("w1"), &["commit", "-qam", "w1"]);
        b.settle();
        b.jobs[1].2 = Some(git(&b.root.join("w1"), &["rev-parse", "HEAD"]));
        b.same("a base that moved");
        assert!(!b.kept.read["t1"].files.iter().any(|f| f.rel == "src/f1.rs"));
        // A thread leaves, another comes, the order turns round.
        let gone = b.jobs.remove(0);
        b.same("a deleted thread");
        assert!(!b.kept.read.contains_key("t0"));
        b.jobs.push(gone);
        b.same("a new thread");
        b.jobs.reverse();
        b.same("another order");
        // Another project, and back.
        let here = std::mem::take(&mut b.jobs);
        b.same("a project without threads");
        std::fs::write(b.root.join("w2/away.rs"), "x").unwrap();
        b.jobs = here;
        b.same("the first project again");
        b.settle();
        // A worktree goes away under the scan, and comes back at the same path.
        git(&main, &["worktree", "remove", "--force", b.root.join("w2").to_str().unwrap()]);
        b.same("a worktree that went away");
        git(&main, &["worktree", "add", "-q", b.root.join("w2").to_str().unwrap(), "b2"]);
        std::fs::write(b.root.join("w2/back.rs"), "x").unwrap();
        b.same("a worktree that came back");
        b.settle();
        std::fs::write(b.root.join("w2/back2.rs"), "x").unwrap();
        b.same("an edit in the worktree that came back");
    }

    #[test]
    fn random_edits_match_reading_every_folder() {
        let mut b = Bench::new("random");
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 16) as usize % n
        };
        for step in 0..120 {
            for _ in 0..next(3) {
                let dir = b.jobs[next(4)].1.clone();
                let file = dir.join(["src", "deep/er", ""][next(3)]).join(format!("f{}.{}", next(12), ["rs", "txt", "log"][next(3)]));
                match next(6) {
                    0 => drop(std::fs::remove_file(&file)),
                    1 => drop(std::fs::rename(&file, dir.join(format!("moved{}.rs", next(5))))),
                    2 if dir.join(".git").exists() => drop(git(&dir, &["add", "-A"])),
                    3 if dir.join(".git").exists() => drop(git(&dir, &["commit", "-q", "--allow-empty", "-am", "step"])),
                    _ => {
                        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                        std::fs::write(&file, "x".repeat(next(9))).unwrap();
                    }
                }
            }
            b.same(&format!("random step {step}"));
            if next(3) == 0 {
                b.settle();
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_what_may_have_changed_is_read_again() {
        let mut b = Bench::new("reads");
        std::fs::write(b.root.join("w1/new.rs"), "x").unwrap();
        b.until_reads(&["t1"]);
        assert_eq!(b.reads(), ["t1"], "a new answer is read twice before it is trusted");
        b.settle();
        // Nothing is trusted for longer than the quiet limit.
        if let Some(r) = b.kept.read.get_mut("t0") {
            r.at = r.at.checked_sub(Duration::from_secs(RESCAN_QUIET_SECS)).unwrap();
        }
        assert_eq!(b.reads(), ["t0"]);
    }

    /// File events come when the writer closes the file, so an open writer counts as a change.
    #[test]
    fn a_file_written_through_an_open_handle_shows() {
        let mut b = Bench::new("open");
        for file in ["w0/run.txt", "w0/src/f1.rs", "plain/notes/a.md"] {
            let path = b.root.join(file);
            let mut f = std::fs::OpenOptions::new().append(true).create(true).open(&path).unwrap();
            for step in ["the first write", "the second write"] {
                f.write_all(b"more\n").unwrap();
                b.same(step);
            }
            drop(f);
            b.settle();
        }
    }
}
