//! The prompt library in the UI: the library button on both composers, the fuzzy picker they
//! open (Cmd+P, or the button), and the prompt manager (in the picker and in Settings > Prompts).
//!
//! Choosing a prompt inserts its body into the composer the picker was opened from, at the
//! caret, and sends nothing. Opened from the keyboard the picker appears at once (no animation);
//! opened by the button it uses the popover entrance.

use crate::state::UiState;
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use loom_core::prompts::{self, Prompt};
use rune::{Align, El, Icon, Key, KeyEvent, ScrollSpec, Side, TextEdit, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, SegmentedControl, TextArea, TextInput};

/// The library button's icon: an open book.
pub static BOOK: Icon = Icon {
    name: "loom-book",
    view: 16.0,
    body: r#"<path d="M8 4.6C6.8 3.7 5 3.4 2.8 3.6V12C5 11.8 6.8 12.1 8 13M8 4.6C9.2 3.7 11 3.4 13.2 3.6V12C11 11.8 9.2 12.1 8 13M8 4.6V13" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

/// The shortcut that opens the picker from either composer.
pub const SHORTCUT: &str = "Cmd+P";

/// Which composer the picker was opened from (and inserts into).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Coordinator,
    Thread,
}

impl Target {
    pub fn anchor(self) -> &'static str {
        match self {
            Target::Coordinator => "composer",
            Target::Thread => "thread-composer",
        }
    }
    pub fn input(self) -> &'static str {
        match self {
            Target::Coordinator => "composer-input",
            Target::Thread => "thread-composer-input",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picker {
    pub target: Target,
    /// The highlighted row, an index into the ranked matches.
    pub sel: usize,
    /// Opened from the keyboard: shown at once, with no entrance.
    pub instant: bool,
}

/// Where the add / edit form is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormHost {
    Picker,
    Settings,
}

/// The add / edit form: one at a time, in the picker or in Settings.
#[derive(Clone, Debug, Default)]
pub struct PromptForm {
    pub open: Option<FormHost>,
    /// Empty for a new prompt.
    pub id: String,
    /// Saved to the global library (all projects) rather than this project's.
    pub global: bool,
    /// The scope the edited prompt was in (a scope change moves it).
    pub was_global: bool,
    pub name: TextEdit,
    pub description: TextEdit,
    pub body: TextEdit,
}

/// Every prompt the picker offers: this project's first, then the global ones. The flag is
/// `true` for a global prompt.
pub fn entries(s: &UiState) -> (Vec<Prompt>, Vec<bool>, usize) {
    let project: Vec<Prompt> = s.view().map(|v| v.prompts.clone()).unwrap_or_default();
    let n = project.len();
    let mut all = project;
    all.extend(s.prompts_global.iter().cloned());
    let global = (0..all.len()).map(|i| i >= n).collect();
    (all, global, n)
}

/// The picker's matches for its query, best first: (prompt, is global).
pub fn ranked(s: &UiState) -> Vec<(Prompt, bool)> {
    let (all, global, n) = entries(s);
    prompts::rank(&s.picker_query.text, &all, n).into_iter().map(|i| (all[i].clone(), global[i])).collect()
}

/// Open the picker for a composer. From the keyboard it shows at once; from the button it
/// animates in with the popover token.
pub fn open(s: &mut UiState, target: Target, keyboard: bool, tx: &mut Tx) {
    if keyboard {
        tx.instant();
    }
    if s.project().is_none() {
        return;
    }
    s.picker = Some(Picker { target, sel: 0, instant: keyboard });
    s.picker_query = TextEdit::new("");
    if s.prompt_form.open == Some(FormHost::Picker) {
        s.prompt_form.open = None;
    }
    tx.focus_when_shown("picker-search", false);
}

