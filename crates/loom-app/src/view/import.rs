//! Session import (Q3): the "Import session" list opened from the Overview, and what an imported
//! thread says about itself (where it works, what Loom will and will not do there, read-only).

use crate::state::UiState;
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use loom_core::model::*;
use rune::{El, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Dialog, Kit, TextArea};

/// The import list as the hub last sent it.
#[derive(Clone, Debug, Default)]
pub struct ImportList {
    pub rows: Vec<ImportRow>,
    pub loading: bool,
    /// The hub has answered at least once (an empty list then means "none found").
    pub loaded: bool,
}

pub fn on_imports(s: &mut UiState, slug: String, rows: Vec<ImportRow>, loading: bool) {
    let v = s.views.entry(slug.clone()).or_default();
    v.imports = ImportList { rows, loading, loaded: v.imports.loaded || !loading };
    // The session just imported is a thread now: open it and close the list.
    if let Some(sid) = s.import_pending.clone() {
        let found = s.views.get(&slug).and_then(|v| v.threads.iter().find(|t| t.imported.as_ref().is_some_and(|i| i.session_id == sid))).map(|t| t.id.clone());
        if let Some(tid) = found.filter(|_| s.current.as_deref() == Some(slug.as_str())) {
            s.import_pending = None;
            s.import_open = false;
            s.open_thread(&tid);
        }
    }
}

/// Open the list and ask the hub to read the stores (off its own thread).
pub fn open(s: &mut UiState) {
    s.import_open = true;
    if let Some(slug) = s.current.clone() {
        s.send(Command::ListImports { slug });
    }
}

fn close(s: &mut UiState) {
    s.import_open = false;
}

/// The Overview's entry point, above the thread groups.
pub fn entry(_s: &UiState, k: &Kit) -> El {
    row()
        .key("overview-import-row")
        .w_full()
        .px(12.0)
        .pb(8.0)
        .gap(8.0)
        .center_y()
        .child(Button::new("Import session").variant(ButtonVariant::Outline).control_size(ControlSize::Small).icon(&theme::PLUS).help("Continue a session you started in the claude or pi CLI, as a thread of this project").on_press(open).build(k).press_scale(theme::motion::PRESS_SCALE).key("overview-import"))
        .child(trunc::end(theme::faint(k, "Bring in work you started in the claude or pi CLI"), "Bring in work you started in the claude or pi CLI").grow(1.0).shrink())
}

/// "3 h ago", "just now".
fn active(now: i64, then: i64) -> String {
    if now - then < 60 { "active just now".to_owned() } else { format!("active {} ago", theme::age(now, then)) }
}

