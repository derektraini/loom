//! Project Settings: General / Workflow / Environment / Manage, as a full-window page (Cmd+;).
//! App-wide settings live in Loom Settings (`loom_settings`).

use crate::focus_recovery::{self, RecoveryItem};
use crate::state::{Confirm, LoomTab, SETTINGS_TABS, Screen, SettingField, SettingsTab, UiState};
use crate::theme;
use crate::trunc;
use loom_core::autopilot::{AutopilotAdvisorThreshold, MAX_MAX_LOOPS, MIN_MAX_LOOPS, RebasePolicy, clamp_max_loops};
use loom_core::hub::{Command, ProjectEdit, Revoke};
use loom_core::model::*;
use loom_core::usage;
use rune::{Cx, El, FileDialogOptions, ScrollSpec, TextEdit, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SegmentedControl, Select, Switch, TextArea, TextInput};

pub(super) const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
pub(super) fn permission_mode_options() -> Vec<(String, String)> {
    vec![("acceptEdits".into(), "Accept edits".into()), ("manual".into(), "Manual".into()), ("auto".into(), "Auto".into())]
}
/// Concise 1-line description shared by Project Settings and Loom Settings.
pub(super) const PERMISSION_MODE_DESC: &str = "Accept edits asks before running commands. Manual asks on edits and commands. Auto asks only on high-risk calls.";
/// The notification choices as the pickers show them.
pub(super) const NOTIFY_LABELS: [&str; 3] = ["When needed", "Every turn", "Off"];
pub const AUTOPILOT_KEY: &str = "settings-autopilot-section";
pub(super) const AUTOPILOT_LOOP_LABELS: [&str; 5] = ["1", "2", "3", "4", "5"];
pub(super) fn autopilot_thresh_labels() -> [&'static str; 3] { AutopilotAdvisorThreshold::ALL.map(AutopilotAdvisorThreshold::label) }
pub(super) fn autopilot_rebase_labels() -> [&'static str; 2] { RebasePolicy::ALL.map(RebasePolicy::label) }

pub(super) fn notify_label(m: NotifyMode) -> &'static str {
    match m {
        NotifyMode::Default => "When needed",
        NotifyMode::EveryTurn => "Every turn",
        NotifyMode::Off => "Off",
    }
}

pub(super) fn notify_mode(label: &str) -> NotifyMode {
    match label.to_ascii_lowercase().as_str() {
        "every turn" => NotifyMode::EveryTurn,
        "off" => NotifyMode::Off,
        _ => NotifyMode::Default,
    }
}

fn patch(s: &mut UiState, edit: ProjectEdit) {
    if let Some(slug) = s.current.clone() {
        s.send(Command::UpdateProject { slug, edit });
    }
}

/// A picker or switch applies at once: send it and say "Saved" beside it.
fn apply(s: &mut UiState, key: &str, edit: ProjectEdit) {
    patch(s, edit);
    s.mark_saved(key);
}

/// The brief "Saved" beside a setting that was just applied, when it is showing.
pub(super) fn saved_mark(s: &UiState, k: &Kit, key: &str) -> Option<El> {
    s.saved_shown(key).then(|| theme::motion::appear(text("Saved").key(format!("settings-saved:{key}")).font(k.ty.text_xsmall_medium).color(k.c.success.icon).nowrap(), theme::motion::CARD))
}

/// A control with its "Saved" mark in front of it.
pub(super) fn with_saved(s: &UiState, k: &Kit, key: &str, control: El) -> El {
    row().gap(8.0).center_y().children(saved_mark(s, k, key)).child(control)
}

/// A labelled text field: the label, a 1-line helper, and the field.
fn field(s: &UiState, k: &Kit, label: &str, desc: &str, key: &str, control: El) -> El {
    let head = row().w_full().min_h(16.0).gap(8.0).center_y().child(text(label.to_owned()).font(rune::TextStyle { line_height: 16.0, ..k.ty.ui_medium }).color(k.c.text_base)).child(spacer()).children(saved_mark(s, k, key)).a11y_hidden();
    let mut c = col().role("group").label(label.to_owned()).gap(8.0).w_full().child(head);
    if !desc.is_empty() {
        c = c.description(desc.to_owned()).child(text(desc.to_owned()).font(k.ty.caption()).color(k.c.text_muted).wrap().w_full().a11y_hidden());
    }
    let write = crate::state::setting_write_key(key);
    c.child(control).children((write != "settings-repos").then(|| super::write_error(s, k, write)).flatten())
}

/// Escape in a settings field restores the saved value; otherwise falls through to Back.
fn escape_restores(f: SettingField) -> impl Fn(&mut UiState, &rune::KeyEvent, &mut Tx) -> bool + 'static {
    move |s: &mut UiState, ev: &rune::KeyEvent, _: &mut Tx| matches!(ev.key, rune::Key::Escape) && s.restore_setting(f)
}

/// The text input of a one-line setting: commits on blur and on Enter.
fn line_input(current: &TextEdit, k: &Kit, f: SettingField, key: &str, label: &str, placeholder: &str, edit: impl for<'a> Fn(&'a mut UiState) -> &'a mut TextEdit + 'static) -> El {
    TextInput::new(current)
        .label(label.to_owned())
        .placeholder(placeholder.to_owned())
        .width(None)
        .on_edit(edit)
        .on_submit(move |s: &mut UiState, _: &mut Tx| s.commit_setting(f))
        .on_blur(move |s: &mut UiState, _: &mut Tx| s.commit_setting(f))
        .on_key(escape_restores(f))
        .build(k)
        .key(key.to_owned())
}

/// The text area of a multi-line setting: commits on blur and on Cmd+Enter.
fn area_input(edit: &TextEdit, f: SettingField, label: &str, rows: usize, on_edit: fn(&mut UiState) -> &mut TextEdit) -> TextArea {
    TextArea::new(edit)
        .label(label.to_owned())
        .width(None)
        .rows(rows)
        .on_edit(on_edit)
        .on_submit(move |s: &mut UiState, _: &mut Tx| s.commit_setting(f))
        .on_blur(move |s: &mut UiState, _: &mut Tx| s.commit_setting(f))
        .on_key(escape_restores(f))
}

pub fn page(s: &UiState, cx: &mut Cx<UiState>, k: &Kit, layer: &mut Vec<El>) -> El {
    let Some(p) = s.project() else { return col() };
    let selected = SETTINGS_TABS.iter().position(|(t, _)| *t == s.settings_tab).unwrap_or(0);
    let labels: Vec<&str> = SETTINGS_TABS.iter().map(|(_, l)| *l).collect();
    // `scrolls(false)`: rune-kit's scrolling tab viewport clips the groove's border; the tabs fit.
    let seg_k = theme::segmented_kit(k);
    let tabs = SegmentedControl::new(&labels, Some(selected)).label("Settings section").fit().as_tabs().scrolls(false).on_pick(|s: &mut UiState, i, tx| { tx.instant(); s.set_settings_tab(SETTINGS_TABS[i.min(SETTINGS_TABS.len() - 1)].0); }).build(&seg_k).key("settings-tabs");
    let content = match s.settings_tab {
        SettingsTab::General => general(s, k, p),
        SettingsTab::Workflow => workflow(s, k, p, layer),
        SettingsTab::Environment => environment(s, k, p),
        SettingsTab::Manage => manage(s, k, p),
    };
    let tabs_bar = row().w_full().justify_center().px(24.0).py(12.0).child(row().w_full().max_w(super::SETTINGS_COLUMN).child(tabs));
    let body = col().key("settings").w_full().h_full().min_h(0.0).child(tabs_bar).child(k.scroll_bar(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).scroll_margin(theme::SCROLL_FADE).child(col().w_full().items_center().px(24.0).pt(12.0).pb(32.0).child(col().w_full().max_w(super::SETTINGS_COLUMN).gap(18.0).child(content)))));
    let back = Button::new("Back").variant(ButtonVariant::Ghost).icon(&theme::BACK).on_press(|s: &mut UiState| s.leave_settings()).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-back");
    let loom = Button::new("Loom Settings").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(|s: &mut UiState| s.open_loom_settings()).build(k).press_scale(crate::theme::motion::PRESS_SCALE).help("App-wide defaults (⌘,)").key("settings-open-loom");
    super::surface(cx, s, k, back, "Project Settings".to_owned(), vec![loom], body)
}

/// One muted line that points to the other settings page, with a button that opens it.
pub(super) fn cross_link(k: &Kit, key: &str, words: &str, button: &str, open: fn(&mut UiState)) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .gap(12.0)
        .center_y()
        .child(text(words.to_owned()).font(k.ty.caption()).color(k.c.text_muted).wrap().grow(1.0).shrink())
        .child(Button::new(button.to_owned()).variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(open).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("{key}-open")))
}

pub(super) fn section(k: &Kit, title: &str, hint: &str) -> El {
    let mut c = col().w_full().gap(3.0).pt(6.0).child(text(title.to_owned()).font(k.ty.body_medium).color(k.c.text_base));
    if !hint.is_empty() {
        c = c.child(text(hint.to_owned()).font(k.ty.caption()).color(k.c.text_muted).wrap());
    }
    c
}

/// One labelled setting: a resting card with the control at its end.
pub(super) fn setting(k: &Kit, title: &str, desc: &str, control: El) -> El {
    setting_with_footer(k, title, desc, control, Vec::new())
}

/// A setting card with optional hairline-separated footer rows inside the same card.
pub(super) fn setting_with_footer(k: &Kit, title: &str, desc: &str, control: El, footer: Vec<El>) -> El {
    let head = row().w_full().gap(12.0).center_y().child(col().grow(1.0).shrink().gap(2.0).child(text(title.to_owned()).font(k.ty.ui_medium).color(k.c.text_base)).children((!desc.is_empty()).then(|| text(desc.to_owned()).font(k.ty.caption()).color(k.c.text_muted).wrap()))).child(control);
    let mut body = col().w_full().py(10.0).px(theme::CARD_PAD).gap(8.0).child(head);
    if !footer.is_empty() {
        body = body.child(rune::hairline(k.c.border_weak).w_full()).children(footer);
    }
    theme::lifted_card(k).child(body)
}

/// The key name of an overridable setting, and the Loom Settings tab that holds its default.
pub(super) fn override_name(f: Overridable) -> (&'static str, LoomTab) {
    match f {
        Overridable::Coordinator => ("coordinator", LoomTab::Agents),
        Overridable::Threads => ("threads", LoomTab::Agents),
        Overridable::Advisor => ("advisor", LoomTab::Agents),
        Overridable::AdvisorReview => ("advisor-review", LoomTab::Agents),
        Overridable::PermissionMode => ("permission-mode", LoomTab::Agents),
        Overridable::MaxParallel => ("max-parallel", LoomTab::Agents),
        Overridable::RequireGoAhead => ("go-ahead", LoomTab::Agents),
        Overridable::AutoContinueOnLimit => ("auto-continue", LoomTab::Agents),
        Overridable::PullRequests => ("pull-requests", LoomTab::Agents),
        Overridable::PrLandingMode => ("pr-landing-mode", LoomTab::Agents),
        Overridable::SafeguardNudge => ("safeguard-nudge", LoomTab::Agents),
        Overridable::Autopilot => ("autopilot", LoomTab::Agents),
        Overridable::AutopilotAdvisorThreshold => ("autopilot-threshold", LoomTab::Agents),
        Overridable::AutopilotMaxLoops => ("autopilot-max-loops", LoomTab::Agents),
        Overridable::AutopilotFixVerification => ("autopilot-fix-verification", LoomTab::Agents),
        Overridable::AutopilotRebasePolicy => ("autopilot-rebase-policy", LoomTab::Agents),
        Overridable::Notifications => ("notifications", LoomTab::General),
        Overridable::MemoryEnabled => ("memory", LoomTab::Agents),
    }
}

/// What a setting is called in words, for the "Reset all" dialog.
pub(super) fn override_label(f: Overridable) -> &'static str {
    match f {
        Overridable::Coordinator => "Coordinator",
        Overridable::Threads => "Threads",
        Overridable::Advisor => "Advisor",
        Overridable::AdvisorReview => "Pre-land review",
        Overridable::PermissionMode => "Permission mode",
        Overridable::MaxParallel => "Threads running at once",
        Overridable::RequireGoAhead => "Ask before starting threads",
        Overridable::AutoContinueOnLimit => "Continue when limits reset",
        Overridable::PullRequests => "Pull requests",
        Overridable::PrLandingMode => "PR landing mode",
        Overridable::SafeguardNudge => "Nudge on unverified safeguards",
        Overridable::Autopilot => "Auto-pilot",
        Overridable::AutopilotAdvisorThreshold => "Auto-pilot Advisor threshold",
        Overridable::AutopilotMaxLoops => "Auto-pilot max retry loops",
        Overridable::AutopilotFixVerification => "Auto-pilot fix failed verification",
        Overridable::AutopilotRebasePolicy => "Auto-pilot rebase timing",
        Overridable::Notifications => "Notifications",
        Overridable::MemoryEnabled => "Project memory",
    }
}

