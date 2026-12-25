//! Image tiles and the upgraded artifact viewer (images + HTML prototypes coordinating with
//! `html_review`), with an opt-in side-by-side Coordinator/Thread chat drawer that auto-hides on
//! narrow windows to uphold The Centre First Rule (`DESIGN.md`).

use crate::compose::Target;
use crate::state::UiState;
use crate::{html_review, theme, trunc};
use loom_core::hub::SendMode;
use loom_core::model::{ConvBody, Delivery, Item, ProjectStatus};
use rune::{Cx, El, ScrollSpec, Tx, col, el, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButtonVariant, Kit};
use std::path::{Path, PathBuf};

pub const STAGE_MIN_W: f32 = super::queue::CENTRE_MIN;
pub const DRAWER_W: f32 = 360.0;
pub const OVERLAY_PAD: f32 = 28.0;
pub const NARROW_THRESHOLD: f32 = STAGE_MIN_W + DRAWER_W + 1.0;

pub fn is_drawer_narrow(panel_w: f32) -> bool { panel_w < NARROW_THRESHOLD }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtifactKind { Image, Html }

impl ArtifactKind {
    pub fn from_path(path: &Path) -> Self { if html_review::is_html_path(path) { Self::Html } else { Self::Image } }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatTarget { Coordinator, Thread(String) }

/// Cached HTML prototype summary read once at open time or on version switch (zero FS I/O in view).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HtmlSummary {
    pub title: Option<String>,
    pub size_bytes: u64,
    pub excerpt: String,
}

impl HtmlSummary {
    pub fn read(path: &Path) -> Self {
        let (title, size_bytes, excerpt) = html_review::read_html_summary(path);
        Self { title, size_bytes, excerpt }
    }
}

/// The open artifact viewer overlay (image or HTML prototype) with optional side-by-side chat.
pub struct Viewer {
    pub path: PathBuf,
    pub kind: ArtifactKind,
    pub project_slug: Option<String>,
    pub chat_open: bool,
    pub chat_target: ChatTarget,
    pub tid_hint: Option<String>,
    pub html_version: Option<u32>,
    pub html_session: Option<html_review::ReviewSession>,
    pub html_summary: Option<HtmlSummary>,
}

impl Viewer {
    pub fn new(path: PathBuf) -> Viewer {
        let kind = ArtifactKind::from_path(&path);
        let html_summary = (kind == ArtifactKind::Html).then(|| HtmlSummary::read(&path));
        Viewer { path, kind, project_slug: None, chat_open: false, chat_target: ChatTarget::Coordinator, tid_hint: None, html_version: None, html_session: None, html_summary }
    }

    pub fn active_html_path(&self) -> PathBuf {
        self.html_session.as_ref().and_then(|sess| {
            let ver = self.html_version.or_else(|| sess.versions.last().map(|x| x.version))?;
            sess.versions.iter().find(|x| x.version == ver).map(|sv| sv.root.join(&sv.entry_rel))
        }).unwrap_or_else(|| self.path.clone())
    }

    pub fn refresh_html_summary(&mut self) {
        if self.kind == ArtifactKind::Html {
            self.html_summary = Some(HtmlSummary::read(&self.active_html_path()));
        }
    }
}

pub fn open(s: &mut UiState, path: &Path) { open_with_hint(s, path, None); }

pub fn open_artifact_or_path(s: &mut UiState, tx: &mut Tx, abs: &Path, tid_hint: Option<&str>) {
    if html_review::is_html_path(abs) {
        tx.instant();
        open_with_hint(s, abs, tid_hint);
    } else if tx.open_path(abs).is_err() {
        s.toast("Could not open the file.");
    }
}

pub fn open_with_hint(s: &mut UiState, path: &Path, tid_hint: Option<&str>) {
    let mut v = Viewer::new(path.to_path_buf());
    v.project_slug = s.current.clone();
    let session = (v.kind == ArtifactKind::Html).then(|| html_review::resolve_session(s, path, tid_hint)).flatten();
    let tid = session.as_ref().map(|r| r.tid.clone()).or_else(|| tid_hint.map(str::to_owned)).or_else(|| s.open_thread.clone());
    v.html_version = session.as_ref().and_then(|sess| html_review::version_matching_path(sess, path));
    v.html_session = session;
    if v.html_session.is_some() { v.refresh_html_summary(); }
    v.tid_hint = tid.clone();
    if let Some(t) = tid { v.chat_target = ChatTarget::Thread(t); }
    s.viewer = Some(v);
}

/// The draft for a composer under the viewer. The viewer's chat drawer edits the same `TextEdit`,
/// and rune gives focus to the first field that holds a focused edit. So the covered composer
/// would take the focus from the drawer after each key: show it a copy with its own identity.
pub fn covered_draft<'a>(s: &UiState, draft: &'a rune::TextEdit) -> std::borrow::Cow<'a, rune::TextEdit> {
    if s.viewer.as_ref().is_some_and(|v| v.chat_open) {
        std::borrow::Cow::Owned(rune::TextEdit::new(draft.text.clone()))
    } else {
        std::borrow::Cow::Borrowed(draft)
    }
}

pub const INLINE_ARTIFACT_CAP: usize = 4;

pub fn is_open_on(s: &UiState, path: &Path) -> bool {
    s.viewer.as_ref().is_some_and(|v| v.path == path || v.active_html_path() == path)
}

pub fn toggle_side_by_side(s: &mut UiState, path: &Path, tid_hint: Option<&str>) {
    if is_open_on(s, path) {
        close(s);
        return;
    }
    open_with_hint(s, path, tid_hint);
    let focus_tid = if let Some(v) = &mut s.viewer {
        v.chat_open = true;
        match &v.chat_target {
            ChatTarget::Thread(tid) => Some(tid.clone()),
            ChatTarget::Coordinator => None,
        }
    } else {
        None
    };
    if let Some(tid) = focus_tid {
        s.focus_thread_draft(&tid);
        s.load_thread_transcript(&tid);
    }
}

pub fn is_previewable_artifact(it: &loom_core::model::LibItem) -> bool {
    if it.origin != "thread" || it.thread.is_none() {
        return false;
    }
    let p = Path::new(&it.path);
    html_review::is_html_path(p) || crate::images::is_image(p)
}

pub fn thread_preview_artifacts<'a>(library: &'a [loom_core::model::LibItem], tid: &str) -> Vec<&'a loom_core::model::LibItem> {
    let mut items: Vec<&loom_core::model::LibItem> = library
        .iter()
        .filter(|it| it.thread.as_deref() == Some(tid) && is_previewable_artifact(it))
        .collect();
    items.sort_by(|a, b| {
        let a_html = html_review::is_html_path(Path::new(&a.path));
        let b_html = html_review::is_html_path(Path::new(&b.path));
        b_html.cmp(&a_html).then_with(|| b.added.cmp(&a.added)).then_with(|| a.path.cmp(&b.path))
    });
    items
}

