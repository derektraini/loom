//! Loom's dialogs and toasts.
//!
//! They are built as the kit's `Dialog` and `Toast` are: the same element keys (`<key>-dialog`,
//! `<key>-layer`, `<key>-scrim`, `header`, `body`, `close`), the same modal stack (Escape, a
//! click outside, focus trap and focus return belong to Rune), and the same 16 pt header. Three
//! things differ, and they are why Loom draws its own:
//!
//! - The close button comes from `theme::icon_button`, so it has a tooltip as every other
//!   icon-only control in Loom does (the kit's has an accessible name only).
//! - The title is Title (14 pt Medium), never the kit's 15 pt with a description: Loom has no
//!   size above 14 pt (DESIGN.md, The No Display Rule). A description is Small Wrap muted.
//! - The panel is the Overview sheet's: Raised fill in dark, Paper Pane with a strong edge in
//!   light (DESIGN.md, Light overlays), so every dialog in the app is the same object.
//! - The dialog insets its body, not each caller: 16 pt at the sides and bottom, and only 4 pt
//!   under the header, so the title and the first field read as one group.

use crate::state::UiState;
use crate::theme;
use rune::{El, Transition, col, el, row, text};
use rune_kit::Kit;

/// What runs when the dialog closes.
type CloseFn = std::rc::Rc<dyn Fn(&mut UiState)>;

#[derive(Clone, Copy)]
enum DialogHeight {
    Standard,
    Fit,
    Fixed(f32),
    Max(f32),
}

/// A modal dialog, opened by the app's own state (see the module doc).
pub struct Dialog {
    key: String,
    title: String,
    description: Option<String>,
    subtitle: Option<String>,
    body: Vec<El>,
    open: bool,
    width: f32,
    height: DialogHeight,
    bleed: bool,
    close: Option<CloseFn>,
}

/// The kit's standard dialog height, for a dialog that does not fit its content.
const STANDARD_H: f32 = 368.0;
/// The panel's padding at the top, sides and bottom, as the kit's.
const PAD: f32 = theme::SHEET_PAD;
/// The space between the header and the body: small, so the title leads into the form.
const BODY_TOP: f32 = 4.0;

