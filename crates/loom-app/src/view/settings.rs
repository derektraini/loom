//! Project settings: General / Memory / Environment / Usage / Advanced, as a full-window page.

use crate::state::{Confirm, SETTINGS_TABS, Screen, SettingField, SettingsTab, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::{Command, ProjectPatch};
use loom_core::model::*;
use loom_core::usage;
use rune::{Cx, El, FileDialogOptions, ScrollSpec, TextEdit, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Progress, SegmentedControl, Select, Switch, TextArea, TextInput};

const MODELS: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const PERMISSION_MODES: [&str; 3] = ["acceptEdits", "manual", "auto"];

fn patch(s: &mut UiState, patch: ProjectPatch) {
    if let Some(slug) = s.current.clone() {
        s.send(Command::UpdateProject { slug, patch });
    }
}

/// A picker or switch applies at once: send it and say "Saved" beside it.
fn apply(s: &mut UiState, key: &str, p: ProjectPatch) {
    patch(s, p);
    s.mark_saved(key);
}

/// The brief "Saved" beside a setting that was just applied, when it is showing.
fn saved_mark(s: &UiState, k: &Kit, key: &str) -> Option<El> {
    s.saved_shown(key).then(|| theme::motion::appear(text("Saved").key(format!("settings-saved:{key}")).font(k.ty.text_xsmall_medium).color(k.c.success.icon).nowrap(), theme::motion::CARD))
}

/// A control with its "Saved" mark in front of it.
fn with_saved(s: &UiState, k: &Kit, key: &str, control: El) -> El {
    row().gap(8.0).center_y().children(saved_mark(s, k, key)).child(control)
}

/// A labelled text field: the label (with "Saved" at its end once the field commits), what the
/// setting decides, then the field. Named by its label for screen readers, as the kit's Field is.
fn field(s: &UiState, k: &Kit, label: &str, desc: &str, key: &str, control: El) -> El {
    let head = row().w_full().min_h(16.0).gap(8.0).center_y().child(text(label.to_owned()).font(rune::TextStyle { line_height: 16.0, ..k.ty.ui_medium }).color(k.c.text_base)).child(spacer()).children(saved_mark(s, k, key)).a11y_hidden();
    let mut c = col().role("group").label(label.to_owned()).gap(8.0).w_full().child(head);
    if !desc.is_empty() {
        c = c.description(desc.to_owned()).child(text(desc.to_owned()).font(k.ty.small).color(k.c.text_muted).wrap().w_full().a11y_hidden());
    }
    c.child(control)
}

/// Escape in a settings field puts back the saved value (and stays on the page); with nothing
/// to put back it falls through to the page's own Escape (Back).
fn escape_restores(f: SettingField) -> impl Fn(&mut UiState, &rune::KeyEvent, &mut Tx) -> bool + 'static {
    move |s: &mut UiState, ev: &rune::KeyEvent, _: &mut Tx| matches!(ev.key, rune::Key::Escape) && s.restore_setting(f)
}

/// The text input of a one-line setting: commits on blur and on Enter.
fn line_input(current: &TextEdit, k: &Kit, f: SettingField, label: &str, placeholder: &str, edit: fn(&mut UiState) -> &mut TextEdit) -> El {
    TextInput::new(current)
        .label(label.to_owned())
        .placeholder(placeholder.to_owned())
        .width(None)
        .on_edit(edit)
        .on_submit(move |s: &mut UiState, _: &mut Tx| s.commit_setting(f))
        .on_blur(move |s: &mut UiState, _: &mut Tx| s.commit_setting(f))
        .on_key(escape_restores(f))
        .build(k)
        .key(f.key())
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
    let selected = SETTINGS_TABS.iter().position(|(t, _, _)| *t == s.settings_tab).unwrap_or(0);
    let labels: Vec<&str> = SETTINGS_TABS.iter().map(|(_, l, _)| *l).collect();
    let tabs = SegmentedControl::new(&labels, Some(selected)).label("Settings section").width(Some(660.0)).as_tabs().on_pick(|s: &mut UiState, i, _| s.settings_tab = SETTINGS_TABS[i.min(SETTINGS_TABS.len() - 1)].0).build(k).key("settings-tabs");
    let content = match s.settings_tab {
        SettingsTab::General => general(s, k, p, layer),
        SettingsTab::Memory => memory(s, k, p),
        SettingsTab::Prompts => super::prompts::manager(s, k),
        SettingsTab::Environment => environment(s, k, p),
        SettingsTab::Usage => usage_tab(s, k),
        SettingsTab::Advanced => advanced(s, k, p),
    };
    let body = col().key("settings").w_full().h_full().min_h(0.0).child(row().w_full().justify_center().py(12.0).child(tabs)).child(k.scroll_bar(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(col().w_full().items_center().px(24.0).pb(32.0).child(col().w_full().max_w(680.0).gap(18.0).child(content)))));
    let back = Button::new("Back").variant(ButtonVariant::Ghost).icon(&theme::BACK).on_press(|s: &mut UiState| s.leave_settings()).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-back");
    super::surface(cx, s, k, back, "Settings".to_owned(), vec![], body)
}