/// Under an overridable setting: "Uses Loom default" or "Overridden" with Reset.
fn scope_note(k: &Kit, p: &Project, f: Overridable, saved: &'static str) -> El {
    let (name, tab) = override_name(f);
    let field = override_label(f);
    let line = row().key(format!("settings-scope:{name}")).gap(6.0).center_y();
    if p.overrides(f) {
        let reset = Button::new("Reset to default")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut UiState| apply(s, saved, ProjectEdit::Reset(vec![f])))
            .build(k)
            .press_scale(crate::theme::motion::PRESS_SCALE)
            .label(format!("Reset {field} to default"))
            .help("Use the Loom default again")
            .key(format!("settings-reset:{name}"));
        line.child(text("Overridden").key(format!("settings-overridden:{name}")).font(k.ty.text_xsmall_medium).color(k.c.text_muted)).child(reset)
    } else {
        let open = Button::new("Change default")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut UiState| {
                s.open_loom_settings();
                s.set_loom_tab(tab);
            })
            .build(k)
            .press_scale(crate::theme::motion::PRESS_SCALE)
            .label(format!("Change default for {field}"))
            .help("Open default in Loom Settings (⌘,)")
            .key(format!("settings-default-link:{name}"));
        line.child(text("Uses Loom default").key(format!("settings-inherited:{name}")).font(k.ty.text_xsmall_medium).color(k.c.text_faint)).child(open)
    }
}

/// An overridable setting card.
fn scoped(k: &Kit, p: &Project, f: Overridable, saved: &'static str, title: &str, desc: &str, control: El) -> El {
    theme::lifted_card(k).child(
        row()
            .w_full()
            .py(10.0)
            .px(14.0)
            .gap(12.0)
            .center_y()
            .child(col().grow(1.0).shrink().gap(2.0).child(text(title.to_owned()).font(k.ty.ui_medium).color(k.c.text_base)).children((!desc.is_empty()).then(|| text(desc.to_owned()).font(k.ty.caption()).color(k.c.text_muted).wrap())).child(scope_note(k, p, f, saved)))
            .child(control),
    )
}

/// Summary banner with Reset all when this project overrides any Loom defaults.
fn overrides_bar(k: &Kit, p: &Project) -> Option<El> {
    let all: Vec<Overridable> = Overridable::ALL.into_iter().filter(|f| p.overrides(*f)).collect();
    let n = all.len();
    if n == 0 {
        return None;
    }
    let slug = p.slug.clone();
    let words = format!("{} overridden for this project.", loom_core::words::plural_with(n, "setting", "settings"));
    Some(
        row()
            .key("settings-overrides")
            .w_full()
            .gap(12.0)
            .center_y()
            .child(text(words).key("settings-overrides-count").font(k.ty.caption()).color(k.c.text_muted).wrap().grow(1.0).shrink())
            .child(
                Button::new("Reset all to defaults")
                    .variant(ButtonVariant::Outline)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut UiState| s.confirm = Some(Confirm::ResetOverrides { slug: slug.clone(), fields: all.clone() }))
                    .build(k)
                    .press_scale(crate::theme::motion::PRESS_SCALE)
                    .key("settings-reset-all"),
            ),
    )
}

/// The model choices for `provider` as `(id, label)`.
pub(super) fn model_options_for(s: &UiState, provider: &str, current: &str) -> Vec<(String, String)> {
    let models = s.picker_models_for(provider, &[current]);
    if !models.is_empty() {
        let labels = loom_engine::model_labels(provider, &models);
        return models.into_iter().zip(labels).collect();
    }
    Vec::new()
}

/// The thinking levels `model` on `provider` offers, weakest first.
pub(crate) fn effort_options_for(s: &UiState, provider: &str, model: &str) -> Vec<String> {
    if let Some(levels) = s.probe(provider).and_then(|p| p.model_thinking.get(model))
        && !levels.is_empty()
    {
        return levels.clone();
    }
    EFFORTS.iter().map(|e| (*e).to_owned()).collect()
}

/// Effort picker `(id, Sentence-case label)` pairs for `select_labeled`.
pub(super) fn effort_select_options(levels: &[String]) -> Vec<(String, String)> {
    levels.iter().map(|l| (l.clone(), super::model_deck::effort_spoken(l))).collect()
}

/// The effort to keep when the model changes.
pub(crate) fn fit_effort(levels: &[String], current: &str) -> String {
    const ORDER: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
    if levels.is_empty() || levels.iter().any(|l| l == current) {
        return current.to_owned();
    }
    let rank = |l: &str| ORDER.iter().position(|o| *o == l).unwrap_or(3);
    let want = rank(current);
    levels.iter().min_by_key(|l| (rank(l).abs_diff(want), std::cmp::Reverse(rank(l)))).cloned().unwrap_or_else(|| current.to_owned())
}

/// The Effort setting's 1-line helper.
pub(crate) fn effort_desc(levels: &[String], usual: &'static str) -> &'static str {
    if levels.len() == 1 && levels[0] == "off" { "Effort is off for this model." } else { usual }
}

pub(super) fn select(s: &UiState, k: &Kit, layer: &mut Vec<El>, id: (&'static str, &'static str), options: &[&str], current: &str, choose: impl Fn(&mut UiState, &str) + Clone + 'static) -> El {
    let pairs: Vec<(String, String)> = options.iter().map(|o| ((*o).to_owned(), (*o).to_owned())).collect();
    select_labeled(s, k, layer, id, &pairs, current, choose)
}

/// A picker whose options are `(id, label)`. `id` is `(key, accessible_label)`.
pub(super) fn select_labeled(s: &UiState, k: &Kit, layer: &mut Vec<El>, (key, a11y_label): (&'static str, &'static str), options: &[(String, String)], current: &str, choose: impl Fn(&mut UiState, &str) + Clone + 'static) -> El {
    let mut opts: Vec<(String, String)> = options.to_vec();
    if !opts.iter().any(|(id, _)| id == current) {
        let shown = loom_engine::pi::model_display(current);
        let shown = if opts.iter().any(|(_, l)| *l == shown) { current.to_owned() } else { shown };
        opts.insert(0, (current.to_owned(), shown));
    }
    let labels: Vec<&str> = opts.iter().map(|(_, l)| l.as_str()).collect();
    let current_label = opts.iter().find(|(id, _)| id == current).map(|(_, l)| l.as_str());
    let ids: Vec<(String, String)> = opts.clone();
    let longest = labels.iter().map(|o| o.chars().count()).max().unwrap_or(0) as f32;
    row().key(key).child(
        Select::new(key, &labels)
            .current(current_label)
            .label(a11y_label)
            .width((longest * 7.0 + 40.0).clamp(150.0, 360.0))
            .menu_width((longest * 7.0 + 56.0).clamp(160.0, 368.0))
            .open(s.open_menu.as_deref() == Some(key))
            .on_toggle(move |s: &mut UiState| s.open_menu = if s.open_menu.as_deref() == Some(key) { None } else { Some(key.to_owned()) })
            .on_close(|s: &mut UiState| s.open_menu = None)
            .on_choose(move |s: &mut UiState, label: &str, _: &mut Tx| {
                s.open_menu = None;
                if let Some((id, _)) = ids.iter().find(|(_, l)| l == label) {
                    choose(s, id);
                }
            })
            .build(k, layer),
    )
}

/// General: Name, Goal, Icon, Repositories, Instructions, and Memory.
fn general(s: &UiState, k: &Kit, p: &Project) -> El {
    let name = field(s, k, "Name", "", SettingField::Name.key(), line_input(&s.name_edit, k, SettingField::Name, SettingField::Name.key(), "Project name", "", |s| &mut s.name_edit));
    let goal = field(s, k, "Goal", "Read by the coordinator and every new thread.", SettingField::Goal.key(), area_input(&s.goal_edit, SettingField::Goal, "Project goal", 2, |s| &mut s.goal_edit).build(k).key(SettingField::Goal.key()));

    let count = s.instr_edit.text.chars().count();
    let over = count > INSTRUCTIONS_LIMIT;
    let counter = text(format!("{count} / {INSTRUCTIONS_LIMIT}")).key("settings-instructions-count").font(k.ty.text_xsmall).color(if over { k.c.danger.icon } else { k.c.text_faint });
    let instructions = col()
        .w_full()
        .gap(8.0)
        .child(area_input(&s.instr_edit, SettingField::Instructions, "Project instructions", 6, |s| &mut s.instr_edit).placeholder("Standing instructions for this project.").max_height(280.0).scroll_bar(true).invalid(over).build(k).key(SettingField::Instructions.key()))
        .child(row().w_full().gap(8.0).center_y().child(counter).children(over.then(|| text("Limit is 16,000 characters.").key("settings-instructions-over").font(k.ty.text_xsmall).color(k.c.danger.icon))));

    col()
        .key("settings-general")
        .w_full()
        .gap(12.0)
        .child(section(k, "Project", "Changes save automatically."))
        .child(name)
        .child(goal)
        .child(field(s, k, "Icon", "Shown in the sidebar and Overview.", "settings-icon", crate::icons::picker(k, p)))
        .child(repos_section(s, k, p))
        .child(field(s, k, "Instructions", "Standing rules sent to the coordinator and new threads.", SettingField::Instructions.key(), instructions))
        .children(app_instructions_note(s, k))
        .child(principles_section(s, k, p))
        .child(memory_section(s, k, p))
        .child(text("Data stays on this Mac. Prompts use your signed-in CLI.").key("settings-disclosure").font(k.ty.text_xsmall).color(k.c.text_faint).wrap())
}

/// Lasting Principles shelf (inside General, between Instructions and Memory):
/// links live repo docs (zero copy drift) or project-local `principles/*.md` docs and shows
/// the bounded <= 2,400 B static-prefix digest budget.
fn principles_section(s: &UiState, k: &Kit, p: &Project) -> El {
    let Some(v) = s.view() else { return col() };
    let slug = p.slug.clone();
    let mut list = col().key("settings-principles-list").w_full().gap(6.0);
    if v.principles.is_empty() {
        list = list.child(theme::muted(k, "No lasting principles yet. Link a live repo doc like DESIGN.md or write a project principle."));
    } else {
        for pv in &v.principles { list = list.child(principle_card(k, &slug, pv)); }
    }
    let mut out = col()
        .key("settings-principles")
        .w_full()
        .gap(8.0)
        .child(principles_header(k, v, &slug))
        .child(list)
        .children(principles_quick_links(k, p, v, &slug))
        .child(principles_footer(s, k, p, v, &slug));
    if s.principles_ui.draft.is_open() { out = out.child(principle_draft_form(s, k, &slug)); }
    if s.principles_ui.digest_open && !v.principles_digest_preview.is_empty() {
        out = out.child(
            col().key("settings-principles-preview").w_full().padding(12.0).radius(k.radius.md).fill(theme::log_well(k))
                .child(text(v.principles_digest_preview.trim().to_owned()).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().selectable(true)),
        );
    }
    out
}

fn principles_header(k: &Kit, v: &crate::state::ProjectView, slug: &str) -> El {
    let budget_text = format!(
        "{} / {}",
        loom_core::principles::human_bytes(v.principles_digest_bytes as u64),
        loom_core::principles::human_bytes(loom_core::principles::DIGEST_MAX_BYTES as u64),
    );
    let sl = slug.to_owned();
    let refresh_btn = Button::new("Refresh digests")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .disabled(v.principles.is_empty())
        .help("Re-read linked repo files and project docs to update hashes and digests")
        .on_press(move |s: &mut UiState| s.send(Command::Principles { slug: sl.clone(), op: loom_core::principles::PrinciplesOp::RefreshAll }))
        .build(k)
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .key("settings-principles-refresh");
    row().w_full().gap(10.0).items_end()
        .child(col().grow(1.0).shrink().min_w(0.0).child(section(k, "Lasting principles", "Constitutional docs every worker reads (bounded digest in static prefix, full doc on demand).")))
        .child(row().gap(8.0).center_y().child(theme::tech(k, budget_text).key("settings-principles-budget").color(k.c.text_faint).nowrap()).child(refresh_btn))
}

fn principles_quick_links(k: &Kit, p: &Project, v: &crate::state::ProjectView, slug: &str) -> Option<El> {
    let reg = loom_core::principles::PrinciplesRegistry { version: 1, entries: v.principles.iter().map(|pv| pv.entry.clone()).collect(), ..Default::default() };
    let candidates = loom_core::principles::discover_repo_candidates(&p.repos, &reg);
    (!candidates.is_empty()).then(|| {
        let mut r = row().key("settings-principles-suggestions").w_full().gap(6.0).flex_wrap().center_y().child(theme::faint(k, "Detected in repo:"));
        for (repo, rel, title) in candidates.into_iter().take(4) {
            let (sl, rp, rel_c, ti) = (slug.to_owned(), repo.clone(), rel.clone(), title.clone());
            r = r.child(
                Button::new(format!("Link {rel}")).variant(ButtonVariant::Outline).control_size(ControlSize::Regular).icon(&theme::PLUS)
                    .help(format!("Link {repo}/{rel} as \"{title}\" (zero copy drift)"))
                    .on_press(move |s: &mut UiState| {
                        s.send(Command::Principles { slug: sl.clone(), op: loom_core::principles::PrinciplesOp::LinkRepoFile { repo: rp.clone(), rel_path: rel_c.clone(), title: Some(ti.clone()) } });
                    })
                    .build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("settings-principles-quick:{repo}:{rel}")),
            );
        }
        r
    })
}

