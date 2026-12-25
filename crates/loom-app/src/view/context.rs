//! The Files tab's head and its first section, the library: files every thread can read, added
//! by you or kept from a thread. What each thread made follows (`files.rs`).

use super::files::{FILES_ROW_ESTIMATE, FileRow, FilesRow, ROW_PAD, Sub};
use crate::state::{Confirm, ProjectView, UiState};
use crate::theme;
use loom_core::hub::Command;
use loom_core::model::LibItem;
use rune::{El, FileDialogOptions, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use std::path::PathBuf;
use std::rc::Rc;

fn add(s: &mut UiState, paths: Vec<PathBuf>) {
    let Some(slug) = s.current.clone() else { return };
    if paths.is_empty() {
        return;
    }
    // A name clash comes back from the hub and opens the Replace prompt; nothing is overwritten first.
    s.confirm = Some(Confirm::Replace { slug: slug.clone(), paths: paths.clone(), names: Vec::new() });
    s.send(Command::AddLibrary { slug, paths, replace: false });
}

fn context_head(s: &UiState, k: &Kit) -> El {
    let add_files = Button::new("Add files").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).icon(&theme::PLUS)
        .on_press(|_: &mut UiState, tx: &mut Tx| tx.open_files(FileDialogOptions { title: "Add files".into(), ..Default::default() }, |s: &mut UiState, r, _| { if let Ok(Some(paths)) = r { add(s, paths); } }))
        .build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("context-add");
    let add_folder = Button::new("Add folder").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).icon(&theme::PLUS)
        .on_press(|_: &mut UiState, tx: &mut Tx| tx.open_folder(FileDialogOptions { title: "Add a folder".into(), ..Default::default() }, |s: &mut UiState, r, _| { if let Ok(Some(path)) = r { add(s, vec![path]); } }))
        .build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("context-add-folder");
    let mut search = rune_kit::TextInput::new(&s.files.query).label("Search files").placeholder("Search files").width(None);
    if !s.files.query.text.is_empty() { search = search.clear_button(); }
    let search = search.on_edit(|s: &mut UiState| &mut s.files.query).on_key(|s: &mut UiState, ev: &rune::KeyEvent, _: &mut Tx| {
        if ev.key == rune::Key::Escape && !s.files.query.text.is_empty() { s.files.query.clear(); s.files.content.clear(); s.files.content_for.clear(); true } else { false }
    }).build(k).key("files-search");
    row().w_full().px(theme::SHEET_PAD).pb(8.0).gap(6.0).center_y().child(col().grow(1.0).shrink().min_w(0.0).child(search)).child(add_files).child(add_folder)
}

/// Total visible files in the Files tab (pinned Lasting Principles + explicitly added library
/// items + filtered thread files), shared by the Overview tab label and Right Rail footer.
pub fn total_count(s: &UiState, slug: &str, v: &ProjectView) -> usize {
    v.principles.len() + v.library.len() + s.files.count_in(slug, v)
}

fn collect_rows(s: &UiState, v: &ProjectView, query: &str, lib_dir: &std::path::Path) -> (Vec<FilesRow>, usize) {
    let searching = !query.is_empty();
    let folded_query = loom_core::files::fold(query);
    let prin_indices: Vec<usize> = v
        .principles
        .iter()
        .enumerate()
        .filter(|(_, pv)| {
            let hay = loom_core::files::fold(&format!("{} {} {}", pv.entry.title, pv.display_path, pv.entry.digest));
            folded_query.split_whitespace().all(|w| hay.contains(w))
        })
        .map(|(idx, _)| idx)
        .collect();
    let mut lib_indices: Vec<usize> = v
        .library
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            let name = loom_core::files::fold(&it.path);
            folded_query.split_whitespace().all(|w| name.contains(w)) || (searching && s.files.content.contains_key(&lib_dir.join(&it.path)))
        })
        .map(|(idx, _)| idx)
        .collect();
    lib_indices.sort_by(|&a, &b| v.library[b].added.cmp(&v.library[a].added).then(v.library[a].path.cmp(&v.library[b].path)));
    let mut rows: Vec<FilesRow> = Vec::with_capacity(prin_indices.len() + lib_indices.len() + 8);
    if searching {
        rows.push(FilesRow::Count { total: 0 });
    }
    if !prin_indices.is_empty() {
        rows.push(FilesRow::PrinciplesHead { count: prin_indices.len() });
        for &prin_idx in &prin_indices {
            rows.push(FilesRow::PrincipleItem { prin_idx, id: v.principles[prin_idx].entry.id.clone() });
        }
    }
    if !lib_indices.is_empty() {
        rows.push(FilesRow::LibraryHead { count: lib_indices.len() });
        for &lib_idx in &lib_indices {
            rows.push(FilesRow::LibraryItem { lib_idx, id: v.library[lib_idx].id.clone() });
        }
    }
    let total_files = prin_indices.len() + lib_indices.len() + super::files::push_thread_rows(s, v, query, &mut rows);
    if searching && let Some(FilesRow::Count { total }) = rows.first_mut() {
        *total = total_files;
    }
    (rows, total_files)
}