fn artifact_preview_tile(s: &UiState, k: &Kit, abs: &Path, name: &str, kind: ArtifactKind, active: bool) -> El {
    if kind == ArtifactKind::Image && crate::images::is_image(abs) {
        let img = s.thumbs.get(abs);
        if img.size().is_some() {
            return el().size(40.0, 32.0).radius(6.0).clip_rounded(6.0).fill(k.c.layer_02).border(1.0, k.c.border_weak).a11y_hidden().pixels_fit(img.pixels(), rune::SurfaceFit::Fill);
        }
    }
    let ext = if kind == ArtifactKind::Html { "HTML".to_owned() } else { loom_core::files::badge(name) };
    let ink = if active { k.c.text_accent } else { k.c.text_muted };
    let fill = if active { theme::selected_fill(k) } else { k.c.layer_02 };
    let edge = if active { k.c.text_accent.alpha(0.35) } else { k.c.border_weak };
    col().size(40.0, 32.0).radius(6.0).center().gap(1.0).fill(fill).border(1.0, edge).a11y_hidden()
        .child(rune::icon(&theme::DOCUMENT, 13.0).color(ink))
        .child(text(ext).font(theme::kind_label(k, 4)).color(ink).nowrap())
}

fn artifact_a11y_name(it: &loom_core::model::LibItem, thread_title: &str, siblings: &[&loom_core::model::LibItem]) -> String {
    let rel = it.path.strip_prefix("artifacts/").and_then(|p| p.split_once('/').map(|(_, r)| r)).unwrap_or(&it.path);
    let base = rel.rsplit('/').next().unwrap_or(rel);
    let dup = siblings.iter().filter(|other| other.path.rsplit('/').next() == Some(base)).count() > 1;
    let file_ref = if dup { rel } else { base };
    if thread_title.is_empty() { file_ref.to_owned() } else { format!("{file_ref} ({thread_title})") }
}

fn inline_artifact_actions(k: &Kit, abs: &Path, (tid, id, name, a11y_name): (&str, &str, &str, &str), latest_ver: Option<u32>, kind: ArtifactKind, active: bool) -> El {
    let (open_abs, open_tid) = (abs.to_path_buf(), tid.to_owned());
    let mut toggle_btn = Button::new(if active { "Close viewer" } else { "Open viewer" })
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .help(if active { format!("Close side-by-side viewer for {name}") } else { format!("Open {name} in side-by-side artifact viewer") })
        .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); toggle_side_by_side(s, &open_abs, Some(&open_tid)); })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(format!("{}: {a11y_name}", if active { "Close viewer" } else { "Open viewer" }))
        .key(format!("artifact-toggle:{id}"));
    if active { toggle_btn = toggle_btn.fill(theme::selected_fill(k)).radius(k.radius.md); }
    let mut actions = row().gap(6.0).center_y();
    if kind == ArtifactKind::Html {
        let (bar_abs, bar_tid) = (abs.to_path_buf(), tid.to_owned());
        let bar_btn = Button::new("Review Bar")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Regular)
            .help(format!("Open {name} in Loom's dual-origin Review Bar"))
            .on_press(move |s: &mut UiState, tx: &mut Tx| html_review::open_artifact_version(s, tx, &bar_abs, Some(&bar_tid), latest_ver))
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .label(format!("Open {a11y_name} in Review Bar"))
            .key(format!("artifact-bar:{id}"));
        actions = actions.child(bar_btn);
    }
    actions.child(toggle_btn)
}

fn inline_artifact_row(s: &UiState, k: &Kit, r: theme::Rhythm, (slug, tid, thread_title): (&str, &str, &str), (it, siblings): (&loom_core::model::LibItem, &[&loom_core::model::LibItem]), multi: bool, idx: usize) -> El {
    let abs = s.home.join("projects").join(slug).join("library").join(&it.path);
    let name = it.path.rsplit('/').next().unwrap_or(&it.path).to_owned();
    let a11y_name = artifact_a11y_name(it, thread_title, siblings);
    let kind = ArtifactKind::from_path(&abs);
    let is_html = kind == ArtifactKind::Html;
    let active = is_open_on(s, &abs);
    let latest = it.versions.last();
    let ver_badge = latest.filter(|_| is_html || it.versions.len() > 1).map(|v| {
        theme::meta_badge(k, None, text(format!("v{}", v.version)).font(theme::mono(k.ty.text_xsmall)).color(if active { k.c.text_accent } else { k.c.text_muted }).nowrap())
            .key(format!("artifact-ver:{}", it.id))
    });
    let mut parts: Vec<String> = Vec::new();
    if !multi && !thread_title.is_empty() { parts.push(thread_title.to_owned()); }
    if let Some(v) = latest { parts.push(format!("Turn {}", v.turn)); }
    parts.push(theme::bytes(it.size));
    parts.push(if is_html { "HTML prototype".into() } else { "Design artifact".into() });
    let sub_text = parts.join(" · ");
    let mut line1 = row().w_full().min_w(0.0).gap(6.0).center_y()
        .child(trunc::end(text(name.clone()).key(format!("artifact-name:{}", it.id)).font(k.ty.ui_medium).color(k.c.text_base), it.path.clone()).shrink().min_w(0.0));
    if let Some(badge) = ver_badge { line1 = line1.child(badge); }
    let meta = col().grow(1.0).shrink().min_w(0.0).gap(2.0)
        .child(line1)
        .child(trunc::end(text(sub_text.clone()).key(format!("artifact-sub:{}", it.id)).font(k.ty.text_xsmall).color(k.c.text_muted), sub_text));
    let actions = inline_artifact_actions(k, &abs, (tid, &it.id, &name, &a11y_name), latest.map(|v| v.version), kind, active);
    let (row_abs, row_tid) = (abs.clone(), tid.to_owned());
    let lead = k.interactive(
        row()
            .key(format!("artifact-open:{}", it.id))
            .grow(1.0).shrink().min_w(0.0).gap(10.0).px(4.0).py(2.0).radius(k.radius.md).center_y()
            .role("button")
            .label(format!("{}: {a11y_name}", if active { "Close viewer for" } else { "Open side-by-side viewer for" }))
            .help(if active { "Close side-by-side artifact viewer" } else { "Open in side-by-side artifact viewer" })
            .focusable(true)
            .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); toggle_side_by_side(s, &row_abs, Some(&row_tid)); })
            .child(artifact_preview_tile(s, k, &abs, &name, kind, active))
            .child(meta),
    );
    let mut r_el = row()
        .key(format!("artifact-row:{}", it.id))
        .w_full().min_w(0.0).pl((r.card_px - 4.0).max(0.0)).pr(r.card_px).py(8.0).gap(8.0).center_y()
        .child(lead).child(actions);
    if multi || idx > 0 { r_el = r_el.border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak); }
    if active { r_el = r_el.fill(theme::selected_fill(k)); }
    r_el
}

