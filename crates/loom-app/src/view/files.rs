//! The Files tab's thread sections: what each thread made, read off the UI thread (a research
//! thread's work folder, a code thread's changed and new files), with a search over names and
//! titles. The library (files you added) is the tab's first section (`context.rs`).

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

fn scan_one(path: &std::path::Path, base: Option<&str>, heads: &mut HeadCache) -> Vec<FileEntry> {
    match base { Some(b) => loom_core::files::scan_worktree(path, b, heads), None => loom_core::files::scan_folder(path, heads) }
}

fn scan_jobs(jobs: &[ScanJob], heads: &mut HeadCache) -> Vec<ThreadFiles> {
    if jobs.len() <= 1 {
        let mut out = Vec::new();
        for (tid, path, base) in jobs {
            let files = scan_one(path, base.as_deref(), heads);
            if !files.is_empty() {
                out.push((tid.clone(), files));
            }
        }
        return out;
    }
    let workers = jobs.len().min(8);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let existing = &*heads;
    let new_heads: std::sync::Mutex<HeadCache> = std::sync::Mutex::new(HeadCache::new());
    let results: std::sync::Mutex<Vec<(usize, ThreadFiles)>> = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|sc| {
        for _ in 0..workers {
            sc.spawn(|| {
                let mut local_cache = existing.clone();
                loop {
                    let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((tid, path, base)) = jobs.get(idx) else { break };
                    let files = scan_one(path, base.as_deref(), &mut local_cache);
                    if !files.is_empty() {
                        results.lock().unwrap_or_else(|e| e.into_inner()).push((idx, (tid.clone(), files)));
                    }
                }
                let mut dst = new_heads.lock().unwrap_or_else(|e| e.into_inner());
                for (k, v) in local_cache {
                    if !existing.contains_key(&k) {
                        dst.insert(k, v);
                    }
                }
            });
        }
    });
    heads.extend(new_heads.into_inner().unwrap_or_else(|e| e.into_inner()));
    let mut ordered = results.into_inner().unwrap_or_else(|e| e.into_inner());
    ordered.sort_by_key(|(idx, _)| *idx);
    ordered.into_iter().map(|(_, tf)| tf).collect()
}

/// Run every frame. While the tab shows, read the threads' files when it opens and every
/// [`RESCAN_SECS`] after, on a thread of its own; show the answer when it comes. True when what
/// the tab draws changed. A fixture scene sets the files itself and never scans.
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
        let (answer, cache, waker) = (s.files.answer.clone(), s.files.cache.clone(), s.waker.clone());
        if std::thread::Builder::new()
            .name("loom-files".into())
            .spawn(move || {
                let mut heads = std::mem::take(&mut *cache.lock().unwrap_or_else(|e| e.into_inner()));
                let out = scan_jobs(&jobs, &mut heads);
                *cache.lock().unwrap_or_else(|e| e.into_inner()) = heads;
                *answer.lock().unwrap_or_else(|e| e.into_inner()) = Some((slug, out));
                let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if let Some(w) = w {
                    w();
                }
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
            let w = waker.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(w) = w {
                w();
            }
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