fn section(k: &Kit, title: &str, hint: &str) -> El {
    let mut c = col().w_full().gap(3.0).pt(6.0).child(text(title.to_owned()).font(k.ty.body_medium).color(k.c.text_base));
    if !hint.is_empty() {
        c = c.child(text(hint.to_owned()).font(k.ty.small).color(k.c.text_muted).wrap());
    }
    c
}

/// One labelled setting row with a control at the end.
fn setting(k: &Kit, title: &str, desc: &str, control: El) -> El {
    row().w_full().py(10.0).px(14.0).gap(12.0).center_y().radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_weak).child(col().grow(1.0).shrink().gap(2.0).child(text(title.to_owned()).font(k.ty.ui_medium).color(k.c.text_base)).children((!desc.is_empty()).then(|| text(desc.to_owned()).font(k.ty.small).color(k.c.text_muted).wrap()))).child(control)
}

fn select(s: &UiState, k: &Kit, layer: &mut Vec<El>, key: &'static str, options: &[&str], current: &str, choose: impl Fn(&mut UiState, &str) + Clone + 'static) -> El {
    // Keep a current value that is not in the list (a custom model id) selectable.
    let mut opts: Vec<String> = options.iter().map(|o| (*o).to_owned()).collect();
    if !opts.iter().any(|o| o == current) {
        opts.insert(0, current.to_owned());
    }
    let trigger = Select::new(key, &opts)
        .current(Some(current))
        .label(key)
        .width(150.0)
        .open(s.open_menu.as_deref() == Some(key))
        .on_toggle(move |s: &mut UiState| s.open_menu = if s.open_menu.as_deref() == Some(key) { None } else { Some(key.to_owned()) })
        .on_close(|s: &mut UiState| s.open_menu = None)
        .on_choose(move |s: &mut UiState, opt: &str, _: &mut Tx| {
            s.open_menu = None;
            choose(s, opt);
        })
        .build(k, layer);
    // Rune anchors the popup and restores keyboard focus using the trigger's own key.
    row().key(key).child(trigger)
}

fn worker_choice(current: &AgentChoice, provider: &str) -> AgentChoice {
    if current.provider == provider {
        return current.clone();
    }
    let fallback = if provider == "codex" { "" } else { "opus" };
    AgentChoice {
        provider: provider.to_owned(),
        model: loom_core::handoff::model_for(provider, &current.model, fallback),
        effort: loom_core::handoff::effort_for(provider, &current.effort),
    }
}