/// Compact inline artifact & HTML mockup preview card rendered in Coordinator chat for a thread's
/// turn-versioned outbox deliverables. Stays inside the reading column (`r.column`), performs zero
/// filesystem reads on the UI thread, and toggles the side-by-side artifact viewer in one click.
pub fn inline_artifact_card(s: &UiState, k: &Kit, r: theme::Rhythm, slug: &str, key: String, tid: &str, items: &[&loom_core::model::LibItem]) -> El {
    let thread_title = s.thread(tid).map_or_else(|| "Thread".to_owned(), |t| t.title.clone());
    let multi = items.len() > 1;
    let shown = items.len().min(INLINE_ARTIFACT_CAP);
    let mut card = theme::conv_card(k, r).key(format!("{key}:card")).clip_rounded(r.card_radius).role("region")
        .label(format!("Artifacts from {thread_title}"));
    if multi {
        let count_lbl = loom_core::words::plural(items.len(), "artifact");
        card = card.child(
            row().w_full().px(r.card_px).pt(8.0).pb(6.0).gap(6.0).center_y()
                .child(trunc::end(text(thread_title.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_faint), thread_title.clone()).shrink().min_w(0.0))
                .child(theme::faint(k, "·").a11y_hidden())
                .child(theme::tech(k, count_lbl).color(k.c.text_faint).nowrap()),
        );
    }
    for (i, it) in items.iter().take(shown).enumerate() {
        card = card.child(inline_artifact_row(s, k, r, (slug, tid, &thread_title), (it, items), multi, i));
    }
    if items.len() > shown {
        let extra = items.len() - shown;
        let more_lbl = format!("+{} more in Files", loom_core::words::plural(extra, "artifact"));
        let more_row = k.interactive(
            row().key(format!("{key}:more")).w_full().px(r.card_px).py(7.0).center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
                .role("button").label(more_lbl.clone()).help("Open Overview › Files to see all artifacts").focusable(true)
                .on_press(|s: &mut UiState, tx: &mut Tx| { tx.instant(); s.overview_open = true; s.tab = crate::state::OverviewTab::Context; })
                .child(text(more_lbl).font(k.ty.text_xsmall).color(k.c.text_muted).grow(1.0))
                .child(rune::icon(&theme::CHEVRON, 12.0).color(k.c.text_faint).a11y_hidden()),
        );
        card = card.child(more_row);
    }
    col().key(key).w_full().child(card)
}

pub fn close(s: &mut UiState) {
    s.viewer = None;
    if let Some(open) = s.open_thread.clone() { s.focus_thread_draft(&open); }
}

fn viewer_project_matches(s: &UiState, v: &Viewer) -> bool {
    v.project_slug.as_ref().is_none_or(|slug| s.current.as_deref() == Some(slug.as_str()))
}

fn thread_draft_matches(s: &UiState, tid: &str) -> bool {
    let Some(slug) = s.current.as_deref() else { return false };
    match s.thread_draft_for.as_ref() {
        Some((sl, t)) => sl == slug && t == tid,
        None => s.open_thread.as_deref() == Some(tid),
    }
}

fn drawer_blocked_slash(s: &UiState, target: &ChatTarget) -> Option<&'static str> {
    let (compose_target, hub_target, draft, imgs) = match target {
        ChatTarget::Coordinator => (Target::Coordinator, loom_core::model::Target::Coordinator, &s.draft, &s.draft_images),
        ChatTarget::Thread(tid) => (Target::Thread, loom_core::model::Target::Thread(tid.clone()), &s.thread_draft, &s.thread_draft_images),
    };
    if !imgs.is_empty() || !s.notes(&hub_target).is_empty() { return None; }
    let expanded = crate::compose::with_pastes(&crate::view::mention::wire(draft), s.draft_pastes(compose_target));
    if crate::state::parse_better_input(&expanded).is_some() {
        return Some("Use /better from the main composer to run prompt improvement.");
    }
    if *target == ChatTarget::Coordinator && crate::state::parse_btw_input(&expanded).is_some() {
        return Some("Use /btw from the main Coordinator composer.");
    }
    None
}

fn tile(s: &UiState, k: &Kit, path: &Path, key: String, size: f32, remove: Option<El>) -> El {
    let name = crate::images::name(path);
    let img = s.thumbs.get(path);
    let picture = if let Some(err) = img.error() {
        col().w_full().h_full().center().padding(4.0).child(text("?").font(k.ty.ui_medium).color(k.c.text_faint)).help(format!("{name}: {}", err.0))
    } else {
        el().w_full().h_full().pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
    };
    let open_path = path.to_path_buf();
    let mut t = theme::motion::press(
        el().key(key).size(size, size).radius(k.radius.md).clip_rounded(k.radius.md).fill(k.c.layer_02).border(1.0, k.c.border_base).hover_border(k.c.border_strong)
            .role("button").label(format!("Open image {name}")).help(name).focusable(true).hover_group_pointer()
            .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); open(s, &open_path); }).child(picture),
    );
    if let Some(remove) = remove { t = t.child(remove.pin(None, Some(0.0), Some(0.0), None).group_opacity(0.0, 1.0)); }
    t
}

pub fn composer_tiles(s: &UiState, k: &Kit, target: Target) -> Option<El> {
    let prefix = match target { Target::Coordinator => "composer-tile", Target::Thread => "thread-composer-tile" };
    composer_tiles_with_prefix(s, k, target, prefix)
}

fn composer_tiles_with_prefix(s: &UiState, k: &Kit, target: Target, prefix: &str) -> Option<El> {
    let images = match target { Target::Coordinator => &s.draft_images, Target::Thread => &s.thread_draft_images };
    if images.is_empty() { return None; }
    let mut r = row().key(format!("{prefix}s")).w_full().px(theme::CARD_PAD).pt(8.0).gap(8.0).flex_wrap().role("list").label("Attached images");
    for (i, p) in images.iter().enumerate() {
        let gone = p.clone();
        let name = format!("Remove image {}", p.file_name().map_or_else(|| (i + 1).to_string(), |n| n.to_string_lossy().into_owned()));
        let disc = el().size(18.0, 18.0).radius(9.0).center().fill(k.c.page.alpha(0.88)).border(1.0, k.c.border_base).child(rune::icon(&rune_kit::glyphs::CLOSE, 10.0).color(k.c.text_base));
        let remove = el().key(format!("{prefix}:{i}:remove")).size(24.0, 24.0).radius(12.0).center().child(disc).role("button").label(name.clone()).help(name).focusable(true)
            .on_press(move |s: &mut UiState| s.draft_images_mut(target).retain(|x| *x != gone));
        r = r.child(theme::motion::appear(tile(s, k, p, format!("{prefix}:{i}"), 56.0, Some(remove)), theme::motion::POPOVER));
    }
    Some(r)
}