/// Toggle from the keyboard: Cmd+P opens, and closes an open picker.
pub fn toggle_from_keyboard(s: &mut UiState, target: Target, tx: &mut Tx) {
    if s.picker.is_some() {
        tx.instant();
        close(s, tx);
    } else {
        open(s, target, true, tx);
    }
}

pub fn close(s: &mut UiState, tx: &mut Tx) {
    if let Some(p) = s.picker.take() {
        tx.focus(p.target.input(), false);
    }
    if s.prompt_form.open == Some(FormHost::Picker) {
        s.prompt_form.open = None;
    }
}

/// Insert the chosen prompt into the composer the picker came from. Nothing is sent.
pub fn choose(s: &mut UiState, body: &str, tx: &mut Tx) {
    let Some(p) = s.picker.take() else { return };
    let edit = match p.target {
        Target::Coordinator => &mut s.draft,
        Target::Thread => &mut s.thread_draft,
    };
    edit.insert(body);
    tx.focus(p.target.input(), false);
}

fn choose_selected(s: &mut UiState, tx: &mut Tx) {
    let list = ranked(s);
    let Some(sel) = s.picker.as_ref().map(|p| p.sel) else { return };
    if let Some((p, _)) = list.get(sel.min(list.len().saturating_sub(1))) {
        let body = p.body.clone();
        choose(s, &body, tx);
    }
}

fn move_sel(s: &mut UiState, delta: i32) {
    let n = ranked(s).len();
    if let Some(p) = s.picker.as_mut() {
        if n == 0 {
            p.sel = 0;
        } else {
            p.sel = (p.sel as i32 + delta).rem_euclid(n as i32) as usize;
        }
    }
}