fn general(s: &UiState, k: &Kit, p: &Project, layer: &mut Vec<El>) -> El {
    let name = field(s, k, "Name", "", SettingField::Name.key(), line_input(&s.name_edit, k, SettingField::Name, "Project name", "", |s| &mut s.name_edit));
    let goal = field(s, k, "Goal", "What this project is for. The coordinator and every new thread read it.", SettingField::Goal.key(), area_input(&s.goal_edit, SettingField::Goal, "Project goal", 2, |s| &mut s.goal_edit).build(k).key(SettingField::Goal.key()));

    let (cm, ce) = (p.coordinator.clone(), p.coordinator.clone());
    let coord_model = select(s, k, layer, "settings-coord-model", &MODELS, &p.coordinator.model, move |s, v| apply(s, "settings-coord-model", ProjectPatch { coordinator: Some(AgentChoice { model: v.to_owned(), ..cm.clone() }), ..ProjectPatch::default() }));
    let coord_effort = select(s, k, layer, "settings-coord-effort", &EFFORTS, &p.coordinator.effort, move |s, v| apply(s, "settings-coord-effort", ProjectPatch { coordinator: Some(AgentChoice { effort: v.to_owned(), ..ce.clone() }), ..ProjectPatch::default() }));
    let cp = p.coordinator.clone();
    let usable: Vec<&str> = s.probes.iter().filter(|x| x.usable() && x.provider != "codex").map(|x| x.provider.as_str()).collect();
    let coord_provider_opts: Vec<&str> = if usable.is_empty() { vec!["claude"] } else { usable };
    let coord_provider = select(s, k, layer, "settings-coord-provider", &coord_provider_opts, &p.coordinator.provider, move |s, v| apply(s, "settings-coord-provider", ProjectPatch { coordinator: Some(AgentChoice { provider: v.to_owned(), ..cp.clone() }), ..ProjectPatch::default() }));
    let (tm, te, tp) = (p.threads.clone(), p.threads.clone(), p.threads.clone());
    let codex = p.threads.provider == "codex";
    let thread_model = if codex {
        let model = if tm.model.is_empty() { "Codex default" } else { &tm.model };
        theme::muted(k, model.to_owned()).key("settings-thread-model")
    } else {
        select(s, k, layer, "settings-thread-model", &MODELS, &p.threads.model, move |s, v| apply(s, "settings-thread-model", ProjectPatch { threads: Some(AgentChoice { model: v.to_owned(), ..tm.clone() }), ..ProjectPatch::default() }))
    };
    let efforts: &[&str] = if codex { &["low", "medium", "high", "xhigh"] } else { &EFFORTS };
    let thread_effort = select(s, k, layer, "settings-thread-effort", efforts, &p.threads.effort, move |s, v| apply(s, "settings-thread-effort", ProjectPatch { threads: Some(AgentChoice { effort: v.to_owned(), ..te.clone() }), ..ProjectPatch::default() }));
    let providers: Vec<&str> = s.probes.iter().filter(|x| x.usable()).map(|x| x.provider.as_str()).collect();
    let provider_opts: Vec<&str> = if providers.is_empty() { vec!["claude"] } else { providers };
    let thread_provider = select(s, k, layer, "settings-thread-provider", &provider_opts, &p.threads.provider, move |s, v| {
        apply(s, "settings-thread-provider", ProjectPatch { threads: Some(worker_choice(&tp, v)), ..ProjectPatch::default() });
    });
    let mut worker_desc = "Which of your signed-in CLIs does the work.".to_owned();
    if codex {
        if let Some(account) = s.probes.iter().find(|pr| pr.provider == "codex").and_then(|pr| pr.account.as_deref()) {
            worker_desc.push_str(&format!(" Codex is using {account}."));
        }
    } else if p.threads.provider == "pi" {
        worker_desc.push_str(" pi threads run without permission prompts.");
    }
    let perm = select(s, k, layer, "settings-permission-mode", &PERMISSION_MODES, &p.permission_mode, |s, v| apply(s, "settings-permission-mode", ProjectPatch { permission_mode: Some(v.to_owned()), ..ProjectPatch::default() }));
    let permission_desc = if codex {
        "acceptEdits and auto allow worktree edits. In acceptEdits, Codex asks before running untrusted commands. In auto, Codex requests approval when it needs broader access. Manual starts read-only."
    } else {
        "When a thread stops to ask you. acceptEdits (default): edits go ahead, commands ask. manual: edits and commands both ask. auto: rarely; the CLI judges what is safe, and it can run destructive commands outside the worktree without asking. You answer in the thread."
    };
    let cap_now = p.parallel_cap().to_string();
    let cap = select(s, k, layer, "settings-max-parallel", &["1", "2"], &cap_now, |s, v| apply(s, "settings-max-parallel", ProjectPatch { max_parallel_threads: v.parse().ok(), ..ProjectPatch::default() }));
    let notify_now = match p.notifications {
        NotifyMode::Default => "when needed",
        NotifyMode::EveryTurn => "every turn",
        NotifyMode::Off => "off",
    };
    let notify = select(s, k, layer, "settings-notifications", &["when needed", "every turn", "off"], notify_now, |s, v| {
        let mode = match v {
            "every turn" => NotifyMode::EveryTurn,
            "off" => NotifyMode::Off,
            _ => NotifyMode::Default,
        };
        apply(s, "settings-notifications", ProjectPatch { notifications: Some(mode), ..ProjectPatch::default() })
    });
    let (go, auto) = (p.require_go_ahead, p.auto_continue_on_limit);
    let go_switch = Switch::new(go).label("Ask before starting threads").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-go-ahead", ProjectPatch { require_go_ahead: Some(!go), ..ProjectPatch::default() })).build(k).key("settings-go-ahead");
    let prs = p.pull_requests;
    let pr_switch = Switch::new(prs).label("Pull requests").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-pull-requests", ProjectPatch { pull_requests: Some(!prs), ..ProjectPatch::default() })).build(k).key("settings-pull-requests");
    let auto_switch = Switch::new(auto).label("Continue when limits reset").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-auto-continue", ProjectPatch { auto_continue_on_limit: Some(!auto), ..ProjectPatch::default() })).build(k).key("settings-auto-continue");

    // Instructions: a hard 16,000-character limit; past it nothing is saved.
    let count = s.instr_edit.text.chars().count();
    let over = count > INSTRUCTIONS_LIMIT;
    let counter = text(format!("{count} / {INSTRUCTIONS_LIMIT}")).key("settings-instructions-count").font(k.ty.text_xsmall).color(if over { k.c.danger.icon } else { k.c.text_faint });
    let instructions = col()
        .w_full()
        .gap(8.0)
        .child(area_input(&s.instr_edit, SettingField::Instructions, "Project instructions", 8, |s| &mut s.instr_edit).placeholder("Standing instructions sent to the coordinator and to every new thread.").max_height(320.0).scroll_bar(true).invalid(over).build(k).key(SettingField::Instructions.key()))
        .child(row().w_full().gap(8.0).center_y().child(counter).children(over.then(|| text("Too long to save: shorten it to 16,000 characters").key("settings-instructions-over").font(k.ty.text_xsmall).color(k.c.danger.icon))));

    let sv = |key: &str, control: El| with_saved(s, k, key, control);
    col()
        .key("settings-general")
        .w_full()
        .gap(10.0)
        .child(section(k, "Project", "Changes are saved as you make them."))
        .child(name)
        .child(goal)
        .child(field(s, k, "Icon", "How this project looks in the sidebar and the Overview.", "settings-icon", crate::icons::picker(k, p)))
        .child(section(k, "Coordinator", "The conversation you talk to. It decides which thread takes each piece of work and answers quick questions; it never edits files."))
        .child(setting(k, "Provider", "The coordinator runs on your signed-in Claude or pi CLI. You can select Codex separately for threads.", sv("settings-coord-provider", coord_provider)))
        .child(setting(k, "Model", "The model the conversation runs on.", sv("settings-coord-model", coord_model)))
        .child(setting(k, "Effort", "How long it thinks before answering. Low keeps replies quick and cheap.", sv("settings-coord-effort", coord_effort)))
        .child(section(k, "Threads", "What new threads start with. A running thread picks up a change the next time it starts."))
        .child(setting(k, "Provider", &worker_desc, sv("settings-thread-provider", thread_provider)))
        .child(setting(k, "Model", "The model new threads run on.", sv("settings-thread-model", thread_model)))
        .child(setting(k, "Effort", "How long a thread thinks before it acts. Higher is slower and more thorough.", sv("settings-thread-effort", thread_effort)))
        .child(setting(k, "Permission mode", permission_desc, sv("settings-permission-mode", perm)))
        .child(setting(k, "Threads running at once", "How many threads work at the same time; the rest wait their turn. At most 2, or 4 for a fan-out's attempts.", sv("settings-max-parallel", cap)))
        .child(setting(k, "Ask before starting threads", "The coordinator proposes threads and starts nothing until you say go.", sv("settings-go-ahead", go_switch)))
        .child(setting(k, "Continue when limits reset", "A thread stopped by a usage limit carries on by itself when the limit resets. Off: you resume it.", sv("settings-auto-continue", auto_switch)))
        .child(setting(k, "Pull requests", "Adds Open PR to Review: pushes the thread's branch to origin and opens a pull request with the GitHub CLI (gh), then shows its state on the thread. Off: Loom never pushes, and the local merge is the only way to land work.", sv("settings-pull-requests", pr_switch)))
        .child(setting(k, "Notifications", "When Loom tells you something happened: when needed (a reply, an error, a question, a usage limit), after every turn, or never.", sv("settings-notifications", notify)))
        .child(test_notification(s, k))
        .child(field(s, k, "Instructions", "Standing instructions you give the coordinator and every new thread. Cmd+Enter or leaving the field saves them.", SettingField::Instructions.key(), instructions))
        .child(text("Projects, threads and memory stay on this Mac. Prompts and project text are sent to the model provider through your own signed-in CLI; Loom holds no credentials.").key("settings-disclosure").font(k.ty.text_xsmall).color(k.c.text_faint).wrap())
}