pub fn message_tiles(s: &UiState, k: &Kit, key: &str, images: &[PathBuf]) -> Option<El> {
    if images.is_empty() { return None; }
    let mut r = row().key(format!("{key}:tiles")).gap(6.0).flex_wrap().justify_end().role("list").label("Attached images");
    for (i, p) in images.iter().enumerate() { r = r.child(tile(s, k, p, format!("{key}:tile:{i}"), 88.0, None)); }
    Some(r)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DrawerState { Unavailable, Narrow, Closed, Open }

pub fn overlay(s: &UiState, cx: &Cx<UiState>, k: &Kit, layer: &mut Vec<El>) {
    let Some(v) = &s.viewer else { return };
    let name = crate::images::name(&v.path);
    let window_w = cx.layout_with("split", |r| r[2].round()).or_else(|| cx.layout_with("app-surface", |r| r[2].round())).unwrap_or(crate::SIZE.0);
    let narrow = is_drawer_narrow((window_w - OVERLAY_PAD * 2.0).max(0.0));
    let drawer = if s.project().is_none() || !viewer_project_matches(s, v) { DrawerState::Unavailable } else if narrow { DrawerState::Narrow } else if v.chat_open { DrawerState::Open } else { DrawerState::Closed };
    let session = v.html_session.as_ref();
    let img_size = (v.kind == ArtifactKind::Image).then(|| s.thumbs.get_for_viewer(&v.path).size()).flatten();
    let header = viewer_header(k, v, &name, img_size, session, drawer);
    let stage = match v.kind { ArtifactKind::Image => image_stage(s, k, v, &name, narrow), ArtifactKind::Html => html_stage(k, v, &name, session, narrow) };
    let mut body = row().key("viewer-body").w_full().grow(1.0).min_h(0.0).child(stage);
    if drawer == DrawerState::Open {
        body = body.child(el().key("viewer-chat-divider").w(1.0).h_full().fill(k.c.border_base).a11y_hidden()).child(chat_drawer(s, k, v, &name, session));
    }
    let dialog_label = if v.kind == ArtifactKind::Html { format!("HTML prototype viewer: {name}") } else { format!("Image viewer: {name}") };
    let panel = k.elevate(
        col().key("viewer").role("dialog").label(dialog_label).w_full().h_full().min_w(0.0).radius(k.radius.lg).clip_rounded(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_base)
            .child(header).child(el().w_full().h(1.0).fill(k.c.border_base).a11y_hidden()).child(body).token_motion(k.motion.overlay),
        &k.elevation.overlay,
    ).modal(false, close);
    layer.push(el().key("viewer-scrim").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(k.c.scrim).token_motion(k.motion.overlay).a11y_hidden());
    layer.push(col().key("viewer-layer").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).padding(OVERLAY_PAD).center().child(panel));
}

fn viewer_header(k: &Kit, v: &Viewer, name: &str, img_size: Option<[u32; 2]>, session: Option<&html_review::ReviewSession>, drawer: DrawerState) -> El {
    let meta = match (v.kind, img_size, session) {
        (ArtifactKind::Image, Some(sz), _) => Some(format!("{} × {}", sz[0], sz[1])),
        (ArtifactKind::Html, _, Some(sess)) => Some(format!("HTML · v{}", v.html_version.or_else(|| sess.versions.last().map(|x| x.version)).unwrap_or(1))),
        (ArtifactKind::Html, _, None) => Some("HTML".to_owned()),
        _ => None,
    };
    let reveal_path = v.active_html_path();
    let reveal_btn = theme::icon_button(k, &rune_kit::glyphs::FOLDER, format!("Reveal {name} in Finder")).help("Reveal in Finder").row().variant(IconButtonVariant::Ghost)
        .on_press(move |s: &mut UiState, tx: &mut Tx| { if tx.reveal_path(&reveal_path).is_err() { s.toast("Could not reveal the file."); } }).build().key("viewer-reveal");
    let close_btn = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close (Esc)").variant(IconButtonVariant::Ghost).on_press(close).build().key("viewer-close");
    let mut h = row().key("viewer-header").w_full().px(14.0).py(10.0).gap(8.0).center_y()
        .child(trunc::middle(text(name.to_owned()).key("viewer-name").font(k.ty.ui_medium).color(k.c.text_base), v.path.display().to_string()).shrink().min_w(0.0));
    if let Some(m) = meta { h = h.child(text(m).key("viewer-meta").font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint).nowrap()); }
    h = h.child(spacer());
    if v.kind == ArtifactKind::Html {
        let (open_path, hint, ver) = (v.path.clone(), v.tid_hint.clone(), v.html_version);
        h = h.child(Button::new("Open in Review Bar").variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).help("Open this HTML prototype in the dual-origin Review Bar")
            .on_press(move |s: &mut UiState, tx: &mut Tx| html_review::open_artifact_version(s, tx, &open_path, hint.as_deref(), ver)).build(k).press_scale(theme::motion::PRESS_SCALE).key("viewer-open-review-bar"));
    }
    h = h.child(reveal_btn);
    if drawer != DrawerState::Unavailable { h = h.child(chat_toggle_button(k, drawer)); }
    h.child(close_btn)
}

fn chat_toggle_button(k: &Kit, drawer: DrawerState) -> El {
    let tip = match drawer {
        DrawerState::Narrow => "Widen window to show side-by-side chat (needs ≥ 880 pt)",
        DrawerState::Open => "Hide side-by-side chat drawer",
        DrawerState::Closed | DrawerState::Unavailable => "Show side-by-side chat drawer",
    };
    let mut btn = Button::new("Chat").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).disabled(drawer == DrawerState::Narrow).help(tip)
        .on_press(|s: &mut UiState, tx: &mut Tx| {
            tx.instant();
            let focus_tid = if let Some(v) = &mut s.viewer {
                v.chat_open = !v.chat_open;
                v.chat_open.then(|| match &v.chat_target { ChatTarget::Thread(tid) => Some(tid.clone()), ChatTarget::Coordinator => None }).flatten()
            } else { None };
            if let Some(tid) = focus_tid {
                s.focus_thread_draft(&tid);
                s.load_thread_transcript(&tid);
            }
        })
        .build(k).press_scale(theme::motion::PRESS_SCALE).label(tip).key("viewer-chat-toggle");
    if drawer == DrawerState::Open { btn = btn.fill(theme::selected_fill(k)).radius(k.radius.md); }
    btn
}

fn narrow_hint_pill(k: &Kit, v: &Viewer, narrow: bool) -> Option<El> {
    (v.chat_open && narrow).then(|| {
        row().key("viewer-narrow-hint").px(10.0).py(4.0).radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_base)
            .child(text("Chat auto-hidden · widen window to show side-by-side").font(k.ty.text_xsmall).color(k.c.text_muted).nowrap())
    })
}

fn image_stage(s: &UiState, k: &Kit, v: &Viewer, name: &str, narrow: bool) -> El {
    let img = s.thumbs.get_for_viewer(&v.path);
    let picture = match img.size() {
        Some(sz) => el().key("viewer-image").w_full().h_full().pixels_fit(img.pixels(), rune::SurfaceFit::Fit).role("img").label(format!("{name}, {} by {} pixels", sz[0], sz[1])),
        None => col().key("viewer-image").w_full().h_full().center().child(theme::muted(k, img.error().map_or_else(|| "Loading…".to_owned(), |e| format!("Cannot show this image: {}", e.0)))),
    };
    let mut inner = col().w_full().h_full().radius(k.radius.md).clip_rounded(k.radius.md).fill(k.c.page).padding(8.0).child(picture);
    if let Some(hint) = narrow_hint_pill(k, v, narrow) { inner = inner.child(hint.pin(None, None, Some(10.0), Some(10.0))); }
    col().key("viewer-stage").grow(1.0).min_w(0.0).h_full().min_h(0.0).padding(14.0).child(inner)
}