fn principles_footer(s: &UiState, k: &Kit, p: &Project, v: &crate::state::ProjectView, slug: &str) -> El {
    let (repos_for_pick, sl_pick) = (p.repos.clone(), slug.to_owned());
    let link_btn = Button::new("Link repo file").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).icon(&theme::PLUS)
        .disabled(p.repos.is_empty())
        .help(if p.repos.is_empty() { "Add a repository above to link live repo files" } else { "Link a markdown doc inside one of this project's repositories (never copied)" })
        .on_press(move |_: &mut UiState, tx: &mut Tx| {
            let (repos, slug) = (repos_for_pick.clone(), sl_pick.clone());
            tx.open_files(FileDialogOptions { title: "Link repository principle doc".into(), ..Default::default() }, move |s: &mut UiState, r, _| {
                if let Ok(Some(paths)) = r {
                    for path in paths {
                        match loom_core::principles::match_repo_file(&path, &repos) {
                            Some((repo, rel_path)) => s.send(Command::Principles { slug: slug.clone(), op: loom_core::principles::PrinciplesOp::LinkRepoFile { repo, rel_path, title: None } }),
                            None => s.toast(format!("{} is not inside a configured repository of this project.", path.display())),
                        }
                    }
                }
            });
        })
        .build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-principles-link");
    let new_doc_btn = Button::new(if s.principles_ui.draft.is_open() { "Cancel new doc" } else { "New principle doc" })
        .variant(ButtonVariant::Outline).control_size(ControlSize::Regular).icon(&theme::PLUS)
        .help("Author a project-local principle markdown file under principles/")
        .on_press(|s: &mut UiState| {
            s.principles_ui.draft = if s.principles_ui.draft.is_open() {
                crate::state::PrincipleDraftState::Closed
            } else {
                crate::state::PrincipleDraftState::Editing
            };
        })
        .build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-principles-new");
    let preview_btn = (!v.principles_digest_preview.is_empty()).then(|| {
        Button::new(if s.principles_ui.digest_open { "Hide brief digest" } else { "Preview brief digest" })
            .variant(ButtonVariant::Ghost).control_size(ControlSize::Regular)
            .help("Inspect the exact <= 2.4 KB static-prefix digest injected into worker briefs")
            .on_press(|s: &mut UiState| s.principles_ui.digest_open = !s.principles_ui.digest_open)
            .build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-principles-preview-toggle")
    });
    row().w_full().gap(6.0).flex_wrap().center_y().child(link_btn).child(new_doc_btn).child(spacer()).children(preview_btn)
}

fn principle_card_controls(k: &Kit, slug: &str, pv: &loom_core::principles::PrincipleView) -> El {
    let e = &pv.entry;
    let (sl_t, id_t, cur_on) = (slug.to_owned(), e.id.clone(), e.always_inject);
    let always_switch = Switch::new(cur_on).label("Always")
        .on_toggle(move |s: &mut UiState| s.send(Command::Principles { slug: sl_t.clone(), op: loom_core::principles::PrinciplesOp::SetAlwaysInject { id: id_t.clone(), always_inject: !cur_on } }))
        .build(k).label(format!("Always inject {}", e.title)).key(format!("settings-principle-always:{}", e.id));
    let abs_open = std::path::PathBuf::from(&pv.abs_path);
    let open_btn = (!pv.abs_path.is_empty() && !pv.missing).then(|| {
        Button::new("Open").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help(format!("Open {}", pv.display_path))
            .on_press(move |s: &mut UiState, tx: &mut Tx| crate::html_review::open_artifact_or_path(s, tx, &abs_open, None))
            .build(k).label(format!("Open {}", e.title)).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("settings-principle-open:{}", e.id))
    });
    let (sl_r, id_r) = (slug.to_owned(), e.id.clone());
    let remove_btn = theme::icon_button(k, &theme::TRASH, format!("Remove {}", e.title)).row()
        .help("Remove from Lasting principles (can be undone; linked repo files are never deleted)")
        .on_press(move |s: &mut UiState| s.send(Command::Principles { slug: sl_r.clone(), op: loom_core::principles::PrinciplesOp::Remove { id: id_r.clone() } }))
        .build().key(format!("settings-principle-remove:{}", e.id));
    row().gap(4.0).center_y().child(always_switch).children(open_btn).child(remove_btn)
}

fn principle_card(k: &Kit, slug: &str, pv: &loom_core::principles::PrincipleView) -> El {
    let e = &pv.entry;
    let ink = if pv.missing {
        theme::state_color(k, loom_core::model::DisplayState::Failed)
    } else if pv.stale {
        theme::state_color(k, loom_core::model::DisplayState::WaitingOnYou)
    } else {
        k.c.text_muted
    };
    let kind_badge = match &e.source {
        loom_core::principles::PrincipleSource::RepoFile { .. } => "Linked · repo",
        loom_core::principles::PrincipleSource::ProjectDoc { .. } => "Project doc",
    };
    let size_str = format!(
        "{} · {} → {} digest",
        pv.display_path,
        loom_core::principles::human_bytes(if pv.current_bytes > 0 { pv.current_bytes } else { e.full_bytes }),
        loom_core::principles::human_bytes(e.digest.len() as u64),
    );
    let status_note = if pv.missing {
        Some(text("Missing on disk").font(k.ty.text_xsmall_medium).color(k.c.danger.icon).nowrap())
    } else if pv.stale {
        Some(text("Changed on disk").font(k.ty.text_xsmall_medium).color(k.c.warning.icon).nowrap())
    } else {
        None
    };
    let digest_line = if e.digest.trim().is_empty() { "No digest extracted yet.".to_owned() } else { e.digest.clone() };
    theme::lifted_card(k).key(format!("settings-principle:{}", e.id)).w_full().min_w(0.0).px(theme::CARD_PAD).py(10.0)
        .child(
            row().w_full().min_w(0.0).gap(10.0).items_start()
                .child(theme::state_tile(k, &theme::DOCUMENT, ink))
                .child(
                    col().grow(1.0).shrink().min_w(0.0).gap(3.0)
                        .child(row().w_full().min_w(0.0).gap(6.0).center_y().flex_wrap()
                            .child(text(e.title.clone()).font(k.ty.ui_medium).color(k.c.text_base).nowrap())
                            .child(theme::meta_badge(k, None, text(kind_badge).font(k.ty.text_xsmall).color(k.c.text_muted).nowrap()))
                            .children(status_note))
                        .child(trunc::middle(theme::tech(k, size_str.clone()).color(k.c.text_faint), size_str).w_full().min_w(0.0))
                        .child(trunc::end(text(digest_line.clone()).font(k.ty.text_xsmall).color(k.c.text_muted), digest_line).w_full().min_w(0.0)),
                )
                .child(principle_card_controls(k, slug, pv)),
        )
}

fn principle_draft_form(s: &UiState, k: &Kit, slug: &str) -> El {
    let title_input = TextInput::new(&s.principles_ui.draft_title).label("Principle title").placeholder("Product Principles").width(None)
        .on_edit(|s: &mut UiState| &mut s.principles_ui.draft_title).build(k).key("settings-principles-draft-title");
    let file_input = TextInput::new(&s.principles_ui.draft_file).label("File name under principles/").placeholder("product.md").width(None)
        .on_edit(|s: &mut UiState| &mut s.principles_ui.draft_file).build(k).key("settings-principles-draft-file");
    let body_input = TextArea::new(&s.principles_ui.draft_body).label("Principle markdown content")
        .placeholder("- Coordinator is primary home\n- Prototype HTML before Rust").rows(5).max_height(220.0).scroll_bar(true)
        .on_edit(|s: &mut UiState| &mut s.principles_ui.draft_body).build(k).key("settings-principles-draft-body");
    let sl = slug.to_owned();
    let saving = s.principles_ui.draft.is_saving();
    let can_save = !saving
        && !s.principles_ui.draft_title.text.trim().is_empty()
        && !s.principles_ui.draft_body.text.trim().is_empty();
    let save_label = if saving { "Saving…" } else { "Save principle" };
    let save_btn = Button::new(save_label).variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).disabled(!can_save)
        .help("Save to projects/<slug>/principles/ and register in principles.json")
        .on_press(move |s: &mut UiState| {
            let title = s.principles_ui.draft_title.text.trim().to_owned();
            let raw_file = s.principles_ui.draft_file.text.trim().to_owned();
            let file = if raw_file.is_empty() { title.clone() } else { raw_file };
            let content = s.principles_ui.draft_body.text.clone();
            // Safeguard #18: keep the typed draft intact until Hub confirms `PrincipleDocSaved { ok: true }`.
            s.principles_ui.draft = crate::state::PrincipleDraftState::Saving;
            s.send(Command::Principles { slug: sl.clone(), op: loom_core::principles::PrinciplesOp::SaveProjectDoc { file, title, content, always_inject: true } });
        })
        .build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-principles-draft-save");
    let err_line = s.principles_ui.draft.error().map(|msg| {
        text(msg.to_owned())
            .key("settings-principles-draft-error")
            .font(k.ty.text_xsmall)
            .color(k.c.danger.icon)
            .wrap_anywhere()
            .w_full()
            .min_w(0.0)
    });
    theme::lifted_card(k).key("settings-principles-draft").w_full().padding(14.0).gap(8.0)
        .child(text("New project principle").font(k.ty.ui_medium).color(k.c.text_base))
        .child(row().w_full().gap(8.0).child(col().grow(1.0).shrink().min_w(0.0).child(title_input)).child(col().w(180.0).child(file_input)))
        .child(body_input)
        .children(err_line)
        .child(row().w_full().gap(8.0).child(spacer()).child(save_btn))
}

/// Note when global instructions also apply.
fn app_instructions_note(s: &UiState, k: &Kit) -> Option<El> {
    let app = s.app_settings.as_ref().map(|a| a.cfg.instructions.trim().to_owned()).unwrap_or_default();
    (!app.is_empty()).then(|| {
        cross_link(k, "settings-app-instructions", "Global instructions also apply first.", "Open in Loom Settings", |s: &mut UiState| {
            s.open_loom_settings();
            s.set_loom_tab(LoomTab::General);
        })
    })
}

fn repo_card(s: &UiState, k: &Kit, p: &Project, i: usize, r: &Repo) -> El {
    let (all_a, all_b) = (p.repos.clone(), p.repos.clone());
    let on = r.use_worktree;
    let base_shown = if r.base.is_empty() { "(current branch)" } else { &r.base };
    let said = format!("{} · base {base_shown}", trunc::display_path(&r.path, &[], &trunc::home(s.harness.fixture)));
    theme::lifted_card(k)
        .key(format!("settings-repo:{}", r.name))
        .child(
            row()
                .w_full()
                .px(14.0)
                .py(10.0)
                .gap(10.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .gap(2.0)
                        .child(text(r.name.clone()).font(k.ty.ui_medium).color(k.c.text_base))
                        .child(trunc::middle(theme::faint(k, said), format!("{} · base {base_shown}", r.path)))
                        .children((!on).then(|| text("No worktree: threads edit this checkout directly.").font(k.ty.text_xsmall).color(k.c.warning.icon).wrap())),
                )
                .child(with_saved(
                    s, k, &format!("settings-repo-worktree:{}", r.name),
                    Switch::new(on).label("Use worktree").on_toggle(move |s: &mut UiState| {
                        let mut repos = all_a.clone();
                        repos[i].use_worktree = !on;
                        apply(s, &format!("settings-repo-worktree:{}", all_a[i].name), ProjectEdit::Repos(repos));
                    }).build(k).label(format!("Use worktree for {}", r.name)).key(format!("settings-repo-worktree:{}", r.name)),
                ))
                .child(
                    Button::new("Remove").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| {
                        let mut repos = all_b.clone();
                        repos.remove(i);
                        patch(s, ProjectEdit::Repos(repos));
                    }).build(k).label(format!("Remove repository {}", r.name)).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("settings-repo-remove:{}", r.name)),
                ),
        )
        .children(on.then(|| {
            let key = crate::state::setup_key(&r.name);
            let draft = s.setup_edits.get(&r.name).cloned().unwrap_or_else(|| TextEdit::new(r.setup_cmd.clone()));
            let (name, saved) = (r.name.clone(), r.setup_cmd.clone());
            let input = line_input(&draft, k, SettingField::Setup(i), &key, &format!("Setup command for {}", r.name), "npm ci", move |s| s.setup_edit(&name, &saved));
            col().w_full().px(14.0).pb(12.0).child(field(s, k, "Setup command", "Runs in each new worktree before the thread starts.", &key, input))
        }))
}