fn context_list(k: &Kit, slug: &str, query: &str, lib_dir: PathBuf, rows: Vec<FilesRow>) -> El {
    let row_count = rows.len();
    let rows_rc = Rc::new(rows);
    let rows_k = Rc::clone(&rows_rc);
    let rows_b = Rc::clone(&rows_rc);
    let dark = k.dark;
    let slug_b = slug.to_owned();
    let query_b = query.to_owned();
    let kit_cell: std::cell::OnceCell<Kit> = std::cell::OnceCell::new();
    let list = col()
        .key("context-list")
        .w_full()
        .px(theme::SHEET_PAD - 8.0)
        .pb(16.0)
        .gap(2.0)
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            row_count,
            FILES_ROW_ESTIMATE,
            move |_s: &UiState, i: usize| rows_k[i].key(),
            move |s: &UiState, i: usize| {
                let k = kit_cell.get_or_init(|| theme::kit(dark));
                build_row(s, k, &slug_b, &query_b, &lib_dir, &rows_b[i])
            },
        )
        .virtual_rows_version((slug, query, &*rows_rc));
    k.scroll_bar(col().key("context-scroll").w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(list))
}

pub fn tab(s: &UiState, k: &Kit, v: &ProjectView) -> El {
    let head = context_head(s, k);
    let query = s.files.query.text.trim().to_owned();
    let searching = !query.is_empty();
    let slug = s.current.clone().unwrap_or_default();
    let lib_dir = s.current.as_ref().map(|sl| s.home.join("projects").join(sl).join("library")).unwrap_or_default();
    let (rows, total_files) = collect_rows(s, v, &query, &lib_dir);
    let body = if total_files == 0 {
        let (title, words) = if searching {
            ("No files match".to_owned(), format!("No file name or text matches “{query}”."))
        } else {
            ("No files yet".to_owned(), "Add files or folders every thread should read. What the threads make shows here too: a research thread's documents, and a code thread's changed and new files. Drop files anywhere on this tab.".to_owned())
        };
        let clear_btn = searching.then(|| {
            Button::new("Clear search").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(|s: &mut UiState, tx: &mut Tx| {
                s.files.query.clear(); s.files.content.clear(); s.files.content_for.clear(); tx.focus("files-search", false);
            }).build(k).press_scale(theme::motion::PRESS_SCALE).key("files-search-clear")
        });
        col().key("context-empty").w_full().grow(1.0).center().padding(24.0).gap(6.0).child(crate::scope::empty_scope(96.0, 60.0, k.c.text_faint)).child(text(title).font(k.ty.ui_medium).color(k.c.text_base)).child(text(words).font(k.ty.caption()).color(k.c.text_muted).wrap().align(rune::Align::Center).max_w(440.0)).children(clear_btn.map(|b| row().pt(4.0).child(b)))
    } else {
        context_list(k, &slug, &query, lib_dir, rows)
    };
    col().key("context").w_full().grow(1.0).min_h(0.0).on_drop_files(|s: &mut UiState, files, _| add(s, files.to_vec())).child(head.pt(10.0)).child(body)
}