impl Dialog {
    pub fn new(key: impl Into<String>, title: impl Into<String>) -> Dialog {
        Dialog { key: key.into(), title: title.into(), description: None, subtitle: None, body: Vec::new(), open: false, width: 480.0, height: DialogHeight::Standard, bleed: false, close: None }
    }
    pub fn open(mut self, open: bool) -> Dialog { self.open = open; self }
    pub fn description(mut self, d: impl Into<String>) -> Dialog { self.description = Some(d.into()); self }
    /// One Muted Small line under the title, cut at the end with the whole line on hover: what
    /// the dialog is about (the thread whose checkpoints these are).
    pub fn subtitle(mut self, s: impl Into<String>) -> Dialog { self.subtitle = Some(s.into()); self }
    pub fn child(mut self, body: El) -> Dialog { self.body.push(body); self }
    pub fn width(mut self, w: f32) -> Dialog { self.width = w; self }
    /// A sheet's fixed height (the window still caps it), for a body that scrolls inside it.
    pub fn height(mut self, h: f32) -> Dialog { self.height = DialogHeight::Fixed(h); self }
    /// Size the panel to its content up to `h` points, scrolling inside once content exceeds `h`.
    pub fn max_height(mut self, h: f32) -> Dialog { self.height = DialogHeight::Max(h); self }
    /// The body runs to the panel's sides and bottom: a scrolling list sets its own padding, so
    /// its scroll bar sits at the panel's edge.
    pub fn bleed(mut self) -> Dialog { self.bleed = true; self }
    /// Size the panel to its content, not the standard height (a confirmation, a short form).
    pub fn fit(mut self) -> Dialog { if !matches!(self.height, DialogHeight::Fixed(_)) { self.height = DialogHeight::Fit; } self }
    /// What the close button, Escape and a click outside do. Without it the dialog closes only
    /// from its own controls, and shows no close button.
    pub fn on_close(mut self, f: impl Fn(&mut UiState) + 'static) -> Dialog { self.close = Some(std::rc::Rc::new(f)); self }

    pub fn build(self, k: &Kit, layer: &mut Vec<El>) {
        if !self.open {
            return;
        }
        let mut title = col().grow(1.0).shrink().min_w(0.0).gap(4.0).child(text(self.title.clone()).font(k.ty.body_medium).color(k.c.text_base).wrap().w_full());
        if let Some(d) = &self.description {
            title = title.child(text(d.clone()).font(k.ty.caption()).color(k.c.text_muted).wrap().w_full());
        }
        if let Some(sub) = &self.subtitle {
            title = title.child(crate::trunc::end(text(sub.clone()).key("subtitle").font(k.ty.small).color(k.c.text_muted), sub.clone()));
        }
        let mut header = row().key("header").w_full().pt(PAD).px(PAD).gap(8.0).items_start().child(title);
        if let Some(close) = self.close.clone() {
            // Lifted 2 pt so its 24 pt box centres on the title's first line.
            header = header.child(theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close").on_press(move |s: &mut UiState| close(s)).build().key("close").mt(-2.0).mr(-2.0));
        }
        let body = col().key("body").w_full().shrink().min_h(0.0).pt(BODY_TOP);
        let body = if self.bleed { body } else { body.px(PAD).pb(PAD) }.children(self.body);
        let (panel, body) = match self.height {
            DialogHeight::Fixed(h) => (col().h(h), body.grow(1.0)),
            DialogHeight::Max(h) => (col().max_h(h), body),
            DialogHeight::Fit => (col(), body),
            DialogHeight::Standard => (col().h(STANDARD_H), body.grow(1.0)),
        };
        let panel = panel
            .key(format!("{}-dialog", self.key))
            .role("dialog")
            .label(self.title.clone())
            .description(self.description.clone().or(self.subtitle.clone()).unwrap_or_default())
            .w_full()
            .max_w(self.width)
            .shrink()
            .min_h(0.0)
            .radius(k.radius.lg)
            .fill(if k.dark { k.c.layer_02 } else { k.c.bg_base })
            .border(1.0, k.c.border_strong)
            .clip_rounded(k.radius.lg)
            .child(header)
            .child(body);
        let panel = match self.close {
            Some(close) => panel.modal(true, move |s: &mut UiState| close(s)),
            None => panel.modal_trap(),
        };
        let panel = k.elevate(panel, &k.elevation.overlay);
        let fade = |e: El| e.transition(Transition::opacity()).transition_motion(theme::motion::ease_out(theme::motion::POPOVER), theme::motion::ease_out(theme::motion::POPOVER * theme::motion::EXIT_RATIO));
        layer.push(fade(el().key(format!("{}-scrim", self.key)).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(k.c.scrim).a11y_hidden()));
        layer.push(fade(col().key(format!("{}-layer", self.key)).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).padding(16.0).center().child(panel)));
    }
}

/// The lines a toast's text wraps to before it ends with "…".
const TOAST_LINES: usize = 4;

/// One toast, as the kit's `Toast` with a title, optional middle-truncated error location,
/// optional action button, and a close button with a tooltip.
pub fn toast(k: &Kit, key: String, title: String, error_loc: Option<String>, action: Option<El>, close: impl Fn(&mut UiState) + 'static) -> El {
    // `wrap_anywhere`: a path or link with no spaces breaks inside itself instead of running out
    // past the card. Past four lines it ends with "…" and the whole text is the tooltip.
    let title_el = text(title.clone()).key("title").font(k.ty.ui_medium).color(k.c.text_base).wrap_anywhere().w_full();
    let loc_el = error_loc.map(|loc| {
        crate::trunc::middle(text(loc.clone()).key("toast-loc").font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted), loc).w_full()
    });
    let words = col().key("content").grow(1.0).shrink().min_w(0.0).gap(4.0).a11y_hidden().child(crate::trunc::end_lines(title_el, title.clone(), TOAST_LINES)).children(loc_el);
    let close = theme::icon_button(k, &rune_kit::glyphs::CLOSE, format!("Dismiss: {title}")).help("Dismiss").on_press(close).build().key("close").mt(-2.0).mr(-2.0);
    let top = row().key("top").w_full().gap(12.0).items_start().child(words).children(action.map(|a| a.mt(-2.0))).child(close);
    let root = col().key(key).role("status").label(title).w(340.0).padding(12.0).radius(k.radius.lg).fill(if k.dark { k.c.layer_02 } else { k.c.bg_base }).border(1.0, k.c.border_strong);
    k.elevate(root, &k.elevation.floating).child(top).transition(Transition::move_edge(rune::Edge::Bottom)).motion(rune::Spring::new(0.28, 0.0))
}