/// Repositories section (inside General).
fn repos_section(s: &UiState, k: &Kit, p: &Project) -> El {
    let mut repos = col().key("settings-repos").w_full().gap(6.0);
    for (i, r) in p.repos.iter().enumerate() {
        repos = repos.child(repo_card(s, k, p, i, r));
    }
    if p.repos.is_empty() {
        repos = repos.child(theme::muted(k, "No repositories. Threads run as research threads."));
    }
    let existing = p.repos.clone();
    let add = Button::new("Add repository").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).icon(&theme::PLUS).on_press(move |_: &mut UiState, tx: &mut Tx| {
        let existing = existing.clone();
        tx.open_folder(FileDialogOptions { title: "Add a repository".into(), ..Default::default() }, move |s: &mut UiState, r, _| {
            if let Ok(Some(path)) = r {
                let name = slugify(&path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into()), 30);
                if existing.iter().any(|r| r.name == name) {
                    s.toast(format!("A repository named {name} is already in this project."));
                    return;
                }
                let mut repos = existing.clone();
                repos.push(Repo { name, path: path.to_string_lossy().into_owned(), base: String::new(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() });
                patch(s, ProjectEdit::Repos(repos));
            }
        })
    })
    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
    .key("settings-repo-add");
    col()
        .w_full()
        .gap(8.0)
        .child(section(k, "Repositories", "Local git checkouts. Each code thread gets its own branch."))
        .child(repos)
        .children(super::write_error(s, k, "settings-repos"))
        .child(row().child(add))
}

fn memory_file_list(s: &UiState, k: &Kit, v: &crate::state::ProjectView, needs_review: &[&loom_core::memory::MemoryLintFinding]) -> El {
    let mut files = col().key("settings-memory-files").w_full().gap(2.0);
    for (name, body) in &v.memory_files {
        let entries = body.lines().filter(|l| l.starts_with("## ")).count();
        let file_needs_review = needs_review.iter().any(|f| f.file == *name);
        let (n, b) = (name.clone(), body.clone());
        let selected = s.memory_file.as_deref() == Some(name.as_str());
        files = files.child(
            k.interactive(
                row()
                    .w_full()
                    .px(10.0)
                    .py(7.0)
                    .gap(8.0)
                    .center_y()
                    .radius(k.radius.md)
                    .fill(if selected { k.c.layer_02 } else { rune::Color::TRANSPARENT })
                    .role("button")
                    .label(format!("Open {name}"))
                    .focusable(true)
                    .child(rune::icon(&rune_kit::glyphs::FILE_TEXT, 16.0).color(k.c.icon_muted))
                    .child(text(name.clone()).font(k.ty.ui).color(k.c.text_base).grow(1.0).shrink())
                    .children(file_needs_review.then(|| {
                        theme::inked_badge(k, None, text("Needs review").font(k.ty.text_xsmall_medium).color(k.c.warning.icon).nowrap(), k.c.warning.icon)
                            .key(format!("settings-memory-needs-review:{name}"))
                    }))
                    .child(theme::faint(k, loom_core::words::plural_with(entries, "entry", "entries"))),
            )
            .on_press(move |s: &mut UiState| {
                s.commit_setting(SettingField::Memory);
                s.memory_file = Some(n.clone());
                s.memory_edit = TextEdit::new(b.clone());
                s.dirty.memory = false;
            })
            .key(format!("settings-memory-file:{name}")),
        );
    }
    if v.memory_files.is_empty() {
        files = files.child(text("No memory files yet.").font(k.ty.caption()).color(k.c.text_muted).wrap());
    }
    files
}

fn memory_review_card(k: &Kit, v: &crate::state::ProjectView, needs_review: &[&loom_core::memory::MemoryLintFinding]) -> Option<El> {
    if needs_review.is_empty() {
        return None;
    }
    let mut by_file: std::collections::HashMap<&str, Vec<loom_core::memory::Section>> = std::collections::HashMap::new();
    for (name, body) in &v.memory_files {
        if needs_review.iter().any(|f| f.file == *name) {
            by_file.insert(name.as_str(), loom_core::memory::parse_sections(body));
        }
    }
    let mut rows = col().w_full().gap(6.0);
    for (idx, f) in needs_review.iter().enumerate() {
        let sec = by_file.get(f.file.as_str()).and_then(|secs| secs.iter().find(|sec| loom_core::memory::norm_title(&sec.title) == loom_core::memory::norm_title(&f.title)));
        let source_link = sec.and_then(|sec| sec.source.as_deref()).map(|tid| {
            let tid_owned = tid.to_owned();
            let turn_suffix = sec.and_then(|s| s.source_turn).map(|n| format!(" · turn {n}")).unwrap_or_default();
            if let Some(th) = v.threads.iter().find(|t| t.id == tid) {
                let (tip, target, shown) = (format!("Open {} · {tid_owned}{turn_suffix}", th.title), tid_owned.clone(), th.title.clone());
                Button::new(shown.clone())
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .label_with(move |font, color| trunc::end(text(shown.clone()).font(font).color(color), shown).max_w(160.0))
                    .on_press(move |s: &mut UiState| { s.screen = Screen::Main; s.open_thread(&target); })
                    .build(k)
                    .help(tip)
                    .press_scale(crate::theme::motion::PRESS_SCALE)
                    .key(format!("settings-memory-source:{idx}:{tid_owned}"))
            } else {
                theme::faint(k, format!("@{tid_owned}{turn_suffix}")).key(format!("settings-memory-source:{idx}:{tid_owned}"))
            }
        });
        let head = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(trunc::end(text(f.title.clone()).font(k.ty.ui_medium).color(k.c.text_base), f.title.clone()).grow(1.0).shrink())
            .child(theme::tech(k, &f.file))
            .children(source_link);
        rows = rows.child(col().key(format!("settings-memory-review-item:{idx}")).w_full().gap(2.0).child(head).child(text(f.detail.clone()).font(k.ty.caption()).color(k.c.text_muted).wrap()));
    }
    Some(
        theme::lifted_card(k)
            .key("settings-memory-review")
            .w_full()
            .padding(14.0)
            .gap(10.0)
            .child(
                row().w_full().gap(10.0).center_y().child(theme::state_tile(k, &theme::WARN, k.c.warning.icon)).child(
                    col().grow(1.0).shrink().gap(2.0).child(text("Needs review").font(k.ty.ui_medium).color(k.c.text_base)).child(text("Path globs on these memory entries no longer match files in the repository.").font(k.ty.caption()).color(k.c.text_muted).wrap()),
                ),
            )
            .child(rows),
    )
}