/// The library button for a composer's accessory row.
pub fn library_button(k: &Kit, target: Target, disabled: bool) -> El {
    let key = match target {
        Target::Coordinator => "composer-library",
        Target::Thread => "thread-composer-library",
    };
    IconButton::new(&BOOK)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label("Prompt library")
        .help(format!("Prompt library ({SHORTCUT})"))
        .disabled(disabled)
        .on_press_tx(move |s: &mut UiState, tx: &mut Tx| {
            if s.picker.as_ref().is_some_and(|p| p.target == target) {
                close(s, tx);
            } else {
                open(s, target, false, tx);
            }
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(key)
}

/// Start the form: a new prompt (`None`) or an existing one to edit.
pub fn begin_form(s: &mut UiState, host: FormHost, existing: Option<(&Prompt, bool)>) {
    s.prompt_form = match existing {
        Some((p, global)) => PromptForm { open: Some(host), id: p.id.clone(), global, was_global: global, name: TextEdit::new(p.name.clone()), description: TextEdit::new(p.description.clone()), body: TextEdit::new(p.body.clone()) },
        None => PromptForm { open: Some(host), ..PromptForm::default() },
    };
}

fn save_form(s: &mut UiState) {
    let f = s.prompt_form.clone();
    let Some(slug) = s.current.clone() else { return };
    let candidate = Prompt { id: String::new(), name: f.name.text.clone(), body: f.body.text.clone(), description: f.description.text.clone() };
    if candidate.cleaned().is_none() {
        return;
    }
    let scope = |global: bool| if global { None } else { Some(slug.clone()) };
    let moved = !f.id.is_empty() && f.global != f.was_global;
    // Saved first, then (for a scope change) removed from where it was: never lost in between.
    s.send(Command::SavePrompt { slug: scope(f.global), prompt: Prompt { id: if moved { String::new() } else { f.id.clone() }, ..candidate } });
    if moved {
        s.send(Command::DeletePrompt { slug: scope(f.was_global), id: f.id.clone() });
    }
    s.prompt_form.open = None;
}

fn delete(s: &mut UiState, id: &str, global: bool) {
    let slug = if global { None } else { s.current.clone() };
    if !global && slug.is_none() {
        return;
    }
    s.send(Command::DeletePrompt { slug, id: id.to_owned() });
}

/// The add / edit form, wherever it is open.
pub fn form(s: &UiState, k: &Kit) -> El {
    let f = &s.prompt_form;
    let can_save = !f.name.text.trim().is_empty() && !f.body.text.trim().is_empty();
    let scope = SegmentedControl::new(&["This project", "All projects"], Some(if f.global { 1 } else { 0 }))
        .label("Saved for")
        .fit()
        .on_pick(|s: &mut UiState, i, _| s.prompt_form.global = i == 1)
        .build(k)
        .key("prompt-form-scope");
    col()
        .key("prompt-form")
        .w_full()
        .gap(8.0)
        .padding(12.0)
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .role("group")
        .label(if f.id.is_empty() { "New prompt" } else { "Edit prompt" })
        .child(row().w_full().center_y().child(text(if f.id.is_empty() { "New prompt" } else { "Edit prompt" }).font(k.ty.ui_medium).color(k.c.text_base)).child(spacer()).child(scope))
        .child(TextInput::new(&f.name).label("Prompt name").placeholder("Name").width(None).on_edit(|s: &mut UiState| &mut s.prompt_form.name).build(k).key("prompt-form-name"))
        .child(TextInput::new(&f.description).label("Prompt description").placeholder("One-line description (optional)").width(None).on_edit(|s: &mut UiState| &mut s.prompt_form.description).build(k).key("prompt-form-desc"))
        .child(TextArea::new(&f.body).label("Prompt text").placeholder("The text inserted into the composer").width(None).rows(5).max_height(200.0).scroll_bar(true).on_edit(|s: &mut UiState| &mut s.prompt_form.body).build(k).key("prompt-form-body"))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .child(Button::new("Cancel").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(|s: &mut UiState| s.prompt_form.open = None).build(k).press_scale(theme::motion::PRESS_SCALE).key("prompt-form-cancel"))
                .child(Button::new(if f.id.is_empty() { "Save prompt" } else { "Save changes" }).variant(ButtonVariant::Contrast).control_size(ControlSize::Small).disabled(!can_save).on_press(save_form).build(k).press_scale(theme::motion::PRESS_SCALE).key("prompt-form-save")),
        )
}

fn scope_pill(k: &Kit, global: bool) -> El {
    theme::pill(k, if global { "All projects" } else { "This project" }, if global { k.c.text_muted } else { k.c.text_accent })
}

/// The picker over the composer it was opened from.
pub fn picker(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let Some(p) = &s.picker else { return };
    let list = ranked(s);
    let sel = p.sel.min(list.len().saturating_sub(1));
    let search = TextInput::new(&s.picker_query)
        .label("Search prompts")
        .placeholder("Search saved prompts")
        .leading_icon(&rune_kit::glyphs::SEARCH)
        .plain()
        .width(None)
        .on_edit(|s: &mut UiState| &mut s.picker_query)
        .on_change(|s: &mut UiState, _: &mut Tx| {
            if let Some(p) = s.picker.as_mut() {
                p.sel = 0;
            }
        })
        .on_submit(|s: &mut UiState, tx: &mut Tx| choose_selected(s, tx))
        .on_key(|s: &mut UiState, ev: &KeyEvent, tx: &mut Tx| {
            tx.instant();
            match ev.key {
                Key::Down => move_sel(s, 1),
                Key::Up => move_sel(s, -1),
                Key::Escape => close(s, tx),
                _ if ev.is_command('p') => close(s, tx),
                _ => return false,
            }
            true
        })
        .build(k)
        .key("picker-search");
    let new_btn = Button::new("New prompt")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .icon(&theme::PLUS)
        .on_press_tx(|s: &mut UiState, tx: &mut Tx| {
            begin_form(s, FormHost::Picker, None);
            tx.focus_when_shown("prompt-form-name", false);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("picker-new");
    let head = row().w_full().px(10.0).py(6.0).gap(6.0).center_y().border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak).child(col().grow(1.0).shrink().child(search)).child(new_btn);

    let mut body = col().key("picker-list").w_full().py(4.0).role("listbox").label("Saved prompts");
    if s.prompt_form.open == Some(FormHost::Picker) {
        body = col().w_full().padding(8.0).child(form(s, k));
    } else if list.is_empty() {
        let none = entries(s).0.is_empty();
        body = body.child(
            col()
                .key("picker-empty")
                .w_full()
                .padding(18.0)
                .gap(4.0)
                .items_center()
                .child(text(if none { "No saved prompts yet" } else { "No prompts match" }).font(k.ty.ui_medium).color(k.c.text_base))
                .child(theme::faint(k, if none { "Save one with New prompt; it is inserted here without sending." } else { "Every word of the search has to appear in a prompt's name, description or text." }).wrap().align(Align::Center)),
        );
    } else {
        for (i, (pr, global)) in list.iter().enumerate() {
            let selected = i == sel;
            let (body_text, id_e, id_d, pe, gd) = (pr.body.clone(), pr.id.clone(), pr.id.clone(), pr.clone(), *global);
            let preview = if pr.description.is_empty() { pr.body.replace('\n', " ") } else { pr.description.clone() };
            let edit = IconButton::new(&EDIT)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label(format!("Edit {}", pr.name))
                .on_press_tx(move |s: &mut UiState, tx: &mut Tx| {
                    begin_form(s, FormHost::Picker, Some((&pe, gd)));
                    tx.focus_when_shown("prompt-form-name", false);
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key(format!("picker-edit:{id_e}"));
            let del = IconButton::new(&theme::TRASH).variant(IconButtonVariant::GhostMuted).control_size(ControlSize::Small).label(format!("Delete {}", pr.name)).on_press(move |s: &mut UiState| delete(s, &id_d, gd)).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("picker-delete:{}", pr.id));
            let item = row()
                .key(format!("picker-item:{}", pr.id))
                .w_full()
                .px(10.0)
                .py(7.0)
                .gap(8.0)
                .center_y()
                .radius(k.radius.md)
                .fill(if selected { k.c.layer_02 } else { rune::Color::TRANSPARENT })
                .hover(k.c.hover)
                .hover_group()
                .role("option")
                .label(pr.name.clone())
                .description(preview.clone())
                .checked(selected)
                .on_press_tx(move |s: &mut UiState, tx: &mut Tx| choose(s, &body_text, tx))
                .child(col().grow(1.0).shrink().gap(1.0).child(trunc::end(text(pr.name.clone()).font(k.ty.small_medium).color(k.c.text_base), pr.name.clone())).child(trunc::end(theme::faint(k, preview.clone()), preview)))
                .child(scope_pill(k, *global))
                .child(row().gap(2.0).group_opacity(if selected { 1.0 } else { 0.0 }, 1.0).child(edit).child(del));
            body = body.child(col().w_full().px(4.0).child(item));
        }
    }
    let foot = row()
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(trunc::end(theme::faint(k, "Up and Down move · Enter inserts without sending · Esc closes"), "Up and Down move · Enter inserts without sending · Esc closes").grow(1.0).shrink())
        .child(theme::faint(k, loom_core::words::plural(list.len(), "prompt")).nowrap().key("picker-count"));
    let panel = col()
        .key("picker")
        .w(460.0)
        .max_h(420.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.alpha(k.c.std_border, 0.5))
        .clip_rounded(k.radius.lg)
        .role("dialog")
        .label("Prompt library")
        .modal(true, |s: &mut UiState| s.picker = None)
        .anchored(p.target.anchor(), Side::Top, Align::Start, 8.0)
        .child(head)
        .child(col().w_full().shrink().min_h(0.0).scroll(ScrollSpec::default()).child(body))
        .child(foot);
    let panel = k.elevate(panel, &k.elevation.md);
    // Keyboard-opened: no entrance at all. Button-opened: the popover token.
    layer.push(if p.instant { panel } else { theme::motion::appear(panel, theme::motion::POPOVER) });
}

/// A pencil, for Edit.
pub static EDIT: Icon = Icon {
    name: "loom-edit",
    view: 16.0,
    body: r#"<path d="M10.2 3.6L12.4 5.8L6 12.2L3.5 12.5L3.8 10L10.2 3.6Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/>"#,
};

/// Settings > Prompts: both libraries, with add, edit and delete.
pub fn manager(s: &UiState, k: &Kit) -> El {
    let project: Vec<Prompt> = s.view().map(|v| v.prompts.clone()).unwrap_or_default();
    let new_btn = Button::new("New prompt")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .icon(&theme::PLUS)
        .on_press_tx(|s: &mut UiState, tx: &mut Tx| {
            begin_form(s, FormHost::Settings, None);
            tx.focus_when_shown("prompt-form-name", false);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("settings-prompt-new");
    let mut c = col()
        .key("settings-prompts")
        .w_full()
        .gap(10.0)
        .child(row().w_full().center_y().gap(8.0).child(col().grow(1.0).shrink().gap(3.0).child(text("Prompt library").font(k.ty.body_medium).color(k.c.text_base)).child(text(format!("Saved prompts open from the library button on either composer, or {SHORTCUT}. Choosing one inserts it without sending.")).font(k.ty.small).color(k.c.text_muted).wrap())).child(new_btn));
    if s.prompt_form.open == Some(FormHost::Settings) {
        c = c.child(form(s, k));
    }
    for (title, items, global) in [("This project", &project, false), ("All projects", &s.prompts_global, true)] {
        let mut group = col().key(if global { "settings-prompts-global" } else { "settings-prompts-project" }).w_full().gap(4.0).child(text(title).font(k.ty.small_medium).color(k.c.text_muted).pt(4.0));
        if items.is_empty() {
            group = group.child(theme::faint(k, if global { "No prompts saved for every project." } else { "No prompts saved for this project." }).py(6.0));
        }
        for pr in items.iter() {
            let (pe, id) = (pr.clone(), pr.id.clone());
            let preview = if pr.description.is_empty() { pr.body.replace('\n', " ") } else { pr.description.clone() };
            group = group.child(
                row()
                    .key(format!("settings-prompt:{}", pr.id))
                    .w_full()
                    .px(12.0)
                    .py(8.0)
                    .gap(8.0)
                    .center_y()
                    .radius(k.radius.md)
                    .fill(k.c.layer_01)
                    .border(1.0, k.c.border_weak)
                    .role("group")
                    .label(pr.name.clone())
                    .child(col().grow(1.0).shrink().gap(2.0).child(trunc::end(text(pr.name.clone()).font(k.ty.ui_medium).color(k.c.text_base), pr.name.clone())).child(trunc::end(theme::faint(k, preview.clone()), preview)))
                    .child(
                        IconButton::new(&EDIT)
                            .variant(IconButtonVariant::GhostMuted)
                            .control_size(ControlSize::Small)
                            .label(format!("Edit {}", pr.name))
                            .on_press_tx(move |s: &mut UiState, tx: &mut Tx| {
                                begin_form(s, FormHost::Settings, Some((&pe, global)));
                                tx.focus_when_shown("prompt-form-name", false);
                            })
                            .build(k)
                            .press_scale(theme::motion::PRESS_SCALE)
                            .key(format!("settings-prompt-edit:{}", pr.id)),
                    )
                    .child(IconButton::new(&theme::TRASH).variant(IconButtonVariant::GhostMuted).control_size(ControlSize::Small).label(format!("Delete {}", pr.name)).on_press(move |s: &mut UiState| delete(s, &id, global)).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("settings-prompt-delete:{}", pr.id))),
            );
        }
        c = c.child(group);
    }
    c
}