/// "Send test notification": posts one now, whatever the window focus, so the macOS permission
/// can be granted when it suits. What happened is said in place; the permission state itself is
/// not shown, because the notification library cannot read it without asking.
fn test_notification(s: &UiState, k: &Kit) -> El {
    let button = Button::new("Send test notification")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut UiState| {
            crate::notify::send_test(s);
        })
        .build(k)
        .press_scale(crate::theme::motion::PRESS_SCALE)
        .key("settings-notify-test");
    let mut c = col().key("settings-notify").w_full().gap(6.0).child(setting(k, "Test notification", "Sends one notification now, even with Loom in front. The first one makes macOS ask whether Loom may notify you.", button));
    if let Some(r) = s.notify_test {
        let ink = if r == crate::notify::TestResult::Sent { k.c.text_muted } else { k.c.warning.icon };
        c = c.child(crate::theme::motion::appear(text(r.sentence()).key("settings-notify-result").font(k.ty.small).color(ink).wrap().px(14.0), crate::theme::motion::CARD));
    }
    c
}

fn memory(s: &UiState, k: &Kit, p: &Project) -> El {
    let Some(v) = s.view() else { return col() };
    let slug = p.slug.clone();
    let on = p.memory_enabled;
    let toggle = setting(k, "Project memory", "Claude saves decisions, requirements and pitfalls as it works, and every new thread starts with them. Off: nothing is read or captured.", with_saved(s, k, "settings-memory-enabled", Switch::new(on).label("Project memory").hide_label().on_toggle(move |s: &mut UiState| apply(s, "settings-memory-enabled", ProjectPatch { memory_enabled: Some(!on), ..ProjectPatch::default() })).build(k).key("settings-memory-enabled")));
    let sl = slug.clone();
    let undo = Button::new(format!("Undo last change{}", if v.memory_history > 0 { format!(" ({})", v.memory_history) } else { String::new() })).variant(ButtonVariant::Outline).control_size(ControlSize::Small).disabled(v.memory_history == 0).on_press(move |s: &mut UiState| s.send(Command::UndoMemory { slug: sl.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-memory-undo");

    let mut files = col().key("settings-memory-files").w_full().gap(2.0);
    for (name, body) in &v.memory_files {
        let entries = body.lines().filter(|l| l.starts_with("## ")).count();
        let (n, b) = (name.clone(), body.clone());
        let selected = s.memory_file.as_deref() == Some(name.as_str());
        files = files.child(
            k.interactive(row().w_full().px(10.0).py(7.0).gap(8.0).center_y().radius(k.radius.md).fill(if selected { k.c.layer_02 } else { rune::Color::TRANSPARENT }).role("button").label(format!("Open {name}")).focusable(true).child(rune::icon(&rune_kit::glyphs::FILE_TEXT, 16.0).color(k.c.icon_muted)).child(text(name.clone()).font(k.ty.ui).color(k.c.text_base).grow(1.0).shrink()).child(theme::faint(k, loom_core::words::plural_with(entries, "entry", "entries"))))
                .on_press(move |s: &mut UiState| {
                    s.commit_setting(SettingField::Memory);
                    s.memory_file = Some(n.clone());
                    s.memory_edit = TextEdit::new(b.clone());
                    s.memory_dirty = false;
                })
                .key(format!("settings-memory-file:{name}")),
        );
    }
    if v.memory_files.is_empty() {
        files = files.child(theme::muted(k, "Nothing saved yet. Tell Claude \"remember that…\" in the conversation, or let threads report what they learn.").wrap());
    }

    let mut out = col().key("settings-memory").w_full().gap(10.0).child(section(k, "Memory", "")).child(toggle).child(row().w_full().gap(12.0).items_end().child(col().grow(1.0).shrink().child(section(k, "Auto memory", "Files Claude keeps for this project. You can read, edit and delete them."))).child(undo)).child(files);
    if let Some(file) = &s.memory_file {
        let a = slug.clone();
        let fa = file.clone();
        out = out.child(
            col()
                .key("settings-memory-editor")
                .w_full()
                .gap(8.0)
                .child(text(file.clone()).font(k.ty.ui_medium).color(k.c.text_base))
                .child(row().w_full().gap(8.0).center_y().child(spacer()).children(saved_mark(s, k, SettingField::Memory.key())))
                .child(area_input(&s.memory_edit, SettingField::Memory, &format!("Edit {file}"), 10, |s| &mut s.memory_edit).max_height(360.0).scroll_bar(true).on_change(|s: &mut UiState, _: &mut Tx| s.memory_dirty = true).build(k).key(SettingField::Memory.key()))
                .child(theme::faint(k, "Saved when you leave the field or press Cmd+Enter. Escape puts back the saved text.").wrap())
                .child(
                    row().w_full().gap(8.0).child(
                        Button::new("Delete file")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(move |s: &mut UiState| {
                                s.send(Command::DeleteMemoryFile { slug: a.clone(), file: fa.clone() });
                                s.memory_file = None;
                                s.memory_dirty = false;
                            })
                            .build(k)
                            .press_scale(crate::theme::motion::PRESS_SCALE)
                            .key("settings-memory-delete"),
                    ),
                ),
        );
    }
    out.child(section(k, "Index", "What the coordinator and new threads see first (MEMORY.md, generated).")).child(col().key("settings-memory-index").w_full().padding(12.0).radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_weak).child(text(if v.memory_index.trim().is_empty() { "(empty)".to_owned() } else { v.memory_index.trim().to_owned() }).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().selectable(true)))
}

fn environment(s: &UiState, k: &Kit, p: &Project) -> El {
    let mut repos = col().key("settings-repos").w_full().gap(6.0);
    for (i, r) in p.repos.iter().enumerate() {
        let (all_a, all_b) = (p.repos.clone(), p.repos.clone());
        let on = r.use_worktree;
        repos = repos.child(
            theme::card(k).key(format!("settings-repo:{}", r.name)).child(
                row()
                    .w_full()
                    .px(12.0)
                    .py(10.0)
                    .gap(10.0)
                    .center_y()
                    .child(col().grow(1.0).shrink().gap(2.0).child(text(r.name.clone()).font(k.ty.ui_medium).color(k.c.text_base)).child({
                        // The repository's folder (the home folder as "~"), cut in the middle.
                        let said = format!("{} · base {}", trunc::display_path(&r.path, &[], &trunc::home(s.fixture)), if r.base.is_empty() { "(current branch)" } else { &r.base });
                        trunc::middle(theme::faint(k, said.clone()), format!("{} · base {}", r.path, if r.base.is_empty() { "(current branch)" } else { &r.base }))
                    }).children((!on).then(|| text("No worktree: threads edit this folder directly and can collide with each other and with you.").font(k.ty.text_xsmall).color(k.c.warning.icon).wrap())))
                    .child(with_saved(s, k, &format!("settings-repo-worktree:{}", r.name), Switch::new(on).label("Use worktree").on_toggle(move |s: &mut UiState| {
                        let mut repos = all_a.clone();
                        repos[i].use_worktree = !on;
                        apply(s, &format!("settings-repo-worktree:{}", all_a[i].name), ProjectPatch { repos: Some(repos), ..ProjectPatch::default() });
                    })
                    .build(k)
                    .key(format!("settings-repo-worktree:{}", r.name))))
                    .child(Button::new("Remove").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut UiState| {
                        let mut repos = all_b.clone();
                        repos.remove(i);
                        patch(s, ProjectPatch { repos: Some(repos), ..ProjectPatch::default() });
                    })
                    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
                    .key(format!("settings-repo-remove:{}", r.name))),
            ),
        );
    }
    if p.repos.is_empty() {
        repos = repos.child(theme::muted(k, "No repositories. Threads will be research threads with a private work folder."));
    }
    let existing = p.repos.clone();
    let add = Button::new("Add repository").variant(ButtonVariant::Outline).control_size(ControlSize::Small).icon(&theme::PLUS).on_press_tx(move |_: &mut UiState, tx: &mut Tx| {
        let existing = existing.clone();
        tx.open_folder(FileDialogOptions { title: "Add a repository".into(), ..Default::default() }, move |s: &mut UiState, r, _| {
            if let Ok(Some(path)) = r {
                let name = slugify(&path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".into()), 30);
                if existing.iter().any(|r| r.name == name) {
                    s.toast(format!("A repository named {name} is already in this project."));
                    return;
                }
                let mut repos = existing.clone();
                repos.push(Repo { name, path: path.to_string_lossy().into_owned(), base: String::new(), use_worktree: true, setup_cmd: String::new() });
                patch(s, ProjectPatch { repos: Some(repos), ..ProjectPatch::default() });
            }
        })
    })
    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
    .key("settings-repo-add");

    col()
        .key("settings-environment")
        .w_full()
        .gap(10.0)
        .child(section(k, "Repositories", "The local git checkouts threads work in. Each code thread gets its own worktree and branch; Loom never fetches or pushes."))
        .child(repos)
        .child(row().child(add))
        .child(field(s, k, "Setup command", "What to run in each new worktree of the first repository before its thread starts (for example: npm ci).", SettingField::Setup.key(), line_input(&s.setup_edit, k, SettingField::Setup, "Setup command", "npm ci", |s| &mut s.setup_edit)))
        .child(field(s, k, "Environment variables", "One KEY=VALUE per line, given to every thread; everything else comes from your shell. Stored as plain text, so not for secrets. Cmd+Enter or leaving the field saves them.", SettingField::Env.key(), area_input(&s.env_edit, SettingField::Env, "Environment variables", 4, |s| &mut s.env_edit).placeholder("TZ=UTC").build(k).key(SettingField::Env.key())))
}

fn usage_tab(s: &UiState, k: &Kit) -> El {
    let Some(v) = s.view() else { return col() };
    let (by, all) = usage::summarize(&v.usage);
    let cell = |t: String, w: f32, ink| text(t).font(k.ty.text_xsmall).color(ink).w(w).align(rune::Align::End);
    let header = row().w_full().px(12.0).py(6.0).gap(8.0).child(text("Scope").font(k.ty.text_xsmall_medium).color(k.c.text_muted).grow(1.0)).child(cell("Turns".into(), 44.0, k.c.text_muted)).child(cell("Input".into(), 64.0, k.c.text_muted)).child(cell("Output".into(), 64.0, k.c.text_muted)).child(cell("Cache read".into(), 76.0, k.c.text_muted)).child(cell("Cache write".into(), 76.0, k.c.text_muted)).child(cell("Cost*".into(), 64.0, k.c.text_muted));
    let line = |id: &str, title: String, t: &usage::Totals, strong: bool| {
        row()
            .key(format!("settings-usage-row:{id}"))
            .w_full()
            .px(12.0)
            .py(8.0)
            .gap(8.0)
            .center_y()
            .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
            .child(trunc::end(text(title.clone()).font(if strong { k.ty.ui_medium } else { k.ty.small }).color(k.c.text_base), title).grow(1.0).shrink())
            .child(cell(t.turns.to_string(), 44.0, k.c.text_base))
            .child(cell(theme::tokens(t.input), 64.0, k.c.text_base))
            .child(cell(theme::tokens(t.output), 64.0, k.c.text_base))
            .child(cell(theme::tokens(t.cache_read), 76.0, k.c.text_base))
            .child(cell(theme::tokens(t.cache_write), 76.0, k.c.text_base))
            .child(cell(t.cost_usd.map(|c| format!("${c:.4}")).unwrap_or_else(|| "–".into()), 64.0, k.c.text_base))
    };
    let mut table = theme::card(k).key("settings-usage-table").child(header);
    if let Some(t) = by.get("coordinator") {
        table = table.child(line("coordinator", "Conversation (coordinator)".into(), t, false));
    }
    for (id, t) in by.iter().filter(|(id, _)| id.as_str() != "coordinator") {
        let title = v.threads.iter().find(|x| &x.id == id).map(|x| format!("{} · {}", x.id, x.title)).unwrap_or_else(|| id.clone());
        table = table.child(line(id, title, t, false));
    }
    table = table.child(line("total", "Total".into(), &all, true));
    if v.usage.is_empty() {
        table = table.child(row().w_full().px(12.0).py(12.0).child(theme::muted(k, "No usage recorded yet.")));
    }

    let meter = |label: &str, value: Option<f32>, key: &str| {
        let pct = value.map(|v| if v > 1.0 { v / 100.0 } else { v }.clamp(0.0, 1.0));
        setting(k, label, &pct.map(|p| format!("{:.0}% used", p * 100.0)).unwrap_or_else(|| "Not reported yet".into()), col().w(180.0).child(Progress::new(Some(pct.unwrap_or(0.0))).build(k))).key(key.to_owned())
    };
    let mut out = col().key("settings-usage").w_full().gap(10.0).child(section(k, "Usage", "Tokens by thread and by the conversation. A thread costs nothing while it is not working: its process is closed.")).child(table).child(text("* API-equivalent cost reported by the CLI, as per-turn deltas. A subscription is not billed this amount.").font(k.ty.text_xsmall).color(k.c.text_faint).wrap());
    out = out.child(section(k, "Plan limits", "As last reported by the CLI.")).child(meter("Five-hour window", v.meters.five_hour, "settings-usage-5h")).child(meter("Seven-day window", v.meters.seven_day, "settings-usage-7d"));
    if let Some(t) = v.meters.resets_at {
        out = out.child(theme::faint(k, format!("Status {} · resets {}", v.meters.status, loom_core::schedule::format_local(t))));
    }
    out
}

fn advanced(s: &UiState, k: &Kit, p: &Project) -> El {
    let slug = p.slug.clone();
    let paused = p.status == ProjectStatus::Paused;
    let (a, b, c) = (slug.clone(), slug.clone(), slug.clone());
    let pause = Button::new(if paused { "Resume" } else { "Pause" }).variant(ButtonVariant::Outline).on_press(move |s: &mut UiState| s.send(if paused { Command::Resume { slug: a.clone() } } else { Command::Pause { slug: a.clone() } })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-pause");
    let restart = Button::new("Restart Claude").variant(ButtonVariant::Outline).on_press(move |s: &mut UiState| {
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
    let worktrees = s.view().map(|v| v.threads.iter().filter(|t| t.branch.is_some()).count()).unwrap_or(0);
    let delete = Button::new("Delete…").variant(ButtonVariant::Danger).on_press(move |s: &mut UiState| s.confirm = Some(Confirm::Delete { slug: slug.clone(), name: name.clone(), worktrees, remove_worktrees: false })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-delete");

    let mut cli = col().key("settings-cli").w_full().gap(6.0);
    for pr in &s.probes {
        let mut line = match (&pr.path, pr.usable()) {
            (Some(path), true) => format!("{} {} · {} · found via {}", pr.provider, pr.version.clone().unwrap_or_default(), path.display(), pr.source),
            (Some(path), false) => format!("{} at {} · {}", pr.provider, path.display(), pr.problems.join("; ")),
            (None, _) => format!("{} · {}", pr.provider, if pr.problems.is_empty() { "not installed".to_owned() } else { pr.problems.join("; ") }),
        };
        if let Some(account) = &pr.account {
            line.push_str(&format!(" · {account}"));
        }
        cli = cli.child(row().w_full().gap(8.0).center_y().child(theme::dot(if pr.usable() { k.c.success.icon } else { k.c.text_faint })).child(text(line).font(k.ty.small).color(k.c.text_muted).wrap().grow(1.0).shrink()));
    }
    let recheck = Button::new("Recheck").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(|s: &mut UiState| s.send(Command::Recheck)).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-recheck");

    col()
        .key("settings-advanced")
        .w_full()
        .gap(10.0)
        .child(section(k, "Project", ""))
        .child(setting(k, if paused { "Paused" } else { "Pause project" }, "Stops every thread and the coordinator and refuses new messages. Resuming does not replay interrupted work.", pause))
        .child(setting(k, "Restart Claude", "If replies aren't getting through: stops the coordinator's current turn and clears its queue. Threads are not touched.", restart))
        .child(setting(k, "Archive", "Hides the project and stops its threads. Unarchive from the sidebar.", archive))
        .child(setting(k, "Delete", "Removes the project's files from this Mac. Branches are always kept.", delete))
        .child(row().w_full().gap(12.0).items_end().child(col().grow(1.0).shrink().child(section(k, "Command-line tools", "Loom drives your own signed-in CLIs. It finds them through your login shell, so it works when launched from Finder."))).child(recheck))
        .child(cli)
        .child(theme::faint(k, "While any thread is working, Loom holds a keep-awake assertion (caffeinate -i) so the Mac does not idle-sleep.").wrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_thread_provider_uses_its_own_model_and_effort() {
        let claude = AgentChoice { provider: "claude".into(), model: "opus".into(), effort: "max".into() };
        let codex = worker_choice(&claude, "codex");
        assert_eq!(codex.provider, "codex");
        assert_eq!(codex.model, "");
        assert_eq!(codex.effort, "medium");
        assert_eq!(worker_choice(&codex, "claude").model, "opus");
    }
}