/// Memory section (inside General).
fn memory_section(s: &UiState, k: &Kit, p: &Project) -> El {
    let Some(v) = s.view() else { return col() };
    let slug = p.slug.clone();
    let on = s.effective(p).memory_enabled;
    let toggle = scoped(k, p, Overridable::MemoryEnabled, "settings-memory-enabled", "Project memory", "Saves decisions and pitfalls for new threads.", with_saved(s, k, "settings-memory-enabled", Switch::new(on).label("Project memory").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-memory-enabled", ProjectEdit::MemoryEnabled(!on))).build(k).key("settings-memory-enabled")));
    let sl = slug.clone();
    let undo = Button::new(format!("Undo{}", if v.memory_history > 0 { format!(" ({})", v.memory_history) } else { String::new() })).variant(ButtonVariant::Outline).control_size(ControlSize::Regular).disabled(v.memory_history == 0).on_press(move |s: &mut UiState| s.send(Command::Memory { slug: sl.clone(), op: loom_core::hub::MemoryOp::Undo })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-memory-undo");
    let needs_review = loom_core::memory::needs_review_findings(&v.memory_lint);
    let mut out = col()
        .key("settings-memory")
        .w_full()
        .gap(8.0)
        .child(row().w_full().gap(12.0).items_end().child(col().grow(1.0).shrink().child(section(k, "Memory", "Notes the model keeps for this project."))).child(undo))
        .child(toggle)
        .children(super::write_error(s, k, "settings-memory-enabled"))
        .child(memory_file_list(s, k, v, &needs_review))
        .children(memory_review_card(k, v, &needs_review));
    if let Some(file) = &s.memory_file {
        let (a, fa) = (slug, file.clone());
        out = out.child(
            col()
                .key("settings-memory-editor")
                .w_full()
                .gap(8.0)
                .child(row().w_full().gap(8.0).center_y().child(text(file.clone()).font(k.ty.ui_medium).color(k.c.text_base)).child(spacer()).children(saved_mark(s, k, SettingField::Memory.key())))
                .child(area_input(&s.memory_edit, SettingField::Memory, &format!("Edit {file}"), 8, |s| &mut s.memory_edit).max_height(320.0).scroll_bar(true).on_change(|s: &mut UiState, _: &mut Tx| s.dirty.memory = true).build(k).key(SettingField::Memory.key()))
                .children(super::write_error(s, k, "settings-memory"))
                .child(row().w_full().gap(8.0).child(Button::new("Delete file…").variant(ButtonVariant::Danger).control_size(ControlSize::Regular).on_press(move |s: &mut UiState| s.confirm = Some(Confirm::DeleteMemoryFile { slug: a.clone(), file: fa.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-memory-delete"))),
        );
    }
    if !v.memory_index.trim().is_empty() {
        out = out.child(col().key("settings-memory-index").w_full().padding(12.0).radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_weak).child(text(v.memory_index.trim().to_owned()).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().selectable(true)));
    }
    out
}

fn role_model_pickers(s: &UiState, k: &Kit, layer: &mut Vec<El>, choice: &AgentChoice, ids: [(&'static str, &'static str); 2], make: fn(AgentChoice) -> ProjectEdit) -> ([El; 2], Vec<String>) {
    let (cm, ce) = (choice.clone(), choice.clone());
    let model = select_labeled(s, k, layer, ids[0], &model_options_for(s, &choice.provider, &choice.model), &choice.model, move |s, v| {
        let effort = fit_effort(&effort_options_for(s, &cm.provider, v), &cm.effort);
        apply(s, ids[0].0, make(AgentChoice { provider: cm.provider.clone(), model: v.to_owned(), effort }))
    });
    let levels = effort_options_for(s, &choice.provider, &choice.model);
    let effort = select_labeled(s, k, layer, ids[1], &effort_select_options(&levels), &choice.effort, move |s, v| apply(s, ids[1].0, make(AgentChoice { effort: v.to_owned(), ..ce.clone() })));
    ([with_saved(s, k, ids[0].0, model), with_saved(s, k, ids[1].0, effort)], levels)
}

pub(super) fn autopilot_pipeline_strip(k: &Kit, key: &'static str, active: bool, stages: &[String]) -> El {
    let mut strip = row().key(key).w_full().px(12.0).py(8.0).gap(6.0).flex_wrap().center_y().radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_weak).opacity(if active { 1.0 } else { 0.65 });
    for (i, stage) in stages.iter().enumerate() {
        if i > 0 { strip = strip.child(text("→").font(k.ty.text_xsmall).color(k.c.text_faint).a11y_hidden()); }
        strip = strip.child(text(stage.clone()).font(k.ty.text_xsmall_medium).color(if active { k.c.text_base } else { k.c.text_muted }).nowrap());
    }
    let stop = row().px(7.0).py(2.0).gap(4.0).center_y().radius(k.radius.sm).fill(k.c.success.icon.alpha(if k.dark { 0.14 } else { 0.10 })).help("Hard boundary: Auto-pilot never merges. Stops before Sign & Merge.").child(rune::icon(&theme::CHECK, 11.0).color(k.c.success.icon).a11y_hidden()).child(text("Sign & Merge").font(k.ty.text_xsmall_medium).color(k.c.success.icon).nowrap());
    strip.child(text("→").font(k.ty.text_xsmall).color(k.c.text_faint).a11y_hidden()).child(stop)
}

pub(super) fn autopilot_seg(k: &Kit, key: &'static str, label: &'static str, labels: &[&str], selected: usize, on_pick: fn(&mut UiState, usize)) -> El {
    SegmentedControl::new(labels, Some(selected)).label(label).fit().scrolls(false).on_pick(move |s: &mut UiState, i, _| on_pick(s, i)).build(&theme::segmented_kit(k)).key(key)
}

pub(super) fn autopilot_advanced_summary(max_loops: u8, rebase: RebasePolicy, fix_verif: bool) -> String {
    format!("{} {} · {}{}", max_loops, if max_loops == 1 { "loop" } else { "loops" }, rebase.label(), if fix_verif { " · Auto-fix tests" } else { "" })
}

pub(super) fn autopilot_advanced_toggle(k: &Kit, key: &'static str, open: bool, summary: String, extra_note: Option<&'static str>, on_toggle: fn(&mut UiState)) -> El {
    row().w_full().gap(8.0).center_y().child(Button::new("Advanced").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).icon(if open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON }).on_press(move |s: &mut UiState| on_toggle(s)).build(k).label("Auto-pilot advanced settings").expanded(open).press_scale(theme::motion::PRESS_SCALE).key(key))
        .children((!open).then(|| text(summary).font(k.ty.caption()).color(k.c.text_faint).nowrap()))
        .children((!open).then_some(extra_note).flatten().map(|n| text(n).font(k.ty.text_xsmall_medium).color(k.c.text_muted).nowrap()))
}

fn workflow_autopilot_section(s: &UiState, k: &Kit, p: &Project, e: &loom_core::model::Settings) -> El {
    let ap = e.autopilot;
    let add = |c: El, ov, key, title, desc, ctrl| c.child(scoped(k, p, ov, key, title, desc, with_saved(s, k, key, ctrl))).children(super::write_error(s, k, key));
    let any_adv = p.overrides(Overridable::AutopilotMaxLoops) || p.overrides(Overridable::AutopilotRebasePolicy) || p.overrides(Overridable::AutopilotFixVerification);
    let mut sub = add(col().w_full().pl(16.0).gap(10.0).opacity(if ap { 1.0 } else { 0.72 }), Overridable::AutopilotAdvisorThreshold, "settings-autopilot-threshold", "Advisor notes to act on", e.autopilot_advisor_threshold.description(), autopilot_seg(k, "settings-autopilot-threshold", "Advisor notes to act on", &autopilot_thresh_labels(), AutopilotAdvisorThreshold::ALL.iter().position(|v| *v == e.autopilot_advisor_threshold).unwrap_or(0), |s, i| if let Some(&mode) = AutopilotAdvisorThreshold::ALL.get(i) { apply(s, "settings-autopilot-threshold", ProjectEdit::AutopilotAdvisorThreshold(mode)); }))
        .child(autopilot_advanced_toggle(k, "settings-autopilot-advanced", s.disclosures.autopilot_settings.is_open(), autopilot_advanced_summary(e.autopilot_max_loops, e.autopilot_rebase_policy, e.autopilot_fix_verification), any_adv.then_some("Overridden"), |s| s.disclosures.autopilot_settings.toggle()));
    if s.disclosures.autopilot_settings.is_open() {
        sub = add(sub, Overridable::AutopilotMaxLoops, "settings-autopilot-max-loops", "Max retry loops", "Separate budgets for review/fix and rebase turns before escalating to Needs you.", autopilot_seg(k, "settings-autopilot-max-loops", "Max retry loops", &AUTOPILOT_LOOP_LABELS, usize::from(clamp_max_loops(e.autopilot_max_loops).saturating_sub(MIN_MAX_LOOPS)).min(usize::from(MAX_MAX_LOOPS - MIN_MAX_LOOPS)), |s, i| apply(s, "settings-autopilot-max-loops", ProjectEdit::AutopilotMaxLoops(clamp_max_loops(MIN_MAX_LOOPS + i as u8)))));
        sub = add(sub, Overridable::AutopilotRebasePolicy, "settings-autopilot-rebase-policy", "Rebase timing", e.autopilot_rebase_policy.description(), autopilot_seg(k, "settings-autopilot-rebase-policy", "Rebase timing", &autopilot_rebase_labels(), RebasePolicy::ALL.iter().position(|v| *v == e.autopilot_rebase_policy).unwrap_or(0), |s, i| if let Some(&policy) = RebasePolicy::ALL.get(i) { apply(s, "settings-autopilot-rebase-policy", ProjectEdit::AutopilotRebasePolicy(policy)); }));
        let fix_on = e.autopilot_fix_verification;
        sub = add(sub, Overridable::AutopilotFixVerification, "settings-autopilot-fix-verification", "Fix failed verification", "Bundle unresolved test/verification failures into one fix turn before Advisor.", Switch::new(fix_on).label("Fix failed verification").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-autopilot-fix-verification", ProjectEdit::AutopilotFixVerification(!fix_on))).build(k).key("settings-autopilot-fix-verification"));
    }
    add(col().key(AUTOPILOT_KEY).w_full().gap(10.0).child(section(k, "Auto-pilot", "Run checks, fixes, rebases, and PR push automatically. Never merges.")).child(autopilot_pipeline_strip(k, "settings-autopilot-pipeline", ap, &loom_core::autopilot::pipeline_stages(e))), Overridable::Autopilot, "settings-autopilot", "Auto-pilot", "Run code threads until Sign & Merge. Never merges.", Switch::new(ap).label("Auto-pilot").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-autopilot", ProjectEdit::Autopilot(!ap))).build(k).key("settings-autopilot")).child(sub)
}

fn trusted_pairs_card(s: &UiState, k: &Kit, p: &Project, policy: CrossProjectPolicy) -> El {
    let mut pairs: Vec<(String, TrustedQueryPair)> = Vec::new();
    let mut seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
    for owner in &s.projects {
        for pair in &owner.trusted_query_pairs {
            if (pair.from == p.slug || pair.to == p.slug) && seen.insert((pair.from.clone(), pair.to.clone())) {
                pairs.push((owner.slug.clone(), pair.clone()));
            }
        }
    }
    let lookup = |sl: &str| -> (String, String) {
        s.projects.iter().chain(&s.archived).find(|x| x.slug == sl).map_or_else(|| (sl.to_owned(), String::new()), |x| (x.name.clone(), x.icon.clone()))
    };
    let head = row().w_full().px(14.0).py(10.0).gap(10.0).center_y()
        .child(col().grow(1.0).shrink().gap(2.0).child(text("Trusted project pairs").font(k.ty.ui_medium).color(k.c.text_base)).child(text("Skip first-message confirmation for these directions.").font(k.ty.caption()).color(k.c.text_muted).wrap()))
        .child(theme::pill(k, loom_core::words::plural(pairs.len(), "pair"), k.c.text_muted).key("settings-trusted-pairs-count"));
    let mut card = theme::lifted_card(k).key("settings-trusted-pairs").opacity(if policy == CrossProjectPolicy::Allowed { 1.0 } else { 0.52 }).child(head);
    if pairs.is_empty() {
        return card.child(row().key("settings-trusted-pairs-empty").w_full().px(14.0).py(10.0).border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).child(theme::faint(k, "No trusted pairs yet. Loom will preview the first message before sending.").wrap()));
    }
    for (owner_slug, pair) in pairs {
        let ((from_name, from_icon), (to_name, _)) = (lookup(&pair.from), lookup(&pair.to));
        let (own, fs, ts, fn_c, tn_c) = (owner_slug, pair.from.clone(), pair.to.clone(), from_name.clone(), to_name.clone());
        let revoke = Button::new("Revoke").variant(ButtonVariant::Outline).control_size(ControlSize::Small)
            .help(format!("Stop auto-allowing {from_name} → {to_name} (Undo puts it back)"))
            .on_press(move |s: &mut UiState| s.revoke_trusted_pair(&own, &fs, &ts, &fn_c, &tn_c))
            .build(k).label(format!("Revoke {from_name} to {to_name}")).press_scale(crate::theme::motion::PRESS_SCALE)
            .key(format!("settings-trusted-pair-revoke:{}:{}", pair.from, pair.to));
        card = card.child(row().key(format!("settings-trusted-pair:{}:{}", pair.from, pair.to)).w_full().px(14.0).py(9.0).gap(8.0).center_y().border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
            .child(crate::icons::icon(k, &from_icon, 20.0)).child(text(from_name).font(k.ty.ui_medium).color(k.c.text_base).nowrap())
            .child(text("→").font(k.ty.ui).color(k.c.text_accent).nowrap().a11y_hidden())
            .child(trunc::end(text(to_name.clone()).font(k.ty.ui_medium).color(k.c.text_base), to_name).grow(1.0).shrink().min_w(0.0)).child(revoke));
    }
    card
}

fn workflow_cross_project_section(s: &UiState, k: &Kit, p: &Project) -> El {
    let policy = p.effective_cross_project_policy();
    let labels: Vec<&str> = CrossProjectPolicy::ALL.iter().map(|m| m.label()).collect();
    let selected = CrossProjectPolicy::ALL.iter().position(|m| *m == policy).unwrap_or(0);
    let slug = p.slug.clone();
    let seg = SegmentedControl::new(&labels, Some(selected)).label("Cross-project messaging policy").fit().scrolls(false)
        .on_pick(move |s: &mut UiState, i, _| { if let Some(&pol) = CrossProjectPolicy::ALL.get(i) { s.set_cross_project_policy(&slug, pol); } })
        .build(&theme::segmented_kit(k)).key("settings-cross-project-policy");
    col().key("settings-cross-project").w_full().gap(10.0)
        .child(section(k, "Cross-project messaging", &format!("Control whether other Loom projects can ask {} questions, or whether {} can ask them.", p.name, p.name)))
        .child(setting(k, "Allow cross-project questions", &policy.description(&p.name), with_saved(s, k, "settings-cross-project-policy", seg)))
        .children(super::write_error(s, k, "settings-cross-project-policy"))
        .child(trusted_pairs_card(s, k, p, policy))
}

fn workflow_github_section(s: &UiState, k: &Kit, p: &Project, layer: &mut Vec<El>, e: &loom_core::model::Settings) -> El {
    let prs = e.pull_requests;
    let pr_switch = Switch::new(prs).label("Pull requests").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-pull-requests", ProjectEdit::PullRequests(!prs))).build(k).key("settings-pull-requests");
    let landing_labels: Vec<&str> = PrLandingMode::ALL.iter().map(|m| m.label()).collect();
    let landing_selected = PrLandingMode::ALL.iter().position(|m| *m == e.pr_landing_mode).unwrap_or(0);
    let seg_k = theme::segmented_kit(k);
    let landing_seg = SegmentedControl::new(&landing_labels, Some(landing_selected))
        .label("PR landing mode")
        .fit()
        .scrolls(false)
        .on_pick(move |s: &mut UiState, i, _| { if prs && let Some(&mode) = PrLandingMode::ALL.get(i) { apply(s, "settings-pr-landing-mode", ProjectEdit::PrLandingMode(mode)); } })
        .build(&seg_k)
        .key("settings-pr-landing-mode");
    let landing_desc = match e.pr_landing_mode {
        PrLandingMode::SignAndMerge => "Single action signs safeguards, signs commits, pushes, and merges into base (default).",
        PrLandingMode::SignAndPushPr => "Sign safeguards, sign commits, and push PR now. Merge PR separately once checks and reviews pass.",
    };
    let notify = select(s, k, layer, ("settings-notifications", "Notifications"), &NOTIFY_LABELS, notify_label(e.notifications), |s, v| apply(s, "settings-notifications", ProjectEdit::Notifications(notify_mode(v))));
    let sv = |key: &str, control: El| with_saved(s, k, key, control);
    let err = |key: &str| super::write_error(s, k, key);
    col()
        .w_full()
        .gap(10.0)
        .child(section(k, "GitHub & alerts", ""))
        .child(scoped(k, p, Overridable::PullRequests, "settings-pull-requests", "Pull requests", "Enable GitHub PR actions in Review, Queue, and Coordinator via gh.", sv("settings-pull-requests", pr_switch)))
        .children(err("settings-pull-requests"))
        .child(col().key("settings-pr-landing-mode-row").w_full().pl(16.0).opacity(if prs { 1.0 } else { 0.45 }).child(scoped(k, p, Overridable::PrLandingMode, "settings-pr-landing-mode", "PR landing mode", landing_desc, sv("settings-pr-landing-mode", landing_seg))))
        .children(err("settings-pr-landing-mode"))
        .child(scoped(k, p, Overridable::Notifications, "settings-notifications", "Notifications", "When Loom notifies you for this project.", sv("settings-notifications", notify)))
        .children(err("settings-notifications"))
}

fn workflow_autopilot_and_github(s: &UiState, k: &Kit, p: &Project, layer: &mut Vec<El>, e: &loom_core::model::Settings) -> El {
    col().w_full().gap(10.0).child(workflow_autopilot_section(s, k, p, e)).child(workflow_github_section(s, k, p, layer, e))
}

fn workflow_models_section(s: &UiState, k: &Kit, p: &Project, layer: &mut Vec<El>, e: &loom_core::model::Settings) -> El {
    let ([coord_model, coord_effort], coord_levels) = role_model_pickers(s, k, layer, &e.coordinator, [("settings-coord-model", "Coordinator model"), ("settings-coord-effort", "Coordinator effort")], ProjectEdit::Coordinator);
    let ([thread_model, thread_effort], thread_levels) = role_model_pickers(s, k, layer, &e.threads, [("settings-thread-model", "Threads model"), ("settings-thread-effort", "Threads effort")], ProjectEdit::Threads);
    let ([advisor_model, advisor_effort], advisor_levels) = role_model_pickers(s, k, layer, &e.advisor, [("settings-advisor-model", "Advisor model"), ("settings-advisor-effort", "Advisor effort")], ProjectEdit::Advisor);
    let review_labels: Vec<&str> = AdvisorReview::ALL.iter().map(|v| v.label()).collect();
    let advisor_review = select(s, k, layer, ("settings-advisor-review", "Advisor pre-land review"), &review_labels, e.advisor_review.label(), |s, label| {
        if let Some(mode) = AdvisorReview::ALL.iter().copied().find(|v| v.label() == label) {
            apply(s, "settings-advisor-review", ProjectEdit::AdvisorReview(mode));
        }
    });
    let sv = |key: &str, control: El| with_saved(s, k, key, control);
    let err = |key: &str| super::write_error(s, k, key);
    let model_head = |title: &str, hint: &str, f: Overridable, saved: &'static str| section(k, title, hint).child(scope_note(k, p, f, saved));
    col()
        .w_full()
        .gap(10.0)
        .child(model_head("Coordinator", "Routes work and answers questions. Never edits files.", Overridable::Coordinator, "settings-coord-model"))
        .child(setting(k, "Model", "", coord_model))
        .child(setting(k, "Effort", effort_desc(&coord_levels, "Thinking depth before replying."), coord_effort))
        .children(err("settings-coordinator"))
        .child(model_head("Threads", "Default model for new threads.", Overridable::Threads, "settings-thread-model"))
        .child(setting(k, "Model", "", thread_model))
        .child(setting(k, "Effort", effort_desc(&thread_levels, "Thinking depth before acting."), thread_effort))
        .children(err("settings-threads"))
        .child(model_head("Advisor", "Read-only second opinion on finished diffs and safeguards.", Overridable::Advisor, "settings-advisor-model"))
        .child(scoped(k, p, Overridable::AdvisorReview, "settings-advisor-review", "Pre-land review", "When Advisor reviews finished code threads.", sv("settings-advisor-review", advisor_review)))
        .children(err("settings-advisor-review"))
        .child(setting(k, "Model", "", advisor_model))
        .child(setting(k, "Effort", effort_desc(&advisor_levels, "Thinking depth for reviews."), advisor_effort))
        .children(err("settings-advisor"))
}

/// Workflow: Coordinator/Thread/Advisor models, Permissions, Running threads, Pull requests, Auto-pilot, Release freeze.
fn workflow(s: &UiState, k: &Kit, p: &Project, layer: &mut Vec<El>) -> El {
    let e = s.effective(p);
    let perm = select_labeled(s, k, layer, ("settings-permission-mode", "Permission mode"), &permission_mode_options(), e.permission_mode.as_str(), |s, v| PermissionMode::parse(v).into_iter().for_each(|m| apply(s, "settings-permission-mode", ProjectEdit::PermissionMode(m))));
    let cap_now = e.parallel_cap().to_string();
    let cap_opts_s: Vec<String> = (1..=HARD_MAX_PARALLEL).map(|n| n.to_string()).collect();
    let cap_opts: Vec<&str> = cap_opts_s.iter().map(String::as_str).collect();
    let cap = select(s, k, layer, ("settings-max-parallel", "Threads running at once"), &cap_opts, &cap_now, |s, v| v.parse().into_iter().for_each(|n| apply(s, "settings-max-parallel", ProjectEdit::MaxParallelThreads(n))));
    let (go, auto, nudge, frozen, snaps) = (e.require_go_ahead, e.auto_continue_on_limit, e.safeguard_nudge, p.freeze_new_threads, p.prompt_snapshots);
    let go_switch = Switch::new(go).label("Ask before starting threads").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-go-ahead", ProjectEdit::RequireGoAhead(!go))).build(k).key("settings-go-ahead");
    let freeze_switch = Switch::new(frozen).label("Release freeze").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-freeze-new-threads", ProjectEdit::FreezeNewThreads(!frozen))).build(k).key("settings-freeze-new-threads");
    let snaps_switch = Switch::new(snaps).label("Prompt snapshots").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-prompt-snapshots", ProjectEdit::PromptSnapshots(!snaps))).build(k).key("settings-prompt-snapshots");
    let nudge_switch = Switch::new(nudge).label("Nudge on unverified safeguards").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-safeguard-nudge", ProjectEdit::SafeguardNudge(!nudge))).build(k).key("settings-safeguard-nudge");
    let auto_switch = Switch::new(auto).label("Continue when limits reset").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-auto-continue", ProjectEdit::AutoContinueOnLimit(!auto))).build(k).key("settings-auto-continue");
    let sv = |key: &str, control: El| with_saved(s, k, key, control);
    let err = |key: &str| super::write_error(s, k, key);
    col()
        .key("settings-workflow")
        .w_full()
        .gap(10.0)
        .children(overrides_bar(k, p))
        .child(workflow_models_section(s, k, p, layer, &e))
        .child(routing_section(s, k, p))
        .child(section(k, "Permissions", "When threads pause to ask you."))
        .child(scoped(k, p, Overridable::PermissionMode, "settings-permission-mode", "Mode", PERMISSION_MODE_DESC, sv("settings-permission-mode", perm)))
        .children(err("settings-permission-mode"))
        .child(perm_reviewer_section(s, k, p))
        .child(grants(s, k, p))
        .child(pre_tool(s, k, p))
        .child(section(k, "Threads", "Concurrency, limits, and safeguards."))
        .child(scoped(k, p, Overridable::MaxParallel, "settings-max-parallel", "Threads running at once", &format!("Up to {HARD_MAX_PARALLEL} across all projects."), sv("settings-max-parallel", cap)))
        .children(err("settings-max-parallel"))
        .child(scoped(k, p, Overridable::RequireGoAhead, "settings-go-ahead", "Ask before starting threads", "Coordinator suggests threads until you approve.", sv("settings-go-ahead", go_switch)))
        .children(err("settings-go-ahead"))
        .child(setting(k, "Release freeze", "Pause new thread starts while stabilizing a release.", sv("settings-freeze-new-threads", freeze_switch)))
        .children(err("settings-freeze-new-threads"))
        .child(setting(k, "Prompt snapshots", "Save latest request-boundary prompts locally (off by default, never written to transcripts).", sv("settings-prompt-snapshots", snaps_switch)))
        .children(err("settings-prompt-snapshots"))
        .child(scoped(k, p, Overridable::AutoContinueOnLimit, "settings-auto-continue", "Continue when limits reset", "Resume limit-parked threads automatically.", sv("settings-auto-continue", auto_switch)))
        .children(err("settings-auto-continue"))
        .child(scoped(k, p, Overridable::SafeguardNudge, "settings-safeguard-nudge", "Nudge on unverified safeguards", "Send one follow-up per commit for open safeguards.", sv("settings-safeguard-nudge", nudge_switch)))
        .children(err("settings-safeguard-nudge"))
        .child(workflow_cross_project_section(s, k, p))
        .child(workflow_autopilot_and_github(s, k, p, layer, &e))
}

fn routing_model_display(provider: &str, model: &str) -> String {
    let friendly = if model.contains('/') { loom_engine::pi::model_display(model) } else { loom_engine::pi::model_display(&format!("{provider}/{model}")) };
    if provider.is_empty() { friendly } else { format!("{friendly} · {provider}") }
}

fn routing_model_card(k: &Kit, slug: &str, m: &loom_core::routing::ModelSummary) -> El {
    use loom_core::routing::{PartitionStatus, RoutingOp};
    let (badge_lbl, badge_ink) = match m.status {
        PartitionStatus::Calibrated if m.active => ("Active", k.c.success.icon),
        PartitionStatus::WarmingUp => ("Warming up", theme::state_color(k, DisplayState::Working)),
        PartitionStatus::Archived => ("Archived", k.c.text_muted),
        PartitionStatus::Calibrated => ("Calibrated", k.c.text_muted),
    };
    let detail = if m.archetypes.is_empty() {
        "Collecting baseline".to_owned()
    } else {
        m.archetypes.iter().map(|a| format!("{}: {:+.1} ({})", a.archetype.as_str(), a.ewma_score, a.samples)).collect::<Vec<_>>().join(" · ")
    };
    let display = routing_model_display(&m.provider, &m.model);
    let (sl_r, prov, mdl) = (slug.to_owned(), m.provider.clone(), m.model.clone());
    let reset_btn = Button::new("Reset")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .disabled(m.total_samples == 0)
        .help(format!("Clear routing stats for {display}"))
        .on_press(move |s: &mut UiState| s.send(Command::Routing { slug: sl_r.clone(), op: RoutingOp::ResetModel { provider: prov.clone(), model: mdl.clone() } }))
        .build(k)
        .label(format!("Reset routing stats for {display}"))
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .key(format!("settings-routing-reset:{}:{}", m.provider, m.model));
    theme::lifted_card(k).key(format!("settings-routing-model:{}:{}", m.provider, m.model)).child(
        row()
            .w_full()
            .px(14.0)
            .py(10.0)
            .gap(10.0)
            .center_y()
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .gap(2.0)
                    .child(
                        row()
                            .gap(8.0)
                            .center_y()
                            .child(text(display).font(k.ty.ui_medium).color(k.c.text_base))
                            .child(theme::pill(k, badge_lbl, badge_ink))
                            .child(text(loom_core::words::plural_with(m.total_samples as usize, "sample", "samples")).font(k.ty.mono).color(k.c.text_faint)),
                    )
                    .child(text(detail).font(k.ty.caption()).color(k.c.text_muted).wrap()),
            )
            .child(reset_btn),
    )
}

/// Routing calibration inspector (inside Workflow): live `<routing_calibration>` well,
/// per-model sample partitions with per-model Reset, Pause switch, and editable `routing/rules.md` with Undo.
fn routing_section(s: &UiState, k: &Kit, p: &Project) -> El {
    use loom_core::routing::{CALIBRATION_BRIEF_MAX_CHARS, RoutingOp};
    let Some(v) = s.view() else { return col() };
    let r = &v.routing;
    let slug = p.slug.clone();
    let paused = r.paused;
    let sl_undo = slug.clone();
    let undo_label = if r.rules_history > 0 { format!("Undo ({})", r.rules_history) } else { "Undo".into() };
    let undo = Button::new(undo_label)
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .disabled(r.rules_history == 0)
        .help("Restore the previous routing/rules.md snapshot")
        .on_press(move |s: &mut UiState| s.send(Command::Routing { slug: sl_undo.clone(), op: RoutingOp::UndoRules }))
        .build(k)
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .key("settings-routing-undo");
    let sl_pause = slug.clone();
    let active = !paused;
    let status_pill = if active { theme::pill(k, "Active", k.c.success.icon) } else { theme::pill(k, "Paused", k.c.warning.icon) };
    let calibration_ctrl = row().gap(8.0).center_y().child(status_pill).child(
        Switch::new(active).label("Routing calibration").hide_label().on_toggle(move |s: &mut UiState| s.send(Command::Routing { slug: sl_pause.clone(), op: RoutingOp::SetPaused(active) })).build(k).key("settings-routing-pause"),
    );
    let brief_text = if paused {
        "(Calibration paused. <routing_calibration> is omitted from Coordinator prompts.)".to_owned()
    } else if r.calibration_brief.trim().is_empty() {
        "(No routing observations yet. Collecting baseline as threads complete.)".to_owned()
    } else {
        r.calibration_brief.trim().to_owned()
    };
    let brief_block = col()
        .w_full()
        .gap(6.0)
        .child(row().w_full().center_y().child(text("Live calibration brief").font(k.ty.ui_medium).color(k.c.text_base)).child(spacer()).child(text(format!("{} / {CALIBRATION_BRIEF_MAX_CHARS} chars", r.calibration_brief.chars().count())).font(k.ty.mono).color(k.c.text_faint)))
        .child(col().key("settings-routing-brief").w_full().padding(12.0).radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_weak).child(text(brief_text).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().selectable(true)));
    let mut models = col().key("settings-routing-models").w_full().gap(6.0);
    if r.models.is_empty() {
        models = models.child(text("No model partitions recorded yet.").font(k.ty.caption()).color(k.c.text_muted).wrap());
    } else {
        for m in &r.models {
            models = models.child(routing_model_card(k, &slug, m));
        }
    }
    let rules_editor = field(
        s, k, "Approved rules (routing/rules.md)", "Injected alongside <routing_calibration>. Human-editable Markdown with Undo snapshots.", SettingField::RoutingRules.key(),
        area_input(&s.routing_rules_edit, SettingField::RoutingRules, "Routing rules", 5, |s| &mut s.routing_rules_edit)
            .placeholder("- For multi-file-core threads, start at high effort.")
            .max_height(240.0).scroll_bar(true).on_change(|s: &mut UiState, _: &mut Tx| s.dirty.routing_rules = true).build(k).key(SettingField::RoutingRules.key()),
    );
    col()
        .key("settings-routing")
        .w_full()
        .gap(10.0)
        .child(row().w_full().gap(12.0).items_end().child(col().grow(1.0).shrink().child(section(k, "Routing calibration", "Local outcome signals that guide Coordinator model and effort picks."))).child(undo))
        .child(setting(k, "Routing calibration", "Inject <routing_calibration> into Coordinator prompts and surface routing proposals.", calibration_ctrl))
        .child(brief_block)
        .child(models)
        .child(rules_editor)
}

/// Concise description for the policy script setting.
pub(crate) const PRE_TOOL_DESC: &str = "Executable run before gated tool calls. Non-zero exit blocks (fail-closed).";

fn pre_tool(s: &UiState, k: &Kit, p: &Project) -> El {
    let f = SettingField::PreTool;
    let key = f.key();
    let input = line_input(&s.pre_tool_edit, k, f, key, "Policy script path", "/usr/local/bin/loom-policy", |s| &mut s.pre_tool_edit).grow(1.0).shrink();
    let choose = Button::new("Choose\u{2026}")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .help("Pick the policy script file")
        .on_press(|_: &mut UiState, tx: &mut Tx| {
            tx.open_file(FileDialogOptions { title: "Choose a policy script".into(), ..Default::default() }, |s: &mut UiState, r, _| {
                if let Ok(Some(path)) = r {
                    s.pre_tool_edit = TextEdit::new(path.to_string_lossy().into_owned());
                    s.commit_setting(SettingField::PreTool);
                }
            })
        })
        .build(k)
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .key("settings-pre-tool-choose");
    let empty = s.pre_tool_edit.text.trim().is_empty() && p.pre_tool.is_none();
    let clear = Button::new("Clear")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .disabled(empty)
        .help("Turn the policy script off")
        .on_press(|s: &mut UiState| {
            s.pre_tool_edit = TextEdit::new("");
            if s.setting_dirty(SettingField::PreTool) {
                s.commit_setting(SettingField::PreTool);
            } else {
                s.writes.clear(SettingField::PreTool.key());
            }
        })
        .build(k)
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .key("settings-pre-tool-clear");
    let controls = row().w_full().gap(8.0).center_y().child(input).child(choose).child(clear);
    let status = match &p.pre_tool {
        Some(path) => {
            let said = format!("On: {path}");
            trunc::middle(text(said.clone()).key("settings-pre-tool-status").font(k.ty.caption()).color(k.c.text_muted), said)
        }
        None => text("Off").key("settings-pre-tool-status").font(k.ty.caption()).color(k.c.text_muted),
    };
    col().w_full().pt(4.0).child(field(s, k, "Policy script", PRE_TOOL_DESC, key, col().w_full().gap(6.0).child(controls).child(status)))
}

fn perm_reviewer_section(s: &UiState, k: &Kit, p: &Project) -> El {
    let pol = p.permission_policy.clone();
    let pol_sw = pol.clone();
    let sw = Switch::new(pol.reviewer_enabled).label("AI permission reviewer").hide_label().on_toggle(move |s: &mut UiState| { let mut next = pol_sw.clone(); next.reviewer_enabled = !next.reviewer_enabled; apply(s, "settings-perm-reviewer", ProjectEdit::PermissionPolicy(next)); }).build(k).key("settings-perm-reviewer");
    let pol_pr = pol.clone();
    let seg_kit = crate::theme::segmented_kit(k);
    let preset_idx = match pol.preset { loom_core::perm_review::PermissionPreset::Conservative => 0, loom_core::perm_review::PermissionPreset::Balanced => 1, loom_core::perm_review::PermissionPreset::Autonomous => 2 };
    let preset = SegmentedControl::new(&["Conservative", "Balanced", "Autonomous"], Some(preset_idx)).label("Policy preset").fit().scrolls(false).on_pick(move |s: &mut UiState, i, _| { let mut next = pol_pr.clone(); next.preset = match i { 0 => loom_core::perm_review::PermissionPreset::Conservative, 2 => loom_core::perm_review::PermissionPreset::Autonomous, _ => loom_core::perm_review::PermissionPreset::Balanced }; apply(s, "settings-perm-preset", ProjectEdit::PermissionPolicy(next)); }).build(&seg_kit).key("settings-perm-preset");
    let note_in = line_input(&s.perm_guardrail_edit, k, SettingField::PermGuardrail, "settings-perm-guardrail", "AI guardrail note", "e.g. Never run cargo fmt. Ask before external sockets.", |s| &mut s.perm_guardrail_edit).w_full();
    col().w_full().gap(8.0)
        .child(setting(k, "AI permission reviewer", "Opt-in tool-free cross-model reviewer for ambiguous calls (4 s timeout fails closed to Ask).", with_saved(s, k, "settings-perm-reviewer", sw)))
        .child(setting(k, "Policy preset", "How strictly Layer 1 and the AI reviewer auto-allow routine calls. Layer 0 floor is always locked.", with_saved(s, k, "settings-perm-preset", preset)))
        .child(col().w_full().gap(4.0).child(text("Guardrail note").font(k.ty.ui_medium).color(k.c.text_base)).child(note_in))
}

/// Standing permission rules for this project.
fn grants(s: &UiState, k: &Kit, p: &Project) -> El {
    let revoke = |key: String, label: String, cmd: Command| Button::new("Revoke").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(cmd.clone())).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(key).label(label);
    let line = |words: String, key: String| trunc::middle(text(words.clone()).key(key).font(k.ty.ui).color(k.c.text_base), words).grow(1.0).shrink();
    let mut list = col().key("settings-grants").w_full().gap(6.0).role("list").label("Permission grants");
    if p.always_allow_tools.is_empty() && p.outside_grants.is_empty() && p.permission_policy.rules.is_empty() {
        list = list.child(text("None yet.").key("settings-grants-empty").font(k.ty.small).color(k.c.text_muted).wrap());
    }
    for tool in &p.always_allow_tools {
        let words = format!("Always allow {tool} inside the worktree");
        let cmd = Command::Revoke { project: p.slug.clone(), what: Revoke::AlwaysAllow(tool.clone()) };
        list = list.child(row().key(format!("settings-grant:tool:{tool}")).w_full().py(8.0).px(14.0).gap(12.0).center_y().radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_weak).role("listitem").child(line(words.clone(), format!("settings-grant-label:tool:{tool}"))).child(revoke(format!("settings-grant-revoke:tool:{tool}"), format!("Revoke: {words}"), cmd)));
    }
    for g in &p.outside_grants {
        let words = format!("Outside the worktree: {}", g.label);
        let cmd = Command::Revoke { project: p.slug.clone(), what: Revoke::Grant(g.id.clone()) };
        list = list.child(row().key(format!("settings-grant:{}", g.id)).w_full().py(8.0).px(14.0).gap(12.0).center_y().radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_weak).role("listitem").child(line(words.clone(), format!("settings-grant-label:{}", g.id))).child(revoke(format!("settings-grant-revoke:{}", g.id), format!("Revoke: {words}"), cmd)));
    }
    for r in &p.permission_policy.rules {
        let ink = match r.action { loom_core::perm_review::RuleAction::Allow => k.c.success.icon, loom_core::perm_review::RuleAction::Ask => k.c.warning.icon, loom_core::perm_review::RuleAction::Block => k.c.danger.icon };
        let cmd = Command::Revoke { project: p.slug.clone(), what: Revoke::PermissionRule(r.id.clone()) };
        list = list.child(row().key(format!("settings-grant:rule:{}", r.id)).w_full().py(8.0).px(14.0).gap(10.0).center_y().radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_weak).role("listitem").child(crate::theme::pill(k, r.action.label(), ink)).child(line(r.label.clone(), format!("settings-grant-label:rule:{}", r.id))).child(revoke(format!("settings-grant-revoke:rule:{}", r.id), format!("Revoke: {}", r.label), cmd)));
    }
    focus_recovery::with_group(s, "settings-grants", "settings-tabs", |items| {
        for tool in &p.always_allow_tools { items.push(RecoveryItem::Exact(format!("settings-grant-revoke:tool:{tool}"))); }
        for g in &p.outside_grants { items.push(RecoveryItem::Exact(format!("settings-grant-revoke:{}", g.id))); }
        for r in &p.permission_policy.rules { items.push(RecoveryItem::Exact(format!("settings-grant-revoke:rule:{}", r.id))); }
    });
    col().w_full().gap(6.0).child(section(k, "Permission grants", "Standing approvals for this project.")).child(list)
}