fn row_el(s: &UiState, k: &Kit, r: &ImportRow, now: i64) -> El {
    let key = format!("import-row:{}", r.session_id);
    let (slug, provider, sid, file) = (s.current.clone().unwrap_or_default(), r.provider.clone(), r.session_id.clone(), r.file.clone());
    let pending = s.import_pending.as_deref() == Some(r.session_id.as_str());
    let action = Button::new(if r.resumable { "Import" } else { "Import read-only" })
        .variant(if r.resumable { ButtonVariant::Contrast } else { ButtonVariant::Outline })
        .control_size(ControlSize::Small)
        .disabled(pending || s.import_pending.is_some())
        .help(if r.resumable { format!("A thread bound to this {} session; your next message resumes it. Nothing is sent now.", r.provider) } else { "Shows the transcript; it cannot be sent to. You can continue it as a new thread.".to_owned() })
        .on_press(move |s: &mut UiState| {
            s.import_pending = Some(sid.clone());
            s.send(Command::ImportSession { slug: slug.clone(), provider: provider.clone(), session_id: sid.clone(), file: std::path::PathBuf::from(&file) });
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("{key}:import"));
    let kind_ink = if r.resumable { k.c.text_muted } else { k.c.warning.icon };
    let mut kind = r.kind.clone();
    if let Some(c) = kind.get_mut(0..1) {
        c.make_ascii_uppercase();
    }
    let facts = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(theme::pill(k, r.provider.clone(), if r.provider == "pi" { k.c.info.icon } else { k.c.text_accent }).key(format!("{key}:provider")))
        .child(text(kind.clone()).key(format!("{key}:kind")).font(k.ty.text_xsmall_medium).color(kind_ink))
        .child(theme::faint(k, active(now, r.last_active)).key(format!("{key}:active")));
    // The folder relative to the project's repositories ("~" outside them). The absolute path
    // is said only in the folder-difference warning, cut in the middle.
    let roots = s.project().map(trunc::project_roots).unwrap_or_default();
    let shown = trunc::display_path(&r.cwd, &roots, &trunc::home(s.fixture));
    let mut place = col().w_full().gap(3.0).child(trunc::middle(text(shown.clone()).key(format!("{key}:dir")).font(k.ty.mono).color(k.c.text_muted), r.cwd.clone()).w_full());
    if r.differs {
        place = place.child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(text(format!("differs from the project folder ({}):", r.place)).key(format!("{key}:differs")).font(k.ty.text_xsmall).color(k.c.warning.icon).nowrap())
                .child(trunc::middle(text(r.cwd.clone()).key(format!("{key}:abs")).font(k.ty.mono).color(k.c.warning.icon), r.cwd.clone()).grow(1.0).shrink()),
        );
    }
    let label = format!(
        "{}. {}, {}, {}, in {}{}",
        r.first_prompt,
        r.provider,
        kind,
        active(now, r.last_active),
        shown,
        if r.differs { format!(", which differs from the project folder ({}): {}", r.place, r.cwd) } else { String::new() }
    );
    theme::card(k)
        .key(key.clone())
        .role("group")
        .label(label)
        .child(
            row()
                .w_full()
                .px(12.0)
                .pt(10.0)
                .gap(10.0)
                .child(trunc::end(text(r.first_prompt.clone()).key(format!("{key}:prompt")).font(k.ty.ui).color(k.c.text_base), r.first_prompt.clone()).grow(1.0).shrink())
                .child(action),
        )
        .child(col().w_full().px(12.0).pt(6.0).pb(10.0).gap(5.0).child(facts).child(place))
}

/// The Import session list (a dialog over the window).
pub fn dialog(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    if !s.import_open {
        return;
    }
    let Some(v) = s.view() else { return };
    let now = s.now();
    let list = &v.imports;
    let mut body = col().key("import-list").w_full().px(16.0).pb(16.0).gap(10.0);
    if list.loading && list.rows.is_empty() {
        body = body.child(row().key("import-loading").w_full().py(18.0).gap(10.0).center_y().child(crate::dither::field(super::thread::live_frame(s), k.c.text_muted, k.c.text_accent)).child(theme::muted(k, "Reading the CLI session stores…")));
    } else if list.rows.is_empty() {
        body = body.child(
            col().key("import-empty").w_full().py(18.0).gap(6.0).center().child(crate::dither::loom_illustration(96.0, 60.0, k.c.text_faint)).child(text("No CLI sessions for this project's repositories").font(k.ty.ui_medium).color(k.c.text_base)).child(
                text("Sessions you start with claude or pi in one of the project's repositories (its folder, a subfolder or a linked worktree) appear here. Sessions already in Loom are not listed.").font(k.ty.small).color(k.c.text_muted).wrap().align(rune::Align::Center),
            ),
        );
    } else {
        let mut rows = col().w_full().gap(8.0).role("list").label("CLI sessions, newest first");
        for (i, r) in list.rows.iter().enumerate() {
            rows = rows.child(theme::motion::appear(row_el(s, k, r, now), theme::motion::CARD).enter_delay(theme::motion::stagger(i)));
        }
        body = body.child(k.scroll_bar(col().w_full().max_h(540.0).min_h(0.0).scroll(ScrollSpec::default()).child(rows)));
    }
    if s.import_pending.is_some() {
        body = body.child(row().key("import-reading").w_full().gap(10.0).center_y().child(crate::dither::field(super::thread::live_frame(s), k.c.text_muted, k.c.text_accent)).child(theme::muted(k, "Reading the session record…")));
    }
    body = body.child(
        text("Importing reads the CLI's own record and sends nothing. A resumable session continues in place through the CLI's resume when you next send a message: the same session, not a copy. Loom never changes the record itself.")
            .key("import-note")
            .font(k.ty.text_xsmall)
            .color(k.c.text_faint)
            .wrap(),
    );
    body = body.child(row().w_full().child(spacer()).child(Button::new("Close").variant(ButtonVariant::Ghost).on_press(close).build(k).press_scale(theme::motion::PRESS_SCALE).key("import-close")));
    Dialog::new("import", "Import session").description("claude and pi sessions in this project's repositories, newest first").open(true).width(640.0).fit().on_close(close).child(body).build(k, layer);
}