fn html_stage(k: &Kit, v: &Viewer, name: &str, session: Option<&html_review::ReviewSession>, narrow: bool) -> El {
    let (doc_title, size_bytes, excerpt) = match &v.html_summary {
        Some(sum) => (sum.title.as_deref(), sum.size_bytes, sum.excerpt.as_str()),
        None => (None, 0, "Cannot read HTML prototype file."),
    };
    let sub = match session { Some(sess) => format!("From thread {} · {}", sess.thread_title, html_review::format_bytes(size_bytes)), None => format!("Local HTML prototype · {}", html_review::format_bytes(size_bytes)) };
    let mut card = col().key("viewer-html-card").w_full().max_w(640.0).radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_base).padding(18.0).gap(12.0)
        .child(col().gap(2.0).child(text(doc_title.unwrap_or(name).to_owned()).key("viewer-html-title").font(theme::serif_style(k, 20.0, 24.0, -0.35)).color(k.c.text_base).wrap()).child(text(sub).font(k.ty.text_xsmall).color(k.c.text_muted).wrap()));
    if let Some(sess) = session && !sess.versions.is_empty() { card = card.child(html_version_bar(k, v, sess)); }
    let well = col().key("viewer-html-source").w_full().max_h(260.0).radius(k.radius.md).fill(theme::rail(k)).border(1.0, k.c.border_base).padding(12.0)
        .scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(text(excerpt.to_owned()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted).wrap());
    card = card.child(well).child(row().w_full().px(12.0).py(9.0).radius(k.radius.md).fill(k.c.layer_02).center_y().child(text("Live DOM annotation and version compare open in Loom's dual-origin Review Bar.").font(k.ty.text_xsmall).color(k.c.text_muted).wrap()));
    let mut inner = col().w_full().h_full().radius(k.radius.md).clip_rounded(k.radius.md).fill(k.c.page).padding(20.0).center().child(card);
    if let Some(hint) = narrow_hint_pill(k, v, narrow) { inner = inner.child(hint.pin(None, None, Some(10.0), Some(10.0))); }
    col().key("viewer-stage").grow(1.0).min_w(0.0).h_full().min_h(0.0).padding(14.0).child(inner)
}

fn html_version_bar(k: &Kit, v: &Viewer, sess: &html_review::ReviewSession) -> El {
    let active = v.html_version.or_else(|| sess.versions.last().map(|x| x.version)).unwrap_or(1);
    let mut bar = row().key("viewer-html-versions").w_full().gap(6.0).flex_wrap().center_y().role("tablist").label("Prototype versions");
    for sv in &sess.versions {
        let (ver, is_active) = (sv.version, sv.version == active);
        let label = format!("v{ver} · Turn {} · {}", sv.turn, sv.sha_short);
        let mut pill = el().key(format!("viewer-html-ver:{ver}")).h(22.0).px(8.0).radius(6.0).center_y().role("tab").label(label.clone()).focusable(true)
            .fill(if is_active { theme::selected_fill(k) } else { k.c.layer_01 }).border(1.0, if is_active { k.c.text_accent.alpha(0.35) } else { k.c.border_base })
            .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); if let Some(vw) = &mut s.viewer { vw.html_version = Some(ver); vw.refresh_html_summary(); } })
            .child(text(label).font(theme::mono(k.ty.text_xsmall)).color(if is_active { k.c.text_accent } else { k.c.text_muted }).nowrap());
        if !is_active { pill = pill.hover_fill(k.c.hover); }
        bar = bar.child(pill);
    }
    bar
}

fn chat_drawer(s: &UiState, k: &Kit, v: &Viewer, name: &str, session: Option<&html_review::ReviewSession>) -> El {
    let thread_opt = s.view().and_then(|view| {
        let tid = session.map(|x| x.tid.as_str()).or(v.tid_hint.as_deref()).or(s.open_thread.as_deref())?;
        let title = view.threads.iter().find(|t| t.id == tid).map(|t| t.title.clone()).or_else(|| session.map(|x| x.thread_title.clone()))?;
        Some((tid.to_owned(), title))
    });
    let target = match (&v.chat_target, &thread_opt) {
        (ChatTarget::Thread(_), Some((avail, _))) => ChatTarget::Thread(avail.clone()),
        _ => ChatTarget::Coordinator,
    };
    col().key("viewer-chat-drawer").role("region").label("Side-by-side chat drawer").w(DRAWER_W).h_full().min_h(0.0).fill(theme::rail(k))
        .child(drawer_header(k, &target, thread_opt.as_ref()))
        .child(el().w_full().h(1.0).fill(k.c.border_base).a11y_hidden())
        .child(drawer_messages(s, k, &target, thread_opt.as_ref()))
        .child(el().w_full().h(1.0).fill(k.c.border_base).a11y_hidden())
        .child(drawer_composer(s, k, &target, name))
}

fn drawer_header(k: &Kit, target: &ChatTarget, thread_opt: Option<&(String, String)>) -> El {
    let head = row().key("viewer-chat-header").w_full().px(12.0).py(9.0).gap(6.0).center_y();
    let Some((tid, title)) = thread_opt else { return head.child(text("Coordinator").font(k.ty.ui_medium).color(k.c.text_base)); };
    let coord_active = *target == ChatTarget::Coordinator;
    let tid_clone = tid.clone();
    head.child(target_pill(k, "viewer-target-coordinator", "Coordinator", "Switch chat drawer to Coordinator", coord_active, |s, tx| { tx.instant(); if let Some(vw) = &mut s.viewer { vw.chat_target = ChatTarget::Coordinator; } }))
        .child(target_pill(k, "viewer-target-thread", title, &format!("Switch chat drawer to thread {title}"), !coord_active, move |s, tx| {
            tx.instant();
            s.focus_thread_draft(&tid_clone);
            s.load_thread_transcript(&tid_clone);
            if let Some(vw) = &mut s.viewer { vw.chat_target = ChatTarget::Thread(tid_clone.clone()); }
        }))
}

fn target_pill(k: &Kit, key: &'static str, label: &str, help: &str, active: bool, press: impl Fn(&mut UiState, &mut Tx) + 'static) -> El {
    let mut p = el().key(key).h(24.0).px(9.0).max_w(162.0).radius(k.radius.md).center_y().role("tab").label(label.to_owned()).help(help.to_owned()).focusable(true)
        .fill(if active { theme::selected_fill(k) } else { rune::Color::TRANSPARENT }).on_press(press)
        .child(trunc::end(text(label.to_owned()).font(k.ty.text_xsmall_medium).color(if active { k.c.text_accent } else { k.c.text_muted }), label.to_owned()));
    if !active { p = p.hover_fill(k.c.hover); }
    p
}