/// "Send test notification" control (used in Loom Settings > General).
pub(super) fn test_notification(s: &UiState, k: &Kit) -> El {
    let button = Button::new("Send test notification")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .on_press(|s: &mut UiState| {
            crate::notify::send_test(s);
        })
        .build(k)
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .key("settings-notify-test");
    let mut footer = Vec::new();
    if let Some(p) = s.notify_permission {
        let ink = if matches!(p, crate::notify::Permission::Allowed) { k.c.text_muted } else { k.c.warning.icon };
        let open_sys = p.offers_system_settings().then(|| Button::new("Open System Settings").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(crate::notify::open_system_settings).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-notify-open-system"));
        footer.push(row().w_full().gap(12.0).center_y().child(col().grow(1.0).shrink().child(text(p.sentence()).key("settings-notify-permission").font(k.ty.caption()).color(ink).wrap())).children(open_sys));
    }
    if let Some(r) = s.notify_test {
        let ink = if r == crate::notify::TestResult::Sent { k.c.text_muted } else { k.c.warning.icon };
        footer.push(crate::theme::motion::appear(text(r.sentence()).key("settings-notify-result").font(k.ty.caption()).color(ink).wrap(), crate::theme::motion::CARD));
    }
    setting_with_footer(k, "Test notification", "Post one notification now to check macOS permissions.", button, footer).key("settings-notify")
}

/// Environment: Env vars and Worktree root.
fn environment(s: &UiState, k: &Kit, p: &Project) -> El {
    let env_card = theme::lifted_card(k).px(theme::CARD_PAD).py(12.0).child(field(s, k, "Environment variables", "One KEY=VALUE per line, plain text (not for secrets).", SettingField::Env.key(), area_input(&s.env_edit, SettingField::Env, "Environment variables", 4, |s| &mut s.env_edit).placeholder("TZ=UTC").build(k).key(SettingField::Env.key())));
    col()
        .key("settings-environment")
        .w_full()
        .gap(12.0)
        .child(env_card)
        .children(inherited_env(s, k, p))
        .child(worktree_root(s, k, p))
}

fn worktree_root_scope(k: &Kit, overridden: bool, loom: &str) -> El {
    let scope = row().key("settings-scope:worktree-root").gap(6.0).center_y();
    if overridden {
        scope.child(text("Overridden").key("settings-overridden:worktree-root").font(k.ty.text_xsmall_medium).color(k.c.text_accent)).child(
            Button::new("Reset to default")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut UiState| apply(s, "settings-worktree-root", ProjectEdit::WorktreeRoot(None)))
                .build(k)
                .press_scale(crate::theme::motion::PRESS_SCALE)
                .label("Reset Worktree location to default")
                .help(format!("Use the Loom folder again: {loom}"))
                .key("settings-reset:worktree-root"),
        )
    } else {
        scope.child(text("Uses Loom default").key("settings-inherited:worktree-root").font(k.ty.text_xsmall_medium).color(k.c.text_faint)).child(
            Button::new("Change default")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut UiState| { s.open_loom_settings(); s.set_loom_tab(LoomTab::Advanced); })
                .build(k)
                .press_scale(crate::theme::motion::PRESS_SCALE)
                .label("Change default for Worktree location")
                .help("Open default worktree folder in Loom Settings (⌘,)")
                .key("settings-default-link:worktree-root"),
        )
    }
}

