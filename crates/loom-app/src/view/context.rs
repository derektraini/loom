//! The Context tab: the project library. Files you added and files threads produced, in one
//! list with origin badges.

use crate::state::{Confirm, ProjectView, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use loom_core::model::LibItem;
use rune::{El, FileDialogOptions, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit};
use std::path::PathBuf;

fn add(s: &mut UiState, paths: Vec<PathBuf>) {
    let Some(slug) = s.current.clone() else { return };
    if paths.is_empty() {
        return;
    }
    // A name clash comes back from the hub and opens the Replace prompt; nothing is overwritten first.
    s.confirm = Some(Confirm::Replace { slug: slug.clone(), paths: paths.clone(), names: Vec::new() });
    s.send(Command::AddLibrary { slug, paths, replace: false });
}

pub fn tab(s: &UiState, k: &Kit, v: &ProjectView) -> El {
    let add_files = Button::new("Add files")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .icon(&theme::PLUS)
        .on_press_tx(|_: &mut UiState, tx: &mut Tx| {
            tx.open_files(FileDialogOptions { title: "Add context".into(), ..Default::default() }, |s: &mut UiState, r, _| {
                if let Ok(Some(paths)) = r {
                    add(s, paths);
                }
            })
        })
        .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
        .key("context-add");
    let add_folder = Button::new("Add folder")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .icon(&theme::PLUS)
        .on_press_tx(|_: &mut UiState, tx: &mut Tx| {
            tx.open_folder(FileDialogOptions { title: "Add a folder".into(), ..Default::default() }, |s: &mut UiState, r, _| {
                if let Ok(Some(path)) = r {
                    add(s, vec![path]);
                }
            })
        })
        .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
        .key("context-add-folder");
    let head = row().w_full().px(12.0).pb(8.0).gap(6.0).center_y().child(theme::faint(k, loom_core::words::plural(v.library.len(), "item"))).child(spacer()).child(add_files).child(add_folder);

    let lib_dir = s.current.as_ref().map(|slug| s.home.join("projects").join(slug).join("library")).unwrap_or_default();
    let body = if v.library.is_empty() {
        col().key("context-empty").w_full().grow(1.0).center().padding(24.0).gap(6.0).child(crate::dither::loom_illustration(96.0, 60.0, k.c.text_faint)).child(text("No context yet").font(k.ty.ui_medium).color(k.c.text_base)).child(
            text("Add files or folders every thread should be able to read. Files threads produce show up here too. Drop files anywhere on this pane.").font(k.ty.small).color(k.c.text_muted).wrap().align(rune::Align::Center),
        )
    } else {
        let mut list = col().key("context-list").w_full().px(12.0).pb(16.0).gap(2.0);
        let mut items: Vec<&LibItem> = v.library.iter().collect();
        items.sort_by(|a, b| b.added.cmp(&a.added).then(a.path.cmp(&b.path)));
        for it in items {
            list = list.child(item(k, it, lib_dir.join(&it.path), s.current.clone().unwrap_or_default()));
        }
        k.scroll_bar(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(list))
    };
    col().key("context").w_full().grow(1.0).min_h(0.0).on_drop_files(|s: &mut UiState, files, _| add(s, files.to_vec())).child(super::todos::section(s, k, v)).child(head.pt(10.0)).child(body)
}

fn item(k: &Kit, it: &LibItem, abs: PathBuf, slug: String) -> El {
    let name = it.path.rsplit('/').next().unwrap_or(&it.path).to_owned();
    let folder = it.path.trim_start_matches("files/").trim_start_matches("artifacts/").rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default();
    let (badge, ink) = match &it.thread {
        Some(t) => (t.clone(), k.c.text_accent),
        None => ("You".to_owned(), k.c.text_muted),
    };
    let (open_path, reveal_path, id) = (abs.clone(), abs, it.id.clone());
    let sub = if folder.is_empty() { theme::bytes(it.size) } else { format!("{folder} · {}", theme::bytes(it.size)) };
    row()
        .key(format!("context-item:{}", it.id))
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .hover(k.c.hover)
        .hover_group()
        .child(rune::icon(&rune_kit::glyphs::FILE_TEXT, 16.0).color(k.c.icon_muted))
        .child(col().grow(1.0).shrink().gap(1.0).child(trunc::middle(text(name.clone()).font(k.ty.small).color(k.c.text_base), name.clone())).child(trunc::middle(theme::faint(k, sub.clone()), sub)))
        .child(theme::pill(k, badge, ink))
        .child(IconButton::new(&theme::REVEAL).variant(IconButtonVariant::GhostMuted).control_size(ControlSize::Small).label(format!("Open {name}")).help("Open").on_press_tx(move |s: &mut UiState, tx: &mut Tx| {
            if tx.open_path(&open_path).is_err() {
                s.toast("Could not open the file.");
            }
        })
        .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
        .key(format!("context-open:{}", it.id)))
        .child(IconButton::new(&rune_kit::glyphs::FOLDER).variant(IconButtonVariant::GhostMuted).control_size(ControlSize::Small).label(format!("Reveal {name} in Finder")).help("Reveal in Finder").on_press_tx(move |s: &mut UiState, tx: &mut Tx| {
            if tx.reveal_path(&reveal_path).is_err() {
                s.toast("Could not reveal the file.");
            }
        })
        .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
        .key(format!("context-reveal:{}", it.id)))
        .child(IconButton::new(&theme::TRASH).variant(IconButtonVariant::GhostMuted).control_size(ControlSize::Small).label(format!("Remove {name}")).help("Remove from library").on_press(move |s: &mut UiState| s.send(Command::RemoveLibrary { slug: slug.clone(), id: id.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("context-remove:{}", it.id)))
}