fn drawer_messages(s: &UiState, k: &Kit, target: &ChatTarget, thread_opt: Option<&(String, String)>) -> El {
    let entries = collect_drawer_messages(s, target, thread_opt);
    let mut list = col().key("viewer-chat-messages").w_full().grow(1.0).min_h(0.0).padding(12.0).gap(10.0).scroll(ScrollSpec::stick_bottom()).scroll_edge_fade(theme::SCROLL_FADE);
    if entries.is_empty() {
        return list.center().child(theme::muted(k, if *target == ChatTarget::Coordinator { "Ask Coordinator about this artifact…" } else { "No messages in this thread yet." }));
    }
    for (idx, (is_user, pending, sender, body)) in entries.into_iter().enumerate() {
        if is_user {
            let mut bubble = col().key(format!("viewer-msg:{idx}")).max_w(DRAWER_W - 44.0).min_w(0.0).px(11.0).py(7.0).radius(k.radius.lg).clip_rounded(k.radius.lg).fill(k.c.layer_02)
                .child(text(body).font(k.ty.ui).color(if pending.is_some() { k.c.text_muted } else { k.c.text_base }).wrap().min_w(0.0));
            if let Some(state) = pending { bubble = bubble.child(text(state).font(k.ty.text_xsmall).color(k.c.text_faint)); }
            list = list.child(row().w_full().min_w(0.0).justify_end().child(bubble));
        } else {
            list = list.child(col().key(format!("viewer-msg:{idx}")).w_full().min_w(0.0).gap(2.0).child(row().gap(5.0).center_y().child(theme::dot(k.c.text_accent)).child(text(sender).font(k.ty.text_xsmall).color(k.c.text_faint))).child(text(body).font(k.ty.ui).color(k.c.text_base).wrap().min_w(0.0)));
        }
    }
    list
}