/// Project worktree root override.
fn worktree_root(s: &UiState, k: &Kit, p: &Project) -> El {
    const KEY: &str = "settings-worktree-root";
    let loom = s.app_settings.as_ref().map(|a| a.worktree_root.display().to_string()).unwrap_or_default();
    let own = p.worktree_root.clone().filter(|r| !r.trim().is_empty());
    let shown = own.clone().unwrap_or_else(|| loom.clone());
    let ink = if own.is_some() { k.c.text_base } else { k.c.text_muted };
    let path = trunc::middle(text(trunc::display_path(&shown, &[], &trunc::home(s.harness.fixture))).key(format!("{KEY}-path")).font(k.ty.caption()).color(ink), shown).grow(1.0).shrink();
    let choose = Button::new("Choose Folder…")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press(|_: &mut UiState, tx: &mut Tx| {
            tx.open_folder(FileDialogOptions { title: "Choose where this project's worktrees go".into(), ..Default::default() }, |s: &mut UiState, r, _| {
                if let Ok(Some(path)) = r {
                    apply(s, KEY, ProjectEdit::WorktreeRoot(Some(path.to_string_lossy().into_owned())));
                }
            });
        })
        .build(k)
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .label("Choose this project's worktree folder")
        .key(format!("{KEY}-choose"));
    theme::lifted_card(k).key(KEY).child(
        col()
            .w_full()
            .py(10.0)
            .px(14.0)
            .gap(6.0)
            .child(row().w_full().gap(8.0).center_y().child(text("Worktree location").font(k.ty.ui_medium).color(k.c.text_base)).child(spacer()).children(saved_mark(s, k, KEY)))
            .child(text("Folder for new code-thread worktrees.").font(k.ty.caption()).color(k.c.text_muted).wrap())
            .child(row().w_full().gap(8.0).center_y().child(path).child(choose))
            .child(worktree_root_scope(k, own.is_some(), &loom))
            .children(super::write_error(s, k, KEY)),
    )
}

/// Global env vars inherited from Loom Settings.
fn inherited_env(s: &UiState, k: &Kit, p: &Project) -> Option<El> {
    let app = s.app_settings.as_ref().map(|a| a.cfg.env.clone()).unwrap_or_default();
    if app.is_empty() {
        return None;
    }
    let mut list = col().key("settings-env-inherited").w_full().gap(4.0).role("list").label("Environment variables from Loom Settings");
    for (key, value) in &app {
        let words = format!("{key}={value}");
        let overridden = p.env.contains_key(key);
        let line = trunc::middle(text(words.clone()).key(format!("settings-env-inherited-label:{key}")).font(k.ty.mono).color(if overridden { k.c.text_faint } else { k.c.text_muted }), words).grow(1.0).shrink();
        let tag = if overridden { text("Overridden").key(format!("settings-env-overridden:{key}")).font(k.ty.text_xsmall_medium).color(k.c.text_muted) } else { text("Global").font(k.ty.text_xsmall).color(k.c.text_faint) };
        list = list.child(row().key(format!("settings-env-inherited:{key}")).w_full().px(14.0).py(4.0).gap(8.0).center_y().role("listitem").child(line).child(tag.nowrap()));
    }
    Some(
        col()
            .w_full()
            .gap(6.0)
            .child(cross_link(k, "settings-env-app-link", "Inherited from Loom Settings (project values override).", "Open in Loom Settings", |s: &mut UiState| {
                s.open_loom_settings();
                s.set_loom_tab(LoomTab::Advanced);
            }))
            .child(list),
    )
}