fn submit_fork(s: &mut UiState) {
    let d = std::mem::take(&mut s.fork_dialog);
    if !d.open || d.slug.is_empty() || d.tid.is_empty() {
        return;
    }
    let prompt = Some(d.prompt.text.trim().to_owned()).filter(|p| !p.is_empty());
    s.send(loom_core::hub::Command::ForkThread { slug: d.slug, tid: d.tid, prompt });
}

/// Compact 1-field modal to fork a worktree thread from its committed HEAD without disturbing the original.
pub fn fork_thread_dialog(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let d = &s.fork_dialog;
    if !d.open {
        return;
    }
    let prompt = rune_kit::Field::new()
        .label("First prompt (optional)")
        .control(
            rune_kit::TextInput::new(&d.prompt)
                .label("Optional prompt for the forked thread")
                .placeholder("Leave blank to open an idle worktree seeded with context")
                .width(None)
                .on_edit(|s: &mut UiState| &mut s.fork_dialog.prompt)
                .on_submit(|s: &mut UiState, _: &mut rune::Tx| submit_fork(s))
                .build(k)
                .key("fork-prompt"),
        )
        .build(k);
    let footer = row()
        .w_full()
        .pt(6.0)
        .gap(8.0)
        .center_y()
        .child(rune::spacer())
        .child(
            rune_kit::Button::new("Cancel")
                .variant(rune_kit::ButtonVariant::Ghost)
                .control_size(rune_kit::ControlSize::Regular)
                .on_press(|s: &mut UiState| s.fork_dialog = crate::state::ForkDialog::default())
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("fork-cancel"),
        )
        .child(
            rune_kit::Button::new("Fork thread")
                .variant(rune_kit::ButtonVariant::Contrast)
                .control_size(rune_kit::ControlSize::Regular)
                .on_press(|s: &mut UiState| submit_fork(s))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("fork-submit"),
        );
    Dialog::new("fork-thread", "Fork into new worktree")
        .subtitle(d.source_title.clone())
        .description("Duplicates committed HEAD into an independent worktree. Uncommitted edits stay in the original thread.")
        .fit()
        .width(440.0)
        .open(true)
        .on_close(|s: &mut UiState| s.fork_dialog = crate::state::ForkDialog::default())
        .child(col().w_full().gap(10.0).child(prompt).child(footer))
        .build(k, layer);
}

fn submit_checkout_pr(s: &mut UiState) {
    let pr_ref = s.checkout_pr_dialog.pr_ref.text.trim().to_owned();
    if pr_ref.is_empty() {
        return;
    }
    let d = std::mem::take(&mut s.checkout_pr_dialog);
    if !d.open || d.slug.is_empty() {
        return;
    }
    let prompt = Some(d.prompt.text.trim().to_owned()).filter(|p| !p.is_empty());
    s.send(loom_core::hub::Command::Pr {
        slug: d.slug,
        op: loom_core::hub::PrOp::Checkout { repo: d.repo, pr_ref, prompt },
    });
}

