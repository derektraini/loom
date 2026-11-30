//! Project settings: General / Memory / Environment / Usage / Advanced, as a full-window page.

use crate::state::{Confirm, SETTINGS_TABS, Screen, SettingsTab, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::{Command, ProjectPatch};
use loom_core::model::*;
use loom_core::usage;
use rune::{Cx, El, FileDialogOptions, ScrollSpec, TextEdit, Tx, col, row, spacer, text};
use rune_kit::shell::Page;
use rune_kit::{Button, ButtonVariant, ControlSize, Field, Kit, Progress, SegmentedControl, Select, Switch, TextArea, TextInput};

const MODELS: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const PERMISSION_MODES: [&str; 3] = ["auto", "acceptEdits", "manual"];

fn patch(s: &mut UiState, patch: ProjectPatch) {
    if let Some(slug) = s.current.clone() {
        s.send(Command::UpdateProject { slug, patch });
    }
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
    let back = Button::new("Back").variant(ButtonVariant::Ghost).icon(&theme::BACK).on_press(|s: &mut UiState| s.screen = Screen::Main).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("settings-back");
    Page::new(body).title(format!("{} · Settings", p.name)).leading(back).titlebar_inset(cx.titlebar_inset()).frame_inset(8.0).toolbar_in_panel().build(k)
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
    Select::new(key, &opts)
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
        .build(k, layer)
        .key(key)
}

fn general(s: &UiState, k: &Kit, p: &Project, layer: &mut Vec<El>) -> El {
    let dirty_meta = s.name_edit.text.trim() != p.name || s.goal_edit.text.trim() != p.goal.trim();
    let name = Field::new().label("Name").control(TextInput::new(&s.name_edit).label("Project name").width(None).on_edit(|s: &mut UiState| &mut s.name_edit).build(k).key("settings-name")).build(k);
    let goal = Field::new().label("Goal").control(TextArea::new(&s.goal_edit).label("Project goal").width(None).rows(2).on_edit(|s: &mut UiState| &mut s.goal_edit).build(k).key("settings-goal")).build(k);
    let save_meta = row().w_full().justify_end().child(
        Button::new("Save")
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Small)
            .disabled(!dirty_meta || s.name_edit.text.trim().is_empty())
            .on_press(|s: &mut UiState| {
                let (name, goal) = (s.name_edit.text.trim().to_owned(), s.goal_edit.text.trim().to_owned());
                patch(s, ProjectPatch { name: Some(name), goal: Some(goal), ..ProjectPatch::default() });
            })
            .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
            .key("settings-meta-save"),
    );

    let (cm, ce) = (p.coordinator.clone(), p.coordinator.clone());
    let coord_model = select(s, k, layer, "settings-coord-model", &MODELS, &p.coordinator.model, move |s, v| patch(s, ProjectPatch { coordinator: Some(AgentChoice { model: v.to_owned(), ..cm.clone() }), ..ProjectPatch::default() }));
    let coord_effort = select(s, k, layer, "settings-coord-effort", &EFFORTS, &p.coordinator.effort, move |s, v| patch(s, ProjectPatch { coordinator: Some(AgentChoice { effort: v.to_owned(), ..ce.clone() }), ..ProjectPatch::default() }));
    let cp = p.coordinator.clone();
    let usable: Vec<&str> = s.probes.iter().filter(|x| x.usable()).map(|x| x.provider.as_str()).collect();
    let coord_provider_opts: Vec<&str> = if usable.is_empty() { vec!["claude"] } else { usable };
    let coord_provider = select(s, k, layer, "settings-coord-provider", &coord_provider_opts, &p.coordinator.provider, move |s, v| patch(s, ProjectPatch { coordinator: Some(AgentChoice { provider: v.to_owned(), ..cp.clone() }), ..ProjectPatch::default() }));
    let (tm, te, tp) = (p.threads.clone(), p.threads.clone(), p.threads.clone());
    let thread_model = select(s, k, layer, "settings-thread-model", &MODELS, &p.threads.model, move |s, v| patch(s, ProjectPatch { threads: Some(AgentChoice { model: v.to_owned(), ..tm.clone() }), ..ProjectPatch::default() }));
    let thread_effort = select(s, k, layer, "settings-thread-effort", &EFFORTS, &p.threads.effort, move |s, v| patch(s, ProjectPatch { threads: Some(AgentChoice { effort: v.to_owned(), ..te.clone() }), ..ProjectPatch::default() }));
    let providers: Vec<&str> = s.probes.iter().filter(|x| x.usable()).map(|x| x.provider.as_str()).collect();
    let provider_opts: Vec<&str> = if providers.is_empty() { vec!["claude"] } else { providers };
    let thread_provider = select(s, k, layer, "settings-thread-provider", &provider_opts, &p.threads.provider, move |s, v| patch(s, ProjectPatch { threads: Some(AgentChoice { provider: v.to_owned(), ..tp.clone() }), ..ProjectPatch::default() }));
    let perm = select(s, k, layer, "settings-permission-mode", &PERMISSION_MODES, &p.permission_mode, |s, v| patch(s, ProjectPatch { permission_mode: Some(v.to_owned()), ..ProjectPatch::default() }));
    let cap_now = p.parallel_cap().to_string();
    let cap = select(s, k, layer, "settings-max-parallel", &["1", "2"], &cap_now, |s, v| patch(s, ProjectPatch { max_parallel_threads: v.parse().ok(), ..ProjectPatch::default() }));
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
        patch(s, ProjectPatch { notifications: Some(mode), ..ProjectPatch::default() })
    });
    let (go, auto) = (p.require_go_ahead, p.auto_continue_on_limit);

    // Instructions: a hard 16,000-character limit; Save is blocked past it.
    let saved = s.view().map(|v| v.instructions.as_str()).unwrap_or("");
    let count = s.instr_edit.text.chars().count();
    let over = count > INSTRUCTIONS_LIMIT;
    let dirty = s.instr_edit.text != saved;
    let counter = text(format!("{count} / {INSTRUCTIONS_LIMIT}")).key("settings-instructions-count").font(k.ty.text_xsmall).color(if over { k.c.danger.icon } else { k.c.text_faint });
    let instructions = col().w_full().gap(8.0).child(TextArea::new(&s.instr_edit).label("Project instructions").placeholder("Standing instructions sent to the coordinator and to every new thread.").width(None).rows(8).max_height(320.0).scroll_bar(true).invalid(over).on_edit(|s: &mut UiState| &mut s.instr_edit).build(k).key("settings-instructions-input")).child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(counter)
            .children(over.then(|| text("Too long to save").key("settings-instructions-over").font(k.ty.text_xsmall).color(k.c.danger.icon)))
            .child(spacer())
            .child(
                Button::new("Discard")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .disabled(!dirty)
                    .on_press(|s: &mut UiState| {
                        let saved = s.view().map(|v| v.instructions.clone()).unwrap_or_default();
                        s.instr_edit = TextEdit::new(saved);
                    })
                    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
                    .key("settings-instructions-discard"),
            )
            .child(
                Button::new("Save changes")
                    .variant(ButtonVariant::Contrast)
                    .control_size(ControlSize::Small)
                    .disabled(!dirty || over)
                    .on_press(|s: &mut UiState| {
                        if let Some(slug) = s.current.clone() {
                            s.send(Command::SaveInstructions { slug, text: s.instr_edit.text.clone() });
                        }
                    })
                    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
                    .key("settings-instructions-save"),
            ),
    );

    col()
        .key("settings-general")
        .w_full()
        .gap(10.0)
        .child(section(k, "Project", ""))
        .child(name)
        .child(goal)
        .child(save_meta)
        .child(Field::new().label("Icon").control(crate::icons::picker(k, p)).build(k))
        .child(section(k, "Coordinator", "The project conversation. It routes work and answers quick questions; it never edits files."))
        .child(setting(k, "Provider", "claude returns a structured reply; pi replies with a JSON block Loom parses.", coord_provider))
        .child(setting(k, "Model", "", coord_model))
        .child(setting(k, "Effort", "Low keeps routing fast and cheap.", coord_effort))
        .child(section(k, "Threads", "Defaults for new threads. A running thread picks up changes the next time its process starts."))
        .child(setting(k, "Provider", "Which signed-in CLI runs threads. pi threads run unattended: pi has no permission prompts.", thread_provider))
        .child(setting(k, "Model", "", thread_model))
        .child(setting(k, "Effort", "", thread_effort))
        .child(setting(k, "Permission mode", "auto: the CLI's own classifier decides and rarely asks. acceptEdits or manual: commands and writes ask you, in the thread.", perm))
        .child(setting(k, "Threads running at once", "Enforced by Loom. The ceiling is 2; a running fan-out's attempts may use up to 4.", cap))
        .child(setting(k, "Ask before starting threads", "Claude proposes threads and waits for your go-ahead.", Switch::new(go).label("Ask before starting threads").hide_label().on_toggle(move |s: &mut UiState| patch(s, ProjectPatch { require_go_ahead: Some(!go), ..ProjectPatch::default() })).build(k).key("settings-go-ahead")))
        .child(setting(k, "Continue when limits reset", "A thread stopped by a usage limit continues at the reported reset time.", Switch::new(auto).label("Continue when limits reset").hide_label().on_toggle(move |s: &mut UiState| patch(s, ProjectPatch { auto_continue_on_limit: Some(!auto), ..ProjectPatch::default() })).build(k).key("settings-auto-continue")))
        .child(setting(k, "Notifications", "Claude posted, a thread hit an error, needs input or is parked on a usage limit.", notify))
        .child(test_notification(s, k))
        .child(section(k, "Instructions", "Sent to the coordinator and to every new thread."))
        .child(instructions)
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
    let toggle = setting(k, "Project memory", "Claude saves decisions, requirements and pitfalls as it works, and every new thread starts with them. Off: nothing is read or captured.", Switch::new(on).label("Project memory").hide_label().on_toggle(move |s: &mut UiState| patch(s, ProjectPatch { memory_enabled: Some(!on), ..ProjectPatch::default() })).build(k).key("settings-memory-enabled"));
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
        let (a, b) = (slug.clone(), slug.clone());
        let (fa, fb) = (file.clone(), file.clone());
        out = out.child(
            col()
                .key("settings-memory-editor")
                .w_full()
                .gap(8.0)
                .child(text(file.clone()).font(k.ty.ui_medium).color(k.c.text_base))
                .child(TextArea::new(&s.memory_edit).label(format!("Edit {file}")).width(None).rows(10).max_height(360.0).scroll_bar(true).on_edit(|s: &mut UiState| &mut s.memory_edit).on_change(|s: &mut UiState, _: &mut Tx| s.memory_dirty = true).build(k).key("settings-memory-input"))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(
                            Button::new("Delete file")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Small)
                                .on_press(move |s: &mut UiState| {
                                    s.send(Command::DeleteMemoryFile { slug: a.clone(), file: fa.clone() });
                                    s.memory_file = None;
                                    s.memory_dirty = false;
                                })
                                .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
                                .key("settings-memory-delete"),
                        )
                        .child(spacer())
                        .child(
                            Button::new("Save")
                                .variant(ButtonVariant::Contrast)
                                .control_size(ControlSize::Small)
                                .disabled(!s.memory_dirty)
                                .on_press(move |s: &mut UiState| {
                                    s.send(Command::SaveMemoryFile { slug: b.clone(), file: fb.clone(), text: s.memory_edit.text.clone() });
                                    s.memory_dirty = false;
                                })
                                .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
                                .key("settings-memory-save"),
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
                    .child(Switch::new(on).label("Use worktree").on_toggle(move |s: &mut UiState| {
                        let mut repos = all_a.clone();
                        repos[i].use_worktree = !on;
                        patch(s, ProjectPatch { repos: Some(repos), ..ProjectPatch::default() });
                    })
                    .build(k)
                    .key(format!("settings-repo-worktree:{}", r.name)))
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

    let saved_env = p.env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\n");
    let saved_setup = p.repos.first().map(|r| r.setup_cmd.clone()).unwrap_or_default();
    let dirty = s.env_edit.text.trim() != saved_env.trim() || s.setup_edit.text.trim() != saved_setup.trim();
    let repos_now = p.repos.clone();
    let save = Button::new("Save environment").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).disabled(!dirty).on_press(move |s: &mut UiState| {
        let env = s.env_edit.text.lines().filter_map(|l| l.trim().split_once('=')).filter(|(k, _)| !k.trim().is_empty()).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect();
        let mut repos = repos_now.clone();
        if let Some(r) = repos.first_mut() {
            r.setup_cmd = s.setup_edit.text.trim().to_owned();
        }
        patch(s, ProjectPatch { env: Some(env), repos: Some(repos), ..ProjectPatch::default() });
    })
    .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
    .key("settings-env-save");

    col()
        .key("settings-environment")
        .w_full()
        .gap(10.0)
        .child(section(k, "Repositories", "Local git checkouts. Each code thread gets its own worktree and branch; Loom never fetches or pushes."))
        .child(repos)
        .child(row().child(add))
        .child(section(k, "Setup command", "Runs in each new worktree of the first repository before the thread starts (for example: npm ci)."))
        .child(TextInput::new(&s.setup_edit).label("Setup command").placeholder("npm ci").width(None).on_edit(|s: &mut UiState| &mut s.setup_edit).build(k).key("settings-setup"))
        .child(section(k, "Environment variables", "One KEY=VALUE per line, passed to every thread. Not for secrets: this is stored as plain text. Everything else is inherited from your shell."))
        .child(TextArea::new(&s.env_edit).label("Environment variables").placeholder("TZ=UTC").width(None).rows(4).on_edit(|s: &mut UiState| &mut s.env_edit).build(k).key("settings-env"))
        .child(row().w_full().justify_end().child(save))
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
    let mut out = col().key("settings-usage").w_full().gap(10.0).child(section(k, "Usage", "Tokens by thread and by the conversation. Idle threads cost nothing: their processes are closed.")).child(table).child(text("* API-equivalent cost reported by the CLI, as per-turn deltas. A subscription is not billed this amount.").font(k.ty.text_xsmall).color(k.c.text_faint).wrap());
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
        let line = match (&pr.path, pr.usable()) {
            (Some(path), true) => format!("{} {} · {} · found via {}", pr.provider, pr.version.clone().unwrap_or_default(), path.display(), pr.source),
            (Some(path), false) => format!("{} at {} · {}", pr.provider, path.display(), pr.problems.join("; ")),
            (None, _) => format!("{} · {}", pr.provider, if pr.problems.is_empty() { "not installed".to_owned() } else { pr.problems.join("; ") }),
        };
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