/// The messages in the drawer, oldest first: whether the user wrote it, its label while the agent
/// has not read it yet, the sender and the text.
fn collect_drawer_messages(s: &UiState, target: &ChatTarget, thread_opt: Option<&(String, String)>) -> Vec<(bool, Option<&'static str>, String, String)> {
    let Some(view) = s.view() else { return Vec::new() };
    let mut out: Vec<(bool, Option<&'static str>, String, String)> = Vec::new();
    match target {
        ChatTarget::Coordinator => {
            for e in &view.conv {
                if let ConvBody::User { text, .. } = &e.body && !text.trim().is_empty() {
                    out.push((true, None, "You".to_owned(), text.trim().to_owned()));
                } else if let ConvBody::Local { text } = &e.body && !text.trim().is_empty() {
                    out.push((true, Some("Sending…"), "You".to_owned(), text.trim().to_owned()));
                } else if let ConvBody::Coordinator { text, .. } = &e.body && !text.trim().is_empty() {
                    out.push((false, None, "Coordinator".to_owned(), text.trim().to_owned()));
                }
            }
            if !view.stream.trim().is_empty() { out.push((false, None, "Coordinator".to_owned(), view.stream.trim().to_owned())); }
            // Sent while the Coordinator was busy: the hub holds these until its turn ends.
            out.extend(view.held.iter().map(|h| (true, Some("Queued"), "You".to_owned(), h.text.trim().to_owned())));
        }
        ChatTarget::Thread(tid) => {
            let sender = thread_opt.map_or_else(|| "Thread".to_owned(), |(_, title)| title.clone());
            if let Some(items) = view.transcripts.get(tid) {
                for it in items {
                    if let Item::User { text, status, .. } = &it.body && !matches!(status, Delivery::Removed) && !text.trim().is_empty() {
                        out.push((true, None, "You".to_owned(), text.trim().to_owned()));
                    } else if let Item::Local { text } = &it.body && !text.trim().is_empty() {
                        out.push((true, Some("Sending…"), "You".to_owned(), text.trim().to_owned()));
                    } else if let Item::Assistant { text } = &it.body && !text.trim().is_empty() {
                        out.push((false, None, sender.clone(), text.trim().to_owned()));
                    }
                }
            }
            if let Some(st) = view.streams.get(tid) && !st.trim().is_empty() { out.push((false, None, sender, st.trim().to_owned())); }
        }
    }
    if out.len() > 24 { out.drain(0..out.len() - 24); }
    out
}

fn append_cite_file(edit: &mut rune::TextEdit, cite_name: &str) {
    let end = edit.text.len();
    edit.set_caret(end);
    let sep = if edit.text.is_empty() || edit.text.ends_with(' ') || edit.text.ends_with('\n') { "" } else { " " };
    edit.insert(&format!("{sep}`{cite_name}` "));
}

fn submit_drawer(s: &mut UiState, target: &ChatTarget) {
    if s.viewer.as_ref().is_some_and(|v| !viewer_project_matches(s, v)) {
        return;
    }
    if let ChatTarget::Thread(tid) = target && !thread_draft_matches(s, tid) {
        return;
    }
    if let Some(reason) = drawer_blocked_slash(s, target) {
        s.toast(reason);
        return;
    }
    match target {
        ChatTarget::Coordinator => s.submit(SendMode::Queue),
        ChatTarget::Thread(tid) => s.submit_thread_for(tid, SendMode::Queue),
    }
}

fn drawer_composer(s: &UiState, k: &Kit, target: &ChatTarget, artifact_name: &str) -> El {
    let is_coord = *target == ChatTarget::Coordinator;
    if let ChatTarget::Thread(tid) = target
        && s.thread(tid).is_some_and(loom_core::model::ThreadMeta::read_only)
    {
        let box_el = col().w_full().radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_weak)
            .child(crate::listbox::plain_composer_area(k, &s.thread_draft, "Message to thread (read-only)", "Read-only: nothing can be sent here", true, 1, 2, Vec::new(), None, |f| f).key("viewer-chat-input"))
            .child(row().w_full().px(10.0).pb(10.0).child(theme::faint(k, "This thread is read-only. Switch to Coordinator or continue as a new thread.").key("viewer-chat-readonly").wrap().grow(1.0).shrink().min_w(0.0)));
        return col().key("viewer-chat-composer").w_full().padding(10.0).child(box_el);
    }
    if let ChatTarget::Thread(tid) = target && !thread_draft_matches(s, tid) {
        let tid_refocus = tid.clone();
        let refocus = Button::new("Resume thread draft").variant(ButtonVariant::Outline).control_size(ControlSize::Regular)
            .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.focus_thread_draft(&tid_refocus); s.load_thread_transcript(&tid_refocus); })
            .build(k).press_scale(theme::motion::PRESS_SCALE).key("viewer-chat-refocus");
        let box_el = col().w_full().radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_weak).padding(10.0).gap(8.0)
            .child(theme::faint(k, "Another thread's draft is active. Resume this thread's draft before editing.").wrap())
            .child(row().child(refocus));
        return col().key("viewer-chat-composer").w_full().padding(10.0).child(box_el);
    }
    let paused = s.project().is_some_and(|p| p.status != ProjectStatus::Active);
    let blocked_slash = drawer_blocked_slash(s, target);
    let compose_target = if is_coord { Target::Coordinator } else { Target::Thread };
    let hub_target = match target { ChatTarget::Coordinator => loom_core::model::Target::Coordinator, ChatTarget::Thread(tid) => loom_core::model::Target::Thread(tid.clone()) };
    let draft = if is_coord { &s.draft } else { &s.thread_draft };
    let imgs = if is_coord { &s.draft_images } else { &s.thread_draft_images };
    let has_attachments = !imgs.is_empty() || !s.draft_pastes(compose_target).is_empty() || !s.notes(&hub_target).is_empty();
    let can_send = !paused && blocked_slash.is_none() && (!draft.text.trim().is_empty() || has_attachments);
    let placeholder = if paused { "Resume project to send" } else if is_coord { "Ask Coordinator about this artifact…" } else { "Message thread about this artifact…" };
    let submit_target = target.clone();
    let input = crate::listbox::plain_composer_area(k, draft, "Artifact chat message", placeholder, paused, 1, 5, Vec::new(), None, |f| {
        let tgt = submit_target.clone();
        let f = if is_coord { f.on_edit(|s: &mut UiState| &mut s.draft) } else { f.on_edit(|s: &mut UiState| &mut s.thread_draft) };
        f.pill_style(super::mention::chip_style(s, k))
            .pill_copy_text(super::mention::chip_copy)
            .on_input_paste(move |s: &mut UiState, c: &rune::ClipboardContent, _: &mut Tx| !paused && crate::compose::take_paste(s, compose_target, c))
            .on_submit(move |s: &mut UiState, _: &mut Tx| submit_drawer(s, &tgt))
    }).key("viewer-chat-input");
    let cite_name = artifact_name.to_owned();
    let cite_btn = Button::new("+ Cite file").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help(format!("Insert `{artifact_name}` into your message"))
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            let edit = if is_coord { &mut s.draft } else { &mut s.thread_draft };
            append_cite_file(edit, &cite_name);
            tx.focus("viewer-chat-input", false);
        }).build(k).press_scale(theme::motion::PRESS_SCALE).key("viewer-chat-cite");
    let send_target = target.clone();
    let send_variant = if !can_send { ButtonVariant::Outline } else if is_coord { ButtonVariant::Contrast } else { ButtonVariant::Submit };
    let send_help = if paused { "Resume project to send" } else { blocked_slash.unwrap_or("Send message (Enter)") };
    let send_btn = Button::new("Send").variant(send_variant).control_size(ControlSize::Regular).disabled(!can_send).help(send_help)
        .on_press(move |s: &mut UiState| submit_drawer(s, &send_target)).build(k).press_scale(theme::motion::PRESS_SCALE).key("viewer-chat-send");
    let slash_hint = blocked_slash.map(|msg| {
        row().key("viewer-chat-better-hint").w_full().px(10.0).pb(4.0)
            .child(theme::faint(k, msg).wrap().grow(1.0).shrink().min_w(0.0))
    });
    let box_el = col().w_full().radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_strong).pt(6.0)
        .children(composer_tiles_with_prefix(s, k, compose_target, "viewer-tile"))
        .children(crate::compose::paste_chips_with_prefix(s, k, compose_target, "viewer-pastes", "viewer-paste"))
        .child(input)
        .children(slash_hint)
        .child(row().w_full().px(10.0).pb(8.0).pt(4.0).gap(6.0).center_y().child(cite_btn).child(spacer()).child(send_btn));
    col().key("viewer-chat-composer").w_full().padding(10.0).gap(6.0).children(crate::prose::note_chips_with_prefix(s, k, &hub_target, "viewer-notes", "viewer-note")).child(box_el)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_threshold_upholds_centre_first_rule() {
        let floor = std::hint::black_box(STAGE_MIN_W);
        let threshold = std::hint::black_box(NARROW_THRESHOLD);
        assert_eq!(floor, 460.0);
        assert!(is_drawer_narrow(threshold - 1.0));
        assert!(!is_drawer_narrow(threshold));
        assert!(threshold - DRAWER_W - 1.0 >= floor);
    }

    #[test]
    fn artifact_kind_detects_html_and_images() {
        assert_eq!(ArtifactKind::from_path(Path::new("/tmp/prototype.html")), ArtifactKind::Html);
        assert_eq!(ArtifactKind::from_path(Path::new("/tmp/PROTOTYPE.HTM")), ArtifactKind::Html);
        assert_eq!(ArtifactKind::from_path(Path::new("/tmp/screen.png")), ArtifactKind::Image);
        assert_eq!(ArtifactKind::from_path(Path::new("/tmp/diagram.svg")), ArtifactKind::Image);
    }

    #[test]
    fn extract_html_title_parses_and_trims() {
        assert_eq!(html_review::extract_html_title("<html><head><TITLE>  Overview  Card </TITLE></head></html>").as_deref(), Some("Overview Card"));
        assert_eq!(html_review::extract_html_title("<html><body>No title</body></html>"), None);
    }

    #[test]
    fn open_defaults_quiet_and_binds_active_target() {
        let mut s = UiState::blank();
        open(&mut s, Path::new("/tmp/shot.png"));
        let v = s.viewer.as_ref().expect("viewer opened");
        assert!(!v.chat_open, "drawer is opt-in by default");
        assert_eq!(v.chat_target, ChatTarget::Coordinator);

        s.open_thread = Some("t-0042".into());
        open(&mut s, Path::new("/tmp/proto.html"));
        let v = s.viewer.as_ref().expect("viewer opened");
        assert_eq!(v.kind, ArtifactKind::Html);
        assert!(!v.chat_open);
        assert_eq!(v.chat_target, ChatTarget::Thread("t-0042".into()));
    }

    #[test]
    fn cite_file_preserves_mention_pills() {
        let mut edit = crate::view::mention::chips_from("Compare @t-0001 with this", |id| (id == "t-0001").then(|| "Design prototype".into()));
        edit.set_caret(0);
        append_cite_file(&mut edit, "prototype.html");
        assert_eq!(edit.pills().count(), 1, "mention pill mark must survive + Cite file");
        assert_eq!(crate::view::mention::wire(&edit), "Compare @t-0001 with this `prototype.html` ");
    }

    #[test]
    fn open_with_hint_does_not_navigate_away_and_caches_html_summary() {
        let dir = std::env::temp_dir().join("loom-test-viewer-cache");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("big-proto.html");
        let mut body = String::from("<html><head><title>Cached Proto</title></head><body>");
        body.push_str(&"x".repeat(32 * 1024));
        body.push_str("</body></html>");
        std::fs::write(&path, &body).unwrap();

        let mut s = UiState::blank();
        s.overview_open = true;
        s.open_thread = Some("t-0002".into());
        open_with_hint(&mut s, &path, Some("t-0001"));
        assert!(s.overview_open, "opening HTML viewer must not leave Overview");
        assert_eq!(s.open_thread.as_deref(), Some("t-0002"), "opening HTML viewer must not navigate open_thread");
        let v = s.viewer.as_ref().unwrap();
        let sum = v.html_summary.as_ref().expect("summary cached at open time");
        assert_eq!(sum.title.as_deref(), Some("Cached Proto"));
        assert_eq!(sum.size_bytes, body.len() as u64);
        assert!(sum.excerpt.len() <= 8 * 1024, "summary read is bounded to 8 KiB");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn layer_viewer_dismiss_restores_open_thread_draft_and_matches_owner() {
        let mut s = UiState::blank();
        s.current = Some("demo".into());
        s.open_thread = Some("t-0002".into());
        s.thread_draft = rune::TextEdit::new("Draft for t-0002");
        s.thread_draft_for = Some(("demo".into(), "t-0002".into()));
        open_with_hint(&mut s, Path::new("/tmp/proto.html"), Some("t-0001"));
        assert!(!thread_draft_matches(&s, "t-0001"), "drawer must not match another thread's draft");
        s.focus_thread_draft("t-0001");
        assert!(thread_draft_matches(&s, "t-0001"));
        assert_eq!(s.thread_draft.text, "");
        let mut tx = rune::Tx::default();
        assert!(crate::layers::dismiss_top(&mut s, &mut tx));
        assert!(s.viewer.is_none());
        assert_eq!(s.thread_draft.text, "Draft for t-0002");
        assert_eq!(s.thread_draft_for, Some(("demo".into(), "t-0002".into())));
    }

    #[test]
    fn viewer_tracks_owning_project_and_refuses_cross_project_or_btw() {
        let mut s = UiState::blank();
        s.current = Some("alpha".into());
        s.open_thread = Some("t-0001".into());
        s.thread_draft = rune::TextEdit::new("Alpha draft");
        s.thread_draft_for = Some(("alpha".into(), "t-0001".into()));
        open_with_hint(&mut s, Path::new("/tmp/alpha.html"), Some("t-0001"));
        assert_eq!(s.viewer.as_ref().and_then(|v| v.project_slug.as_deref()), Some("alpha"));
        assert!(viewer_project_matches(&s, s.viewer.as_ref().unwrap()));

        // Direct current-project mismatch disables drawer & blocks submit_drawer.
        s.current = Some("beta".into());
        assert!(!viewer_project_matches(&s, s.viewer.as_ref().unwrap()));
        submit_drawer(&mut s, &ChatTarget::Thread("t-0001".into()));
        assert!(s.pending_sends.is_empty());

        // Switching via select_project closes the viewer cleanly.
        s.current = Some("alpha".into());
        s.select_project("beta");
        assert!(s.viewer.is_none());

        // /btw in Coordinator drawer is refused with a visible explanation and leaves btw card unset.
        s.draft = rune::TextEdit::new("/btw what is the budget?");
        assert!(drawer_blocked_slash(&s, &ChatTarget::Coordinator).is_some());
        submit_drawer(&mut s, &ChatTarget::Coordinator);
        assert_eq!(s.draft.text, "/btw what is the budget?");
        assert!(s.view().is_none_or(|v| v.btw.is_none()));
    }

    #[test]
    fn drawer_messages_render_pending_local_bubbles_and_version_url_respects_selection() {
        let mut s = UiState::blank();
        s.current = Some("demo".into());
        let v = s.views.entry("demo".into()).or_default();
        v.conv.push(loom_core::model::ConvEntry { n: 1, ts: 0, body: ConvBody::Local { text: "Pending coord msg".into() } });
        v.transcripts.entry("t-0001".into()).or_default().push(loom_core::model::TranscriptItem { n: 1, ts: 0, body: Item::Local { text: "Pending thread msg".into() } });
        let coord_msgs = collect_drawer_messages(&s, &ChatTarget::Coordinator, None);
        assert_eq!(coord_msgs, vec![(true, Some("Sending…"), "You".into(), "Pending coord msg".into())]);
        let thread_msgs = collect_drawer_messages(&s, &ChatTarget::Thread("t-0001".into()), None);
        assert_eq!(thread_msgs, vec![(true, Some("Sending…"), "You".into(), "Pending thread msg".into())]);

        assert_eq!(html_review::bar_url_for_version("http://127.0.0.1:41234/r/tok/view/3", Some(1)), "http://127.0.0.1:41234/r/tok/view/1");
        assert_eq!(html_review::bar_url_for_version("http://127.0.0.1:41234/r/tok/view/3", None), "http://127.0.0.1:41234/r/tok/view/3");
        let sess = html_review::ReviewSession {
            slug: "demo".into(), tid: "t-0001".into(), thread_title: "Proto".into(), artifact_name: "proto.html".into(),
            versions: vec![
                html_review::ServedVersion { version: 1, turn: 1, added: 0, sha_short: "aaaa".into(), root: PathBuf::from("/tmp/v1"), entry_rel: "proto.html".into(), allowed_rels: None },
                html_review::ServedVersion { version: 2, turn: 2, added: 1, sha_short: "bbbb".into(), root: PathBuf::from("/tmp/v2"), entry_rel: "proto.html".into(), allowed_rels: None },
            ],
            seen_batches: Default::default(),
        };
        assert_eq!(html_review::version_matching_path(&sess, Path::new("/tmp/v1/proto.html")), Some(1));
        assert_eq!(html_review::version_matching_path(&sess, Path::new("/tmp/v2/proto.html")), Some(2));
    }

    #[test]
    fn previewable_artifacts_filter_sort_and_toggle_side_by_side() {
        let mk = |id: &str, path: &str, origin: &str, tid: Option<&str>, added: i64| loom_core::model::LibItem {
            id: id.into(), path: path.into(), origin: origin.into(), thread: tid.map(str::to_owned),
            size: 1024, sha256: "abc".into(), added, versions: Vec::new(),
        };
        let lib = vec![
            mk("1", "artifacts/t-0001/notes.md", "thread", Some("t-0001"), 10),
            mk("2", "artifacts/t-0001/shot.png", "thread", Some("t-0001"), 20),
            mk("3", "artifacts/t-0001/proto.html", "thread", Some("t-0001"), 15),
            mk("4", "files/user.html", "user", None, 30),
            mk("5", "artifacts/t-0002/other.html", "thread", Some("t-0002"), 40),
        ];
        let items = thread_preview_artifacts(&lib, "t-0001");
        assert_eq!(items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["3", "2"], "HTML prototypes sort before images and exclude non-previewable/user/other-thread items");

        let mut s = UiState::blank();
        s.current = Some("demo".into());
        let p = PathBuf::from("/tmp/toggle-proto.html");
        assert!(!is_open_on(&s, &p));
        toggle_side_by_side(&mut s, &p, Some("t-0001"));
        assert!(is_open_on(&s, &p));
        assert!(s.viewer.as_ref().is_some_and(|v| v.chat_open && v.chat_target == ChatTarget::Thread("t-0001".into())));
        toggle_side_by_side(&mut s, &p, Some("t-0001"));
        assert!(s.viewer.is_none(), "second toggle closes the viewer cleanly");

        let dup_a = mk("a", "artifacts/t-0001/mobile/index.html", "thread", Some("t-0001"), 10);
        let dup_b = mk("b", "artifacts/t-0001/desktop/index.html", "thread", Some("t-0001"), 20);
        let other = mk("c", "artifacts/t-0002/index.html", "thread", Some("t-0002"), 30);
        let sibs = [&dup_a, &dup_b];
        assert_eq!(artifact_a11y_name(&dup_a, "Checkout", &sibs), "mobile/index.html (Checkout)");
        assert_eq!(artifact_a11y_name(&dup_b, "Checkout", &sibs), "desktop/index.html (Checkout)");
        assert_eq!(artifact_a11y_name(&other, "Billing", &[&other]), "index.html (Billing)");
    }
}