pub(super) fn format_usd(amount: f64, decimals: usize) -> String {
    let raw = format!("{:.decimals$}", amount.abs());
    let (whole, frac) = raw.split_once('.').unwrap_or((raw.as_str(), ""));
    let grouped = whole.parse::<usize>().map(loom_core::words::number).unwrap_or_else(|_| whole.to_owned());
    let sign = if amount < 0.0 { "-" } else { "" };
    if decimals == 0 { format!("{sign}${grouped}") } else { format!("{sign}${grouped}.{frac}") }
}

fn format_cost(cost: Option<f64>, coverage: usage::Coverage, unpriced: u32, decimals: usize, suffix: &str) -> String {
    let unpriced_s = loom_core::words::number(unpriced as usize);
    match (coverage, cost) {
        (usage::Coverage::Priced, Some(c)) => format!("{}{suffix}", format_usd(c, decimals)),
        (usage::Coverage::Priced, None) => "–".into(),
        (usage::Coverage::Partial, Some(c)) => format!("{}+{suffix} · {unpriced_s} unpriced", format_usd(c, decimals)),
        (usage::Coverage::Partial, None) | (usage::Coverage::Unpriced, _) => format!("– · {unpriced_s} unpriced"),
    }
}

/// Compact project usage summary with effort-segmented cost per landed thread (inside Manage).
fn usage_summary(s: &UiState, k: &Kit) -> El {
    let Some(v) = s.view() else { return col() };
    let (_, all) = usage::summarize(&v.usage);
    let cpl = usage::cost_per_landed(&v.usage, &v.threads);
    let ink_for = |cov| if cov == usage::Coverage::Priced { k.c.text_base } else { k.c.text_muted };
    let total_cost = format_cost(all.cost_usd, all.coverage(), all.unpriced_turns, 2, "");
    let detail = if all.turns == 0 { "No usage recorded yet.".to_owned() } else if cpl.landed_threads > 0 {
        format!("{} · {} tokens · {} ({} landed)", loom_core::words::plural(all.turns as usize, "turn"), theme::tokens(all.tokens()), format_cost(cpl.cost_usd_per_landed, cpl.total.coverage(), cpl.total.unpriced_turns, 2, "/landed"), loom_core::words::number(cpl.landed_threads as usize))
    } else { format!("{} · {} tokens", loom_core::words::plural(all.turns as usize, "turn"), theme::tokens(all.tokens())) };
    let mut card_body = col().w_full().child(row().key("settings-usage-cost-per-landed").w_full().px(theme::CARD_PAD).py(10.0).gap(12.0).center_y()
        .child(col().grow(1.0).shrink().gap(2.0).child(text("Usage").font(k.ty.ui_medium).color(k.c.text_base)).child(text(detail).font(k.ty.caption()).color(k.c.text_muted).wrap()))
        .child(text(total_cost).key("settings-usage-cost-per-landed-value").font(k.ty.body_medium.features(theme::ALLO_TABULAR_FEATURES)).color(ink_for(all.coverage())).nowrap()));
    if !cpl.by_effort.is_empty() {
        let rows = cpl.by_effort.iter().fold(col().key("settings-usage-by-effort").w_full().py(4.0).role("list").label("Usage by effort"), |list, e| {
            let landed_str = if e.landed_threads > 0 { format!("{} landed", loom_core::words::number(e.landed_threads as usize)) } else { "–".to_owned() };
            let turns_str = loom_core::words::plural(e.total.turns as usize, "turn");
            let per_landed_str = if e.landed_threads > 0 { format_cost(e.cost_usd_per_landed, e.total.coverage(), e.total.unpriced_turns, 2, "/landed") } else { String::new() };
            let value = format_cost(e.total.cost_usd, e.total.coverage(), e.total.unpriced_turns, 2, "");
            let ink = if e.landed_threads > 0 { ink_for(e.total.coverage()) } else { k.c.text_muted };
            let tab_cap = k.ty.caption().features(theme::ALLO_TABULAR_FEATURES);
            list.child(row().key(format!("settings-usage-effort:{}", e.effort)).w_full().px(theme::CARD_PAD).py(5.0).gap(10.0).center_y().role("listitem")
                .child(text(super::model_deck::effort_spoken(&e.effort)).font(k.ty.ui_medium).color(k.c.text_base).w(76.0).nowrap())
                .child(text(landed_str).font(tab_cap).color(if e.landed_threads > 0 { k.c.text_muted } else { k.c.text_faint }).w(76.0).nowrap())
                .child(text(turns_str).font(tab_cap).color(k.c.text_muted).w(82.0).nowrap())
                .child(text(per_landed_str).font(tab_cap).color(k.c.text_muted).grow(1.0).shrink().nowrap())
                .child(text(value).font(k.ty.body_medium.features(theme::ALLO_TABULAR_FEATURES)).color(ink).nowrap()))
        });
        card_body = card_body.child(row().w_full().px(theme::CARD_PAD).child(rune::el().grow(1.0).h(1.0).fill(k.c.border_weak).a11y_hidden())).child(rows);
    }
    theme::lifted_card(k).key("settings-usage").child(card_body)
}

/// Manage: Pause, Restart coordinator, Archive, Delete, and compact 1-line Usage summary.
fn manage(s: &UiState, k: &Kit, p: &Project) -> El {
    let slug = p.slug.clone();
    let paused = p.status == ProjectStatus::Paused;
    let (a, b, c) = (slug.clone(), slug.clone(), slug.clone());
    let pause = Button::new(if paused { "Resume" } else { "Pause" }).variant(ButtonVariant::Outline).on_press(move |s: &mut UiState| s.send(if paused { Command::Resume { slug: a.clone() } } else { Command::Pause { slug: a.clone() } })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-pause");
    let restart = Button::new("Restart coordinator").variant(ButtonVariant::Outline).on_press(move |s: &mut UiState| {
        s.send(Command::RestartCoordinator { slug: b.clone() });
        s.toast("Coordinator restarted");
    })
    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
    .key("settings-restart");
    let archive = Button::new("Archive").variant(ButtonVariant::Outline).on_press(move |s: &mut UiState| {
        s.send(Command::Archive { slug: c.clone() });
        s.screen = Screen::Main;
    })
    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
    .key("settings-archive");
    let name = p.name.clone();
    let worktrees = s.view().map(|v| v.threads.iter().filter(|t| t.branch().is_some()).count()).unwrap_or(0);
    let delete = Button::new("Delete…").variant(ButtonVariant::Danger).on_press(move |s: &mut UiState| s.confirm = Some(Confirm::Delete { slug: slug.clone(), name: name.clone(), worktrees, remove_worktrees: false })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-delete");

    col()
        .key("settings-manage")
        .w_full()
        .gap(10.0)
        .child(section(k, "Project", ""))
        .child(setting(k, if paused { "Paused" } else { "Pause project" }, "Stops running turns and blocks new messages.", pause))
        .child(setting(k, "Restart coordinator", "Stops the coordinator's turn and clears its queue.", restart))
        .child(setting(k, "Archive", "Hides the project and stops its threads.", archive))
        .child(setting(k, "Delete", "Removes Loom's project files. Git branches stay.", delete))
        .child(usage_summary(s, k))
}

/// The CLI probe lines (`settings-cli`) and Recheck button (used in Loom Settings > Advanced).
pub(super) fn cli_tools(s: &UiState, k: &Kit) -> El {
    let mut cli = col().key("settings-cli").w_full().gap(6.0);
    for pr in &s.probes {
        let name = pr.provider.as_str();
        let line = match (&pr.path, pr.usable()) {
            (Some(path), true) => format!("{name} {} · {} · via {}", pr.version.clone().unwrap_or_default(), path.display(), pr.source),
            (Some(path), false) => format!("{name} at {} · {}", path.display(), pr.problems.join(" · ")),
            (None, _) => format!("{name} · {}", if pr.problems.is_empty() { "not installed".to_owned() } else { pr.problems.join(" · ") }),
        };
        cli = cli.child(row().key(format!("settings-cli:{}", pr.provider)).w_full().gap(8.0).center_y().child(theme::dot(if pr.usable() { k.c.success.icon } else { k.c.text_faint })).child(text(line).font(k.ty.caption()).color(k.c.text_muted).wrap_anywhere().grow(1.0).shrink().min_w(0.0)));
    }
    if s.probes.is_empty() {
        cli = cli.child(theme::muted(k, if s.startup.probed { "No command-line tools found." } else { "Looking for command-line tools…" }));
    }
    let recheck = Button::new("Recheck").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(|s: &mut UiState| s.send(Command::Recheck)).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-recheck");
    col().w_full().gap(8.0).child(row().w_full().gap(12.0).items_end().child(col().grow(1.0).shrink().child(section(k, "Command-line tools", "Detected from your login shell."))).child(recheck)).child(theme::lifted_card(k).px(theme::CARD_PAD).py(10.0).child(cli))
}

#[cfg(test)]
mod tests {
    use super::fit_effort;

    fn lv(l: &[&str]) -> Vec<String> {
        l.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn a_new_model_keeps_the_effort_it_has_else_the_nearest_one() {
        let neon = lv(&["low", "medium", "high", "xhigh"]);
        assert_eq!(fit_effort(&neon, "medium"), "medium");
        assert_eq!(fit_effort(&neon, "minimal"), "low");
        assert_eq!(fit_effort(&neon, "off"), "low");
        assert_eq!(fit_effort(&neon, "max"), "xhigh");
        assert_eq!(fit_effort(&lv(&["off"]), "high"), "off");
        assert_eq!(fit_effort(&[], "medium"), "medium");
    }

    #[test]
    fn settings_memory_review_and_thread_model_paused_scenes_render_expected_controls() {
        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "settings-memory-review").unwrap().1)(&mut s);
        let v = s.view().unwrap();
        assert_eq!(loom_core::memory::needs_review_findings(&v.memory_lint).len(), 2);
        let mut rt = rune::App::new(crate::spec()).init(move || s).headless_runtime(crate::SIZE, rune::Env::new(true, 2.0));
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        let elems = rt.elements();
        assert!(elems.iter().any(|e| e.key.as_deref() == Some("settings-memory-needs-review:decisions.md")), "Needs review badge missing on decisions.md");
        assert!(elems.iter().any(|e| e.key.as_deref() == Some("settings-memory-review")), "Needs review card missing");
        assert!(elems.iter().any(|e| e.key.as_deref() == Some("settings-memory-source:0:t-0001")), "@t-0001 source thread link missing");
        assert!(elems.iter().any(|e| e.key.as_deref() == Some("settings-memory-source:1:t-0002")), "@t-0002 source thread link missing");

        let mut s2 = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "thread-model-paused").unwrap().1)(&mut s2);
        let mut rt2 = rune::App::new(crate::spec()).init(move || s2).headless_runtime(crate::SIZE, rune::Env::new(true, 2.0));
        rt2.frame(0.0);
        rt2.settle_all();
        rt2.frame(1.0 / 60.0);
        let elems2 = rt2.elements();
        assert!(elems2.iter().any(|e| e.key.as_deref() == Some("thread-model-paused")), "model pause banner missing");
        assert!(elems2.iter().any(|e| e.key.as_deref() == Some("thread-model-resume")), "Resume now button missing");
    }

    #[test]
    fn settings_selects_have_human_readable_ax_labels() {
        let check_scene = |name: &str, tweak: fn(&mut crate::state::UiState)| {
            let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
            (crate::scenes::SCENES.iter().find(|(n, _)| *n == name).unwrap().1)(&mut s);
            tweak(&mut s);
            let mut rt = rune::App::new(crate::spec()).init(move || s).headless_runtime(crate::SIZE, rune::Env::new(true, 2.0));
            rt.frame(0.0);
            rt.settle_all();
            rt.frame(1.0 / 60.0);
            let mut select_count = 0usize;
            for el in rt.elements() {
                if let Some(lbl) = el.label.as_deref() {
                    assert!(
                        !lbl.starts_with("settings-") && !lbl.starts_with("loom-settings-"),
                        "scene {name} exposed raw internal key as AX label: {lbl:?} (key={:?}, role={:?})",
                        el.key, el.role
                    );
                }
                if el.role == "combobox" || el.role == "popup" {
                    select_count += 1;
                    assert!(el.label.as_deref().is_some_and(|l| !l.trim().is_empty()), "scene {name} combobox missing AX label: {:?}", el.key);
                }
            }
            assert!(select_count > 0, "scene {name} should render at least one Select combobox");
        };
        check_scene("settings-workflow", |_| {});
        check_scene("loom-settings", |_| {});
        check_scene("loom-settings-agents", |_| {});
        check_scene("loom-settings-advanced", |s| s.disclosures.loom_timing = true);
    }

    #[test]
    fn routing_display_and_usage_formatting_are_human_friendly() {
        assert_eq!(super::routing_model_display("pi", "claude-opus-5-5"), "Claude Opus 5.5 · pi");
        assert_eq!(super::routing_model_display("claude", "claude-opus-5-5"), "Claude Opus 5.5 · claude");
        assert!(!super::PERMISSION_MODE_DESC.contains("acceptEdits"));
        assert_eq!(super::format_usd(2710.93, 2), "$2,710.93");
        assert_eq!(super::format_usd(0.45, 2), "$0.45");
        assert_eq!(crate::theme::tokens(5_570_000_000), "5.57B");
        assert_eq!(crate::theme::tokens(12_340_000), "12.34M");
    }
}