/// What an imported thread says under its header: where it works and what Loom does there; for
/// a read-only import, why, and "Continue as new thread".
pub fn thread_note(s: &UiState, k: &Kit, t: &ThreadMeta) -> Option<El> {
    let i = t.imported.as_ref()?;
    let slug = s.current.clone().unwrap_or_default();
    let project_dir = t.repo.as_deref().and_then(|r| s.project().and_then(|p| p.repo(r))).map(|r| r.path.clone()).unwrap_or_default();
    let differs = !project_dir.is_empty() && project_dir != t.cwd;
    let short = i.session_id.chars().take(8).collect::<String>();
    let mut c = col().key("thread-imported").w_full().px(14.0).pb(8.0).gap(6.0);
    if i.read_only {
        let tid = t.id.clone();
        let preparing = s.handoff_preparing(&t.id);
        let to = s.project().map(|p| p.threads.provider.clone()).unwrap_or_else(|| "claude".into());
        let button = Button::new("Continue as new thread")
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Small)
            .disabled(preparing)
            .help(format!("A fresh {to} thread whose first message carries a handoff packet: a summary of this transcript and its last turns"))
            .on_press(move |s: &mut UiState| s.send(Command::ContinueImport { slug: slug.clone(), tid: tid.clone() }))
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key("thread-continue-import");
        c = c.child(theme::banner(k, k.c.warning.icon, format!("Read-only import of the {} CLI session {short}: {}. It cannot be sent messages here.", i.provider, i.note), None).key("thread-readonly"));
        c = c.child(row().w_full().gap(10.0).center_y().child(button).child(theme::faint(k, format!("A fresh {to} thread, briefed with a handoff packet built from this transcript.")).wrap().grow(1.0).shrink()));
    } else {
        let mut words = format!("Imported from the {} CLI session {short}, resumed in place: your messages continue that same session.", i.provider);
        let roots = s.project().map(trunc::project_roots).unwrap_or_default();
        words.push_str(&format!(" It works in {}", trunc::display_path(&t.cwd, &roots, &trunc::home(s.fixture))));
        words.push_str(if differs { ", which differs from the project folder." } else { ", the project folder." });
        c = c.child(text(words).key("thread-imported-where").font(k.ty.text_xsmall).color(k.c.text_muted).wrap());
    }
    // What Loom will and will not do in a folder it did not create.
    let mut rules = "Loom checkpoints this thread's chat only: no file snapshots and no file revert, and it never creates, removes or cleans anything in this folder.".to_owned();
    if !i.read_only {
        match (&t.branch, &t.base) {
            (Some(b), Some(base)) => rules.push_str(&format!(" Its branch {b} is reviewable against {base} from where the two meet.")),
            _ => rules.push_str(" Its changes are not reviewable in Loom: the folder has no branch of its own to compare."),
        }
    }
    c = c.child(theme::faint(k, rules).key("thread-imported-rules").wrap());
    Some(c)
}

/// A read-only import has no live composer: the input is shown disabled, and the card itself
/// says why and what to do instead (there is no hint line under it). Nothing can ever be sent
/// from it, so it has no send control at all.
pub fn read_only_composer(s: &UiState, k: &Kit, t: &ThreadMeta) -> Option<El> {
    t.imported.as_ref().filter(|i| i.read_only)?;
    Some(
        col()
            .key("thread-composer")
            .w_full()
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_weak)
            .radius(k.radius.lg)
            .on_layout(|s: &mut UiState, r: [f32; 4]| s.thread_composer_w = r[2])
            .child(
                TextArea::new(&s.thread_draft)
                    .label("Message to thread (read-only import)")
                    .placeholder("Read-only import: nothing can be sent here")
                    .plain()
                    .width(None)
                    .auto_grow(1, 2)
                    .disabled(true)
                    .on_edit(|s: &mut UiState| &mut s.thread_draft)
                    .on_submit(|_: &mut UiState, _: &mut Tx| {})
                    .build(k)
                    .key("thread-composer-input"),
            )
            .child(row().w_full().px(12.0).pb(10.0).child(theme::faint(k, "This session cannot be resumed here. Continue as new thread keeps the work going in a fresh thread.").key("thread-composer-readonly").wrap().grow(1.0).shrink().min_w(0.0))),
    )
}