fn build_row(s: &UiState, k: &Kit, slug: &str, query: &str, lib_dir: &std::path::Path, row_spec: &FilesRow) -> El {
    let Some(v) = s.view() else { return col() };
    match row_spec {
        FilesRow::Count { total } => row()
            .key("files-count-row")
            .w_full()
            .px(8.0)
            .pb(4.0)
            .child(theme::faint(k, if *total == 1 { format!("1 file matches “{query}”") } else { format!("{} match “{query}”", loom_core::words::plural(*total, "file")) }).key("files-count")),
        FilesRow::PrinciplesHead { count } => row()
            .key("files-principles:head")
            .w_full()
            .px(ROW_PAD)
            .pt(4.0)
            .pb(4.0)
            .gap(8.0)
            .center_y()
            .role("heading")
            .child(text("Lasting principles").font(k.ty.ui_medium).color(k.c.text_base))
            .child(theme::tech(k, loom_core::words::number(*count)))
            .child(spacer())
            .child(theme::faint(k, "Pinned constitutional docs")),
        FilesRow::PrincipleItem { prin_idx, .. } => match v.principles.get(*prin_idx) {
            Some(pv) => principle_item(s, k, pv),
            None => col(),
        },
        FilesRow::LibraryHead { count } => row()
            .key("files-library:head")
            .w_full()
            .px(ROW_PAD)
            .pt(4.0)
            .pb(4.0)
            .gap(8.0)
            .center_y()
            .role("heading")
            .child(text("Library").font(k.ty.ui_medium).color(k.c.text_base))
            .child(theme::tech(k, loom_core::words::number(*count)))
            .child(spacer())
            .child(theme::faint(k, "Every thread can read these")),
        FilesRow::LibraryItem { lib_idx, .. } => match v.library.get(*lib_idx) {
            Some(it) => item(s, k, it, lib_dir.join(&it.path), slug.to_owned()),
            None => col(),
        },
        FilesRow::ThreadHead { thread_idx, count, .. } => match v.threads.get(*thread_idx) {
            Some(t) => super::files::thread_head(k, t, *count),
            None => col(),
        },
        FilesRow::ThreadFile { scan_idx, file_idx, tid, .. } => super::files::thread_file_row(s, k, slug, *scan_idx, *file_idx, tid),
        FilesRow::ThreadMore { tid, total } => super::files::thread_more(k, tid, *total),
    }
}

/// A library row: the same file row as a thread's, with Remove beside Reveal on hover. Its
/// second line is its size, then where it came from ("from <the thread's title>", or the id of
/// a thread that is gone) or its folder.
fn item(s: &UiState, k: &Kit, it: &LibItem, abs: PathBuf, slug: String) -> El {
    let name = it.path.rsplit('/').next().unwrap_or(&it.path).to_owned();
    // `files/<folder>/<name>` for what you added; `artifacts/<thread>/<folder>/<name>` for what a thread kept.
    let rest = it.path.strip_prefix("files/").or_else(|| it.path.strip_prefix("artifacts/").and_then(|p| p.split_once('/').map(|(_, r)| r))).unwrap_or(&it.path);
    let folder = rest.rsplit_once('/').map(|(d, _)| d).unwrap_or_default();
    let mut sub = Sub::default().tech(&loom_core::principles::human_bytes(it.size));
    if it.versions.len() > 1 {
        sub = sub.then().tech(&loom_core::words::plural(it.versions.len(), "version"));
    }
    if let Some(t) = &it.thread {
        sub = match s.thread(t) {
            Some(th) => sub.then().word(&format!("from {}", th.title)),
            None => sub.then().word("from ").tech(t),
        };
    }
    let id = it.id.clone();
    let remove = theme::icon_button(k, &theme::TRASH, format!("Remove {name}")).help("Remove from library").row().on_press(move |s: &mut UiState| s.send(Command::RemoveLibrary { slug: slug.clone(), id: id.clone() })).build().key(format!("context-remove:{}", it.id));
    super::files::file_row(s, k, FileRow {
        key: format!("context-item:{}", it.id),
        abs,
        file_name: name.clone(),
        lead: name,
        sub: sub.folder(folder),
        help: rest.to_owned(),
        deleted: false,
        reveal_key: format!("context-reveal:{}", it.id),
        remove: Some(remove),
        tid_hint: it.thread.clone(),
    })
}

/// Pinned Lasting Principle row inside Overview › Files (1-click reading + Reveal in Finder).
fn principle_item(s: &UiState, k: &Kit, pv: &loom_core::principles::PrincipleView) -> El {
    let e = &pv.entry;
    let abs = PathBuf::from(&pv.abs_path);
    let file_name = pv.display_path.rsplit('/').next().unwrap_or(&pv.display_path).to_owned();
    let bytes = if pv.current_bytes > 0 { pv.current_bytes } else { e.full_bytes };
    let mut sub = Sub::default().tech(&loom_core::principles::human_bytes(bytes));
    if !e.digest.is_empty() {
        sub = sub.then().tech(&format!("{} digest", loom_core::principles::human_bytes(e.digest.len() as u64)));
    }
    if pv.stale {
        sub = sub.then().word("changed on disk");
    }
    super::files::file_row(s, k, FileRow {
        key: format!("context-principle:{}", e.id),
        abs,
        file_name,
        lead: e.title.clone(),
        sub: sub.folder(&pv.display_path),
        help: format!("{} — {}", pv.display_path, e.digest),
        deleted: pv.missing,
        reveal_key: format!("context-principle-reveal:{}", e.id),
        remove: None,
        tid_hint: None,
    })
}