fn checkout_pr_repo_picker(k: &Kit, repos: &[String], active_repo: Option<&str>) -> El {
    let mut picker = row().key("checkout-pr-repos").w_full().gap(6.0).flex_wrap().center_y();
    for name in repos {
        let selected = active_repo == Some(name.as_str());
        let r = name.clone();
        picker = picker.child(
            rune_kit::Button::new(name.clone())
                .variant(if selected { rune_kit::ButtonVariant::Neutral } else { rune_kit::ButtonVariant::Outline })
                .control_size(rune_kit::ControlSize::Regular)
                .on_press(move |s: &mut UiState| s.checkout_pr_dialog.repo = Some(r.clone()))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key(format!("checkout-pr-repo:{name}")),
        );
    }
    rune_kit::Field::new().label("Repository").control(picker).build(k)
}

fn checkout_pr_footer(k: &Kit, can_submit: bool) -> El {
    row()
        .w_full()
        .pt(6.0)
        .gap(8.0)
        .center_y()
        .child(rune::spacer())
        .child(
            rune_kit::Button::new("Cancel")
                .variant(rune_kit::ButtonVariant::Ghost)
                .control_size(rune_kit::ControlSize::Regular)
                .on_press(|s: &mut UiState| s.checkout_pr_dialog = crate::state::CheckoutPrDialog::default())
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("checkout-pr-cancel"),
        )
        .child(
            rune_kit::Button::new("Check out PR")
                .variant(rune_kit::ButtonVariant::Contrast)
                .control_size(rune_kit::ControlSize::Regular)
                .disabled(!can_submit)
                .help(if can_submit { "Fetch the pull request into a new worktree thread" } else { "Enter a pull request number or URL first" })
                .on_press(|s: &mut UiState| submit_checkout_pr(s))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("checkout-pr-submit"),
        )
}

/// Modal to fetch a GitHub PR (`#123` or URL) into a new independent worktree thread.
pub fn checkout_pr_dialog(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    let d = &s.checkout_pr_dialog;
    if !d.open {
        return;
    }
    let repos: Vec<String> = s
        .projects
        .iter()
        .find(|p| p.slug == d.slug)
        .map(|p| p.repos.iter().map(|r| r.name.clone()).collect())
        .unwrap_or_default();
    let active_repo = d.repo.clone().or_else(|| repos.first().cloned());
    let pr_field = rune_kit::Field::new()
        .label("Pull request number or URL")
        .control(
            rune_kit::TextInput::new(&d.pr_ref)
                .label("Pull request number or URL")
                .placeholder("#42 or https://github.com/owner/repo/pull/42")
                .width(None)
                .on_edit(|s: &mut UiState| &mut s.checkout_pr_dialog.pr_ref)
                .on_submit(|s: &mut UiState, _: &mut rune::Tx| submit_checkout_pr(s))
                .build(k)
                .key("checkout-pr-ref"),
        )
        .build(k);
    let mut body = col().w_full().gap(10.0).child(pr_field);
    if repos.len() > 1 {
        body = body.child(checkout_pr_repo_picker(k, &repos, active_repo.as_deref()));
    }
    let prompt_field = rune_kit::Field::new()
        .label("First prompt (optional)")
        .control(
            rune_kit::TextInput::new(&d.prompt)
                .label("Optional prompt for the checked-out PR thread")
                .placeholder("Leave blank to inspect the PR in Review")
                .width(None)
                .on_edit(|s: &mut UiState| &mut s.checkout_pr_dialog.prompt)
                .on_submit(|s: &mut UiState, _: &mut rune::Tx| submit_checkout_pr(s))
                .build(k)
                .key("checkout-pr-prompt"),
        )
        .build(k);
    let can_submit = !d.pr_ref.text.trim().is_empty();
    Dialog::new("checkout-pr", "Check out pull request")
        .description("Fetches the PR commit into a fresh local worktree on `origin` and auto-links stacked PRs.")
        .fit()
        .width(460.0)
        .open(true)
        .on_close(|s: &mut UiState| s.checkout_pr_dialog = crate::state::CheckoutPrDialog::default())
        .child(body.child(prompt_field).child(checkout_pr_footer(k, can_submit)))
        .build(k, layer);
}
