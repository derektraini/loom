//! Loom Settings: app-wide page (Cmd+,) with 3 clean tabs: General / Agents / Advanced.
//! Every control applies at once.

use super::settings::{AUTOPILOT_LOOP_LABELS, NOTIFY_LABELS, PERMISSION_MODE_DESC, autopilot_advanced_summary, autopilot_advanced_toggle, autopilot_pipeline_strip, autopilot_rebase_labels, autopilot_seg, autopilot_thresh_labels, cli_tools, effort_desc, effort_options_for, effort_select_options, fit_effort, format_usd, model_options_for, notify_label, notify_mode, permission_mode_options, saved_mark, section, select, select_labeled, setting, setting_with_footer, test_notification, with_saved};
use crate::state::{LOOM_TABS, LoomField, LoomTab, UiState};
use crate::theme;
use crate::trunc;
use loom_core::autopilot::{AutopilotAdvisorThreshold, RebasePolicy, clamp_max_loops};
use loom_core::hub::{Command, ConfigEdit};
use loom_core::model::{AdvisorReview, AgentChoice, Appearance, BuildCleanup, Config, Density, HARD_MAX_PARALLEL, INSTRUCTIONS_LIMIT, PermissionMode, PrLandingMode};
use loom_core::usage;
use rune::{Cx, El, FileDialogOptions, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SegmentedControl, Switch, TextArea};

pub const TITLE: &str = "Loom Settings";
pub const SCOPE: &str = "All projects on this Mac";

fn apply(s: &mut UiState, key: &str, patch: ConfigEdit) {
    s.send(Command::UpdateConfig(patch));
    s.mark_saved(key);
}

pub fn page(s: &UiState, cx: &mut Cx<UiState>, k: &Kit, layer: &mut Vec<El>) -> El {
    let selected = LOOM_TABS.iter().position(|(t, _)| *t == s.loom_tab).unwrap_or(0);
    let labels: Vec<&str> = LOOM_TABS.iter().map(|(_, l)| *l).collect();
    // `scrolls(false)`: rune-kit's scrolling tab viewport clips the groove's border; the tabs fit.
    let seg_k = theme::segmented_kit(k);
    let tabs = SegmentedControl::new(&labels, Some(selected)).label("Loom Settings section").fit().as_tabs().scrolls(false).on_pick(|s: &mut UiState, i, tx| { tx.instant(); s.set_loom_tab(LOOM_TABS[i.min(LOOM_TABS.len() - 1)].0); }).build(&seg_k).key("loom-settings-tabs");
    let content = match s.loom_tab {
        LoomTab::General => general(s, k, layer),
        LoomTab::Agents => agents(s, k, layer),
        LoomTab::Advanced => advanced(s, k, layer),
    };
    let scope = text(SCOPE).key("loom-settings-scope").font(k.ty.caption()).color(k.c.text_muted);
    let tabs_bar = row().w_full().justify_center().px(24.0).py(12.0).child(row().w_full().max_w(super::SETTINGS_COLUMN).child(tabs));
    let body = col().key("loom-settings").w_full().h_full().min_h(0.0).child(tabs_bar).child(k.scroll_bar(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).scroll_margin(theme::SCROLL_FADE).child(col().w_full().items_center().px(24.0).pt(12.0).pb(32.0).child(col().w_full().max_w(super::SETTINGS_COLUMN).gap(18.0).child(content)))));
    let back = Button::new("Back").variant(ButtonVariant::Ghost).icon(&theme::BACK).on_press(|s: &mut UiState| s.leave_loom_settings()).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-back");
    let project = s.project().is_some().then(|| Button::new("Project Settings").variant(ButtonVariant::Ghost).on_press(|s: &mut UiState| { s.leave_loom_settings(); s.open_project_settings(); }).build(k).press_scale(theme::motion::PRESS_SCALE).help("This project's settings (⌘;)").key("loom-settings-open-project"));
    super::surface(cx, s, k, back, TITLE.to_owned(), [Some(scope), project].into_iter().flatten().collect(), body)
}

fn cfg(s: &UiState) -> Config {
    s.app_settings.as_ref().map(|a| a.cfg.clone()).unwrap_or_default()
}

#[expect(clippy::too_many_arguments, reason = "each argument is an independent input; a parameter type comes with the type cuts")]
fn choice<T: Copy + PartialEq + 'static>(s: &UiState, k: &Kit, layer: &mut Vec<El>, (key, a11y_label): (&'static str, &'static str), values: &[T], current: T, words: impl Fn(T) -> String, make: impl Fn(T) -> ConfigEdit + Clone + 'static) -> El {
    let mut pairs: Vec<(T, String)> = values.iter().map(|v| (*v, words(*v))).collect();
    if !pairs.iter().any(|(v, _)| *v == current) {
        pairs.insert(0, (current, words(current)));
    }
    let opts: Vec<(String, String)> = pairs.iter().map(|(_, w)| (w.clone(), w.clone())).collect();
    let now = words(current);
    with_saved(
        s,
        k,
        key,
        select_labeled(s, k, layer, (key, a11y_label), &opts, &now, move |s, label| {
            if let Some((v, _)) = pairs.iter().find(|(_, w)| w == label) {
                apply(s, key, make(*v));
            }
        }),
    )
}

fn secs_words(v: u64, zero: Option<&str>) -> String {
    match (v, zero) {
        (0, Some(z)) => z.to_owned(),
        (v, _) if v >= 60 && v % 60 == 0 => format!("{} min", v / 60),
        (v, _) => format!("{v} s"),
    }
}

fn switch(s: &UiState, k: &Kit, key: &'static str, label: &str, on: bool, make: fn(bool) -> ConfigEdit) -> El {
    with_saved(s, k, key, Switch::new(on).label(label.to_owned()).hide_label().on_toggle(move |s: &mut UiState| apply(s, key, make(!on))).build(k).key(key))
}

fn path_control(k: &Kit, key: &'static str, subject: &str, current: Option<&str>, shown_default: &str, folder: bool, make: fn(Option<String>) -> ConfigEdit) -> El {
    let words = current.map(str::to_owned).unwrap_or_else(|| shown_default.to_owned());
    let ink = if current.is_some() { k.c.text_base } else { k.c.text_muted };
    let line = trunc::middle(text(words.clone()).key(format!("{key}-path")).font(k.ty.caption()).color(ink), words).grow(1.0).shrink();
    let choose = Button::new(if folder { "Choose Folder…" } else { "Choose…" }).variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |_: &mut UiState, tx: &mut Tx| {
        let done = move |s: &mut UiState, path: std::path::PathBuf| apply(s, key, make(Some(path.to_string_lossy().into_owned())));
        if folder {
            tx.open_folder(FileDialogOptions { title: "Choose a folder".into(), ..Default::default() }, move |s: &mut UiState, r, _| { if let Ok(Some(p)) = r { done(s, p); } });
        } else {
            tx.open_files(FileDialogOptions { title: "Choose the program".into(), ..Default::default() }, move |s: &mut UiState, r, _| { if let Ok(Some(mut p)) = r && !p.is_empty() { done(s, p.remove(0)); } });
        }
    }).build(k).press_scale(theme::motion::PRESS_SCALE).label(if folder { format!("Choose {subject}") } else { format!("Choose {subject} program") }).key(format!("{key}-choose"));
    let clear = current.is_some().then(|| Button::new("Clear").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut UiState| apply(s, key, make(None))).build(k).press_scale(theme::motion::PRESS_SCALE).label(format!("Clear {subject}")).key(format!("{key}-clear")));
    row().key(key).w_full().gap(8.0).center_y().px(14.0).child(line).child(choose).children(clear)
}

fn loomctl_row(s: &UiState, k: &Kit) -> El {
    use crate::cli_install::LoomctlStatus;
    let status = s.loomctl_status.as_ref();
    let button = match status {
        Some(LoomctlStatus::Installed { .. }) => Button::new("Remove").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(crate::cli_install::remove_for_ui).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-loomctl-action"),
        Some(LoomctlStatus::Conflict { .. }) => Button::new("Install in PATH").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).disabled(true).help("Another loomctl is already installed").build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-loomctl-action"),
        Some(LoomctlStatus::SourceMissing) => Button::new("Install in PATH").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).disabled(true).help("Bundled loomctl not found next to this app").build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-loomctl-action"),
        Some(LoomctlStatus::NoWritableDir) => Button::new("Install in PATH").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).disabled(true).help("No writable PATH directory available").build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-loomctl-action"),
        Some(LoomctlStatus::NotInstalled { .. }) | None => Button::new("Install in PATH").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(crate::cli_install::install_for_ui).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-loomctl-action"),
    };
    let (dot_ink, text_ink, words) = match status {
        Some(st @ LoomctlStatus::Installed { .. }) => (k.c.success.icon, k.c.text_muted, st.summary()),
        Some(st @ LoomctlStatus::Conflict { .. }) => (k.c.warning.icon, k.c.warning.icon, st.summary()),
        Some(st) => (k.c.text_faint, k.c.text_muted, st.summary()),
        None => (k.c.text_faint, k.c.text_muted, "Checking PATH for loomctl…".to_owned()),
    };
    let status_el = row().key("loom-settings-loomctl-status").w_full().gap(8.0).center_y().child(theme::dot(dot_ink)).child(text(words).font(k.ty.caption()).color(text_ink).wrap_anywhere().grow(1.0).shrink());
    setting_with_footer(k, "Install loomctl in PATH", "Symlink the bundled loomctl without overwriting existing tools.", button, vec![status_el]).key("loom-settings-loomctl")
}

/// General: Appearance, Notifications, Build cleanup, Reuse builds, loomctl PATH, Global instructions.
fn general(s: &UiState, k: &Kit, layer: &mut Vec<El>) -> El {
    let c = cfg(s);
    let notify = select(s, k, layer, ("loom-settings-notifications", "Default notifications"), &NOTIFY_LABELS, notify_label(c.default_notifications), |s, v| apply(s, "loom-settings-notifications", ConfigEdit::DefaultNotifications(notify_mode(v))));
    let away = choice(s, k, layer, ("loom-settings-away", "Hold results while away"), &[0, 15 * 60, 30 * 60, 60 * 60], c.away_after_secs, |v| secs_words(v, Some("Off")), ConfigEdit::AwayAfterSecs);
    let cleanup = choice(s, k, layer, ("loom-settings-build-cleanup", "Build cleanup"), &BuildCleanup::ALL, c.build_cleanup, |v| v.label().to_owned(), ConfigEdit::BuildCleanup);
    let reuse = switch(s, k, "loom-settings-reuse-builds", "Reuse recent builds", c.reuse_builds, ConfigEdit::ReuseBuilds);
    let looks: Vec<&str> = Appearance::ALL.iter().map(|a| a.label()).collect();
    let now = Appearance::ALL.iter().position(|a| *a == c.appearance);
    let seg_k = theme::segmented_kit(k);
    let appearance = SegmentedControl::new(&looks, now)
        .label("Appearance")
        .width(Some(240.0))
        .on_pick(|s: &mut UiState, i, _| {
            let look = Appearance::ALL[i.min(Appearance::ALL.len() - 1)];
            if let Some(a) = s.app_settings.as_mut() {
                a.cfg.appearance = look;
            }
            apply(s, "loom-settings-appearance", ConfigEdit::Appearance(look));
        })
        .build(&seg_k)
        .key("loom-settings-appearance-picker");
    let densities: Vec<&str> = Density::ALL.iter().map(|d| d.label()).collect();
    let density_now = Density::ALL.iter().position(|d| *d == c.density);
    let density = SegmentedControl::new(&densities, density_now)
        .label("Density")
        .width(Some(240.0))
        .on_pick(|s: &mut UiState, i, _| {
            let d = Density::ALL[i.min(Density::ALL.len() - 1)];
            if let Some(a) = s.app_settings.as_mut() {
                a.cfg.density = d;
            }
            apply(s, "loom-settings-density", ConfigEdit::Density(d));
        })
        .build(&seg_k)
        .key("loom-settings-density-picker");

    col()
        .key("loom-settings-general")
        .w_full()
        .gap(10.0)
        .child(section(k, "Appearance", ""))
        .child(setting(k, "Theme", "Follow macOS or pin Light or Dark.", with_saved(s, k, "loom-settings-appearance", appearance)))
        .child(setting(k, "Density", "Comfortable default spacing or Compact for denser transcripts.", with_saved(s, k, "loom-settings-density", density)))
        .child(section(k, "Notifications", "Defaults for projects without an override."))
        .child(setting(k, "Notify me", "When needed, every turn, or off.", with_saved(s, k, "loom-settings-notifications", notify)))
        .child(test_notification(s, k))
        .child(setting(k, "Hold results while I'm away", "Batch results into one catch-up. Asks still arrive.", away))
        .child(section(k, "Builds", "Worktree build folders (target, node_modules, .build)."))
        .child(setting(k, "Clean up when done", "Remove build output after threads finish.", cleanup))
        .child(setting(k, "Reuse recent builds", "APFS-clone recent Rust builds into new worktrees.", reuse))
        .child(section(k, "Command-line tool", ""))
        .child(loomctl_row(s, k))
        .child(instructions_editor(s, k))
        .child(section(k, "About", ""))
        .child(setting(k, "Version", &about_version_words(&s.tot.identity), Button::new("What's New…").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(|s: &mut UiState| s.open_whats_new()).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-whats-new")))
        .child(text("Data stays on this Mac. Prompts use your signed-in CLI.").key("loom-settings-disclosure").font(k.ty.text_xsmall).color(k.c.text_faint).wrap())
        .child(text("Woven locally on this Mac.").key("loom-settings-about-nod").font(k.ty.text_xsmall).color(k.c.text_faint).wrap())
}

fn about_version_words(id: &loom_core::build_identity::BuildIdentity) -> String {
    match id.channel {
        loom_core::build_identity::BuildChannel::Release => format!("Loom {} · Official Release", id.version),
        loom_core::build_identity::BuildChannel::Tot => format!("Loom {} · {}", id.version, id.pill_text()),
    }
}

fn status_line(k: &Kit, key: &str, ok: bool, words: String) -> El {
    row().key(key.to_owned()).w_full().gap(8.0).center_y().child(theme::dot(if ok { k.c.success.icon } else { k.c.text_faint })).child(text(words).font(k.ty.caption()).color(k.c.text_muted).wrap().grow(1.0).shrink())
}

fn agent_role_pickers(s: &UiState, k: &Kit, layer: &mut Vec<El>, current: &Config, role: u8) -> ([El; 2], Vec<String>) {
    let choice = match role {
        0 => current.default_coordinator.clone(),
        1 => current.default_threads.clone(),
        _ => current.default_advisor.clone(),
    };
    let set = move |c: AgentChoice| match role {
        0 => ConfigEdit::DefaultCoordinator(c),
        1 => ConfigEdit::DefaultThreads(c),
        _ => ConfigEdit::DefaultAdvisor(c),
    };
    let ids: [(&'static str, &'static str); 2] = match role {
        0 => [("loom-settings-coord-model", "Default Coordinator model"), ("loom-settings-coord-effort", "Default Coordinator effort")],
        1 => [("loom-settings-thread-model", "Default Threads model"), ("loom-settings-thread-effort", "Default Threads effort")],
        _ => [("loom-settings-advisor-model", "Default Advisor model"), ("loom-settings-advisor-effort", "Default Advisor effort")],
    };
    let (cm, ce) = (choice.clone(), choice.clone());
    let model = select_labeled(s, k, layer, ids[0], &model_options_for(s, &choice.provider, &choice.model), &choice.model, move |s, v| {
        let effort = fit_effort(&effort_options_for(s, &cm.provider, v), &cm.effort);
        apply(s, ids[0].0, set(AgentChoice { provider: cm.provider.clone(), model: v.to_owned(), effort }))
    });
    let levels = effort_options_for(s, &choice.provider, &choice.model);
    let effort = select_labeled(s, k, layer, ids[1], &effort_select_options(&levels), &choice.effort, move |s, v| apply(s, ids[1].0, set(AgentChoice { effort: v.to_owned(), ..ce.clone() })));
    ([with_saved(s, k, ids[0].0, model), with_saved(s, k, ids[1].0, effort)], levels)
}

fn agents_workflow_section(s: &UiState, k: &Kit, layer: &mut Vec<El>, current: &Config) -> El {
    let perm = with_saved(s, k, "loom-settings-permission-mode", select_labeled(s, k, layer, ("loom-settings-permission-mode", "Default permission mode"), &permission_mode_options(), current.default_permission_mode.as_str(), |s, v| PermissionMode::parse(v).into_iter().for_each(|m| apply(s, "loom-settings-permission-mode", ConfigEdit::DefaultPermissionMode(m)))));
    let caps: Vec<usize> = (1..=HARD_MAX_PARALLEL).collect();
    let cap = choice(s, k, layer, ("loom-settings-max-parallel", "Threads running at once"), &caps, current.default_max_parallel.clamp(1, HARD_MAX_PARALLEL), |n| n.to_string(), ConfigEdit::DefaultMaxParallel);
    let go = switch(s, k, "loom-settings-go-ahead", "Ask before starting threads", current.default_require_go_ahead, ConfigEdit::DefaultRequireGoAhead);
    let auto = switch(s, k, "loom-settings-auto-continue", "Continue when limits reset", current.default_auto_continue_on_limit, ConfigEdit::DefaultAutoContinueOnLimit);
    let prs = switch(s, k, "loom-settings-pull-requests", "Pull requests", current.default_pull_requests, ConfigEdit::DefaultPullRequests);
    let prs_on = current.default_pull_requests;
    let landing_labels: Vec<&str> = PrLandingMode::ALL.iter().map(|m| m.label()).collect();
    let landing_selected = PrLandingMode::ALL.iter().position(|m| *m == current.default_pr_landing_mode).unwrap_or(0);
    let seg_k = theme::segmented_kit(k);
    let landing_seg = with_saved(
        s, k, "loom-settings-pr-landing-mode",
        SegmentedControl::new(&landing_labels, Some(landing_selected))
            .label("PR landing mode").fit().scrolls(false)
            .on_pick(move |s: &mut UiState, i, _| { if prs_on && let Some(&mode) = PrLandingMode::ALL.get(i) { apply(s, "loom-settings-pr-landing-mode", ConfigEdit::DefaultPrLandingMode(mode)); } })
            .build(&seg_k).key("loom-settings-pr-landing-mode"),
    );
    let landing_desc = match current.default_pr_landing_mode {
        PrLandingMode::SignAndMerge => "Single action signs safeguards, signs commits, pushes, and merges into base (default).",
        PrLandingMode::SignAndPushPr => "Sign safeguards, sign commits, and push PR now. Merge PR separately once checks and reviews pass.",
    };
    let nudge = switch(s, k, "loom-settings-safeguard-nudge", "Nudge on unverified safeguards", current.default_safeguard_nudge, ConfigEdit::DefaultSafeguardNudge);
    let memory = switch(s, k, "loom-settings-memory", "Project memory", current.default_memory_enabled, ConfigEdit::DefaultMemoryEnabled);
    let auto_warning = (current.default_permission_mode == PermissionMode::Auto).then(|| text("Projects using default run in auto (asks only on high-risk calls).").key("loom-settings-auto-warning").font(k.ty.small).color(k.c.warning.icon).wrap().px(14.0));
    let gh_missing = s.app_settings.as_ref().is_some_and(|a| matches!(a.gh, Some(Err(_))));
    let pr_note = (gh_missing && current.default_pull_requests).then(|| text("GitHub CLI (gh) not found. Check Advanced.").key("loom-settings-gh-missing").font(k.ty.small).color(k.c.warning.icon).wrap().px(14.0));
    col()
        .w_full()
        .gap(10.0)
        .child(section(k, "Default workflow", "Inherited by every project unless overridden."))
        .child(setting(k, "Permission mode", PERMISSION_MODE_DESC, perm))
        .children(auto_warning)
        .child(setting(k, "Threads running at once", &format!("Up to {HARD_MAX_PARALLEL} across all projects."), cap))
        .child(running_line(s, k))
        .child(setting(k, "Ask before starting threads", "Coordinator suggests threads until you approve.", go))
        .child(setting(k, "Continue when limits reset", "Resume limit-parked threads automatically.", auto))
        .child(setting(k, "Nudge on unverified safeguards", "Send one follow-up per commit for open safeguards.", nudge))
        .child(setting(k, "Pull requests", "Enable GitHub PR actions in Review, Queue, and Coordinator via gh.", prs))
        .children(pr_note)
        .child(col().key("loom-settings-pr-landing-mode-row").w_full().pl(16.0).opacity(if prs_on { 1.0 } else { 0.45 }).child(setting(k, "PR landing mode", landing_desc, landing_seg)))
        .child(setting(k, "Project memory", "Save project decisions and pitfalls for new threads.", memory))
        .child(agents_autopilot_section(s, k, current))
}

fn agents_autopilot_section(s: &UiState, k: &Kit, current: &Config) -> El {
    use loom_core::model::Overridable as O;
    const AP_OVERRIDABLES: [O; 5] = [O::Autopilot, O::AutopilotAdvisorThreshold, O::AutopilotMaxLoops, O::AutopilotRebasePolicy, O::AutopilotFixVerification];
    let thresh_sel = AutopilotAdvisorThreshold::ALL.iter().position(|v| *v == current.default_autopilot_advisor_threshold).unwrap_or(0);
    let ap_thresh = with_saved(s, k, "loom-settings-autopilot-threshold", autopilot_seg(k, "loom-settings-autopilot-threshold", "Advisor notes to act on", &autopilot_thresh_labels(), thresh_sel, |s, i| if let Some(&v) = AutopilotAdvisorThreshold::ALL.get(i) { apply(s, "loom-settings-autopilot-threshold", ConfigEdit::DefaultAutopilotAdvisorThreshold(v)); }));
    let summary = autopilot_advanced_summary(current.default_autopilot_max_loops, current.default_autopilot_rebase_policy, current.default_autopilot_fix_verification);
    let mut sub = col().w_full().pl(16.0).gap(10.0).opacity(if current.default_autopilot { 1.0 } else { 0.72 })
        .child(setting(k, "Advisor notes to act on", current.default_autopilot_advisor_threshold.description(), ap_thresh))
        .child(autopilot_advanced_toggle(k, "loom-settings-autopilot-advanced", s.disclosures.autopilot_settings.is_open(), summary, None, |s| s.disclosures.autopilot_settings.toggle()));
    if s.disclosures.autopilot_settings.is_open() {
        let loop_sel = usize::from(clamp_max_loops(current.default_autopilot_max_loops).saturating_sub(1));
        let ap_loops = with_saved(s, k, "loom-settings-autopilot-max-loops", autopilot_seg(k, "loom-settings-autopilot-max-loops", "Max retry loops", &AUTOPILOT_LOOP_LABELS, loop_sel, |s, i| apply(s, "loom-settings-autopilot-max-loops", ConfigEdit::DefaultAutopilotMaxLoops(clamp_max_loops((i + 1) as u8)))));
        let rebase_sel = RebasePolicy::ALL.iter().position(|v| *v == current.default_autopilot_rebase_policy).unwrap_or(0);
        let ap_rebase = with_saved(s, k, "loom-settings-autopilot-rebase-policy", autopilot_seg(k, "loom-settings-autopilot-rebase-policy", "Rebase timing", &autopilot_rebase_labels(), rebase_sel, |s, i| if let Some(&v) = RebasePolicy::ALL.get(i) { apply(s, "loom-settings-autopilot-rebase-policy", ConfigEdit::DefaultAutopilotRebasePolicy(v)); }));
        let ap_fix_verif = switch(s, k, "loom-settings-autopilot-fix-verification", "Fix failed verification", current.default_autopilot_fix_verification, ConfigEdit::DefaultAutopilotFixVerification);
        sub = sub.child(setting(k, "Max retry loops", "Separate budgets for review/fix and rebase turns before escalating to Needs you.", ap_loops))
            .child(setting(k, "Rebase timing", current.default_autopilot_rebase_policy.description(), ap_rebase))
            .child(setting(k, "Fix failed verification", "Bundle unresolved test/verification failures into one fix turn before Advisor.", ap_fix_verif));
    }
    let overridden_note = s.project().filter(|p| AP_OVERRIDABLES.iter().any(|&o| p.overrides(o))).map(|p| text(format!("{} overrides one or more of these in Project Settings.", p.name)).font(k.ty.small).color(k.c.text_muted).wrap().px(14.0));
    col().key(AUTOPILOT_KEY).w_full().gap(10.0)
        .child(section(k, "Auto-pilot", "Run checks, fixes, rebases, and PR push automatically. Never merges."))
        .child(autopilot_pipeline_strip(k, "loom-settings-autopilot-pipeline", current.default_autopilot, &loom_core::autopilot::pipeline_stages(&current.project_defaults())))
        .child(setting(k, "Auto-pilot", "Run code threads until Sign & Merge. Never merges.", switch(s, k, "loom-settings-autopilot", "Auto-pilot", current.default_autopilot, ConfigEdit::DefaultAutopilot)))
        .child(sub.children(overridden_note))
}

/// Agents: Default Coordinator/Threads/Advisor models + hidden models picker + Default workflow toggles.
fn agents(s: &UiState, k: &Kit, layer: &mut Vec<El>) -> El {
    let current = cfg(s);
    let ([cm, ce], coord_levels) = agent_role_pickers(s, k, layer, &current, 0);
    let ([tm, te], thread_levels) = agent_role_pickers(s, k, layer, &current, 1);
    let ([am, ae], advisor_levels) = agent_role_pickers(s, k, layer, &current, 2);
    let advisor_review = choice(s, k, layer, ("loom-settings-advisor-review", "Advisor pre-land review"), &AdvisorReview::ALL, current.default_advisor_review, |v| v.label().to_owned(), ConfigEdit::DefaultAdvisorReview);
    col()
        .key("loom-settings-agents")
        .w_full()
        .gap(10.0)
        .child(section(k, "Default models", "Used by projects unless overridden in Project Settings."))
        .child(section(k, "Coordinator", ""))
        .child(setting(k, "Model", "", cm))
        .child(setting(k, "Effort", effort_desc(&coord_levels, "Thinking depth before replying."), ce))
        .child(section(k, "Threads", ""))
        .child(setting(k, "Model", "", tm))
        .child(setting(k, "Effort", effort_desc(&thread_levels, "Thinking depth before acting."), te))
        .child(section(k, "Advisor", "Read-only second opinion on finished diffs and safeguards."))
        .child(setting(k, "Pre-land review", "When Advisor reviews finished code threads.", advisor_review))
        .child(setting(k, "Model", "", am))
        .child(setting(k, "Effort", effort_desc(&advisor_levels, "Thinking depth for reviews."), ae))
        .child(models(s, k))
        .child(agents_workflow_section(s, k, layer, &current))
}

/// The key of Agents > Models.
pub const MODELS_KEY: &str = "loom-settings-models";
/// The key of Agents > Auto-pilot.
pub const AUTOPILOT_KEY: &str = "loom-settings-autopilot-section";

fn change_models(s: &mut UiState, patch: ConfigEdit) {
    if let Some(a) = s.app_settings.as_mut() {
        patch.apply_to(&mut a.cfg);
    }
    apply(s, MODELS_KEY, patch);
}

fn model_default_use(c: &Config, m: &str) -> Option<&'static str> {
    match (c.default_coordinator.model == m, c.default_threads.model == m, c.default_advisor.model == m) {
        (true, true, true) => Some("Default for coordinator, threads, advisor"),
        (true, true, false) => Some("Default for coordinator and threads"),
        (true, false, true) => Some("Default for coordinator and advisor"),
        (false, true, true) => Some("Default for threads and advisor"),
        (true, false, false) => Some("Default for coordinator"),
        (false, true, false) => Some("Default for threads"),
        (false, false, true) => Some("Default for advisor"),
        _ => None,
    }
}

fn model_group_card(k: &Kit, c: &Config, backend: &str, name: &str, provider_shown: usize, items: Vec<(String, String)>) -> El {
    let off: Vec<String> = items.iter().filter(|(m, _)| c.hidden_models.contains(m)).map(|(m, _)| m.clone()).collect();
    let on: Vec<String> = items.iter().filter(|(m, _)| !c.hidden_models.contains(m)).map(|(m, _)| m.clone()).collect();
    let (word, help, patch, blocked) = if !off.is_empty() {
        ("Show all", format!("Show every {name} model"), ConfigEdit::ShowModels(off), false)
    } else {
        let hideable: Vec<String> = on.iter().filter(|m| model_default_use(c, m).is_none()).cloned().collect();
        let (last, blocked) = (hideable.len() == provider_shown, hideable.is_empty() || hideable.len() == provider_shown);
        let help = if hideable.is_empty() { "Active default models cannot be hidden".to_owned() } else if last { "Keep at least one model visible".to_owned() } else if hideable.len() < on.len() { format!("Hide non-default {name} models") } else { format!("Hide every {name} model") };
        ("Hide all", help, ConfigEdit::HideModels(hideable), blocked)
    };
    let group_button = Button::new(word).variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).disabled(blocked).on_press(move |s: &mut UiState| change_models(s, patch.clone())).build(k).press_scale(theme::motion::PRESS_SCALE).help(help).label(format!("{word} {name} models")).key(format!("loom-settings-models-group:{backend}:all"));
    let head = row().w_full().min_h(28.0).gap(8.0).center_y().child(text(name.to_owned()).font(k.ty.ui_medium).color(k.c.text_base)).child(theme::tech(k, format!("{} of {} shown", on.len(), items.len())).key(format!("loom-settings-models-group:{backend}:count"))).child(rune::spacer()).child(group_button);
    let mut card = col().w_full().px(14.0).pt(6.0).pb(8.0).gap(0.0).child(head);
    for (m, label) in items {
        let visible = !c.hidden_models.contains(&m);
        let (is_default, last) = (model_default_use(c, &m).is_some(), visible && provider_shown == 1);
        let note = if last { Some("Keep at least one model visible") } else { model_default_use(c, &m) };
        let id = m.clone();
        let toggle = Switch::new(visible).label(format!("Show {label} in the model pickers")).hide_label().disabled(visible && (last || is_default)).on_toggle(move |s: &mut UiState| {
            let one = vec![id.clone()];
            change_models(s, if visible { ConfigEdit::HideModels(one) } else { ConfigEdit::ShowModels(one) })
        }).build(k).key(format!("loom-settings-model-toggle:{m}"));
        let ink = if visible { k.c.text_base } else { k.c.text_muted };
        card = card.child(row().key(format!("loom-settings-model:{m}")).w_full().min_h(28.0).gap(10.0).center_y().child(text(label).font(k.ty.ui).color(ink).nowrap()).children(note.map(|n| theme::faint(k, n).key(format!("loom-settings-model-note:{m}")).nowrap())).child(rune::spacer()).child(toggle));
    }
    theme::lifted_card(k).key(format!("loom-settings-models-group:{backend}")).role("group").label(format!("{name} models")).child(card)
}

fn provider_group_rank(name: &str) -> u8 {
    match name { "Anthropic" => 0, "Google" => 1, "OpenAI" => 2, "xAI" => 3, _ => 10 }
}

fn model_sort_key(label: &str) -> (u8, String, std::cmp::Reverse<Vec<u32>>, String) {
    let lower = label.split('(').next().unwrap_or(label).trim().to_ascii_lowercase();
    let (mut family_words, mut version) = (Vec::new(), Vec::new());
    for tok in lower.split_whitespace() {
        let nums: Option<Vec<u32>> = tok.split('.').map(|p| p.parse::<u32>().ok()).collect();
        if let Some(ns) = nums.filter(|v| !v.is_empty()) { version.extend(ns); } else { family_words.push(tok); }
    }
    let family = family_words.join(" ");
    let rank = if family.contains("opus") || family.contains("neon") { 0 } else if family.contains("sonnet") || family.contains("pro") { 1 } else if family.contains("haiku") || family.contains("flash") { 2 } else if family.contains("fable") { 3 } else { 10 };
    (rank, if rank < 10 { String::new() } else { family }, std::cmp::Reverse(version), label.to_ascii_lowercase())
}

/// Hidden models picker (Agents tab).
fn models(s: &UiState, k: &Kit) -> El {
    let c = cfg(s);
    let pi_all: Vec<String> = s.pi().map(|p| p.models.clone()).unwrap_or_default();
    let hidden: Vec<String> = pi_all.iter().filter(|m| c.hidden_models.contains(*m)).cloned().collect();
    let pi_shown = pi_all.iter().filter(|m| !c.hidden_models.contains(*m)).count();
    let mut head = row().w_full().gap(12.0).items_end().child(col().grow(1.0).shrink().child(section(k, "Visible models", "Choose which models appear in model pickers.")));
    head = head.children(saved_mark(s, k, MODELS_KEY));
    if !hidden.is_empty() {
        let back = hidden.clone();
        head = head.child(
            Button::new("Show all models")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut UiState| change_models(s, ConfigEdit::ShowModels(back.clone())))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .help(format!("Show the {} hidden models again", hidden.len()))
                .key("loom-settings-models-show-all"),
        );
    }
    let mut list = col().key(MODELS_KEY).w_full().gap(10.0).child(head);
    if pi_all.is_empty() {
        let words = if s.startup.probed { "pi listed no models. Recheck under Advanced." } else { "Asking pi for its models…" };
        return list.child(theme::muted(k, words).key("loom-settings-models-empty"));
    }
    struct ModelGroup {
        key: String,
        name: String,
        items: Vec<(String, String)>,
    }
    let mut groups: Vec<ModelGroup> = Vec::new();
    for (m, label) in pi_all.iter().cloned().zip(loom_engine::model_labels("pi", &pi_all)) {
        let backend = m.split_once('/').map(|(b, _)| b.to_owned()).unwrap_or_default();
        let key = backend.replace(' ', "-");
        let name = super::model_deck::model_family("pi", &m);
        match groups.iter_mut().find(|g| g.key == key) {
            Some(g) => g.items.push((m, label)),
            None => groups.push(ModelGroup { key, name, items: vec![(m, label)] }),
        }
    }
    groups.sort_by(|a, b| (provider_group_rank(&a.name), &a.name).cmp(&(provider_group_rank(&b.name), &b.name)));
    for mut g in groups {
        g.items.sort_by_key(|a| model_sort_key(&a.1));
        list = list.child(model_group_card(k, &c, &g.key, &g.name, pi_shown, g.items));
    }
    list
}

pub fn running_words(running: usize, projects: usize) -> String {
    let now = if running == 0 { "None running now".to_owned() } else { format!("{} running now across {}", running, loom_core::words::plural(projects, "project")) };
    format!("App-wide ceiling: {HARD_MAX_PARALLEL} · {now}")
}

fn running_line(s: &UiState, k: &Kit) -> El {
    let (running, projects) = s.running_now();
    text(running_words(running, projects)).key("loom-settings-running").font(k.ty.caption()).color(k.c.text_muted).wrap().px(14.0)
}

fn escape_restores(f: LoomField) -> impl Fn(&mut UiState, &rune::KeyEvent, &mut Tx) -> bool + 'static {
    move |s: &mut UiState, ev: &rune::KeyEvent, _: &mut Tx| matches!(ev.key, rune::Key::Escape) && s.restore_loom_field(f)
}

fn area(edit: &TextEdit, f: LoomField, label: &str, rows: usize, on_edit: fn(&mut UiState) -> &mut TextEdit) -> TextArea {
    TextArea::new(edit)
        .label(label.to_owned())
        .width(None)
        .rows(rows)
        .on_edit(on_edit)
        .on_submit(move |s: &mut UiState, _: &mut Tx| s.commit_loom_field(f))
        .on_blur(move |s: &mut UiState, _: &mut Tx| s.commit_loom_field(f))
        .on_key(escape_restores(f))
}

fn titled(s: &UiState, k: &Kit, f: LoomField, heading: El) -> El {
    row().w_full().gap(8.0).items_end().child(heading.grow(1.0).shrink()).children(saved_mark(s, k, f.key()))
}

fn instructions_editor(s: &UiState, k: &Kit) -> El {
    let f = LoomField::Instructions;
    let count = s.app_instr_edit.text.chars().count();
    let over = count > INSTRUCTIONS_LIMIT;
    let counter = text(format!("{count} / {INSTRUCTIONS_LIMIT}")).key("loom-settings-instructions-count").font(k.ty.text_xsmall).color(if over { k.c.danger.icon } else { k.c.text_faint });
    col()
        .key("loom-settings-instructions")
        .w_full()
        .gap(8.0)
        .child(titled(s, k, f, section(k, "Global instructions", "Read by every project before its own instructions.")))
        .child(area(&s.app_instr_edit, f, "Global instructions", 5, |s| &mut s.app_instr_edit).placeholder("Write in plain English. Never push.").max_height(260.0).scroll_bar(true).invalid(over).build(k).key(f.key()))
        .child(row().w_full().gap(8.0).center_y().child(counter).children(over.then(|| text("Limit is 16,000 characters.").key("loom-settings-instructions-over").font(k.ty.text_xsmall).color(k.c.danger.icon))))
}

fn env_editor(s: &UiState, k: &Kit) -> El {
    let f = LoomField::Env;
    col()
        .key("loom-settings-env-section")
        .w_full()
        .gap(8.0)
        .child(titled(s, k, f, section(k, "Environment variables", "One KEY=VALUE per line for all projects (not for secrets).")))
        .child(theme::lifted_card(k).px(theme::CARD_PAD).py(10.0).child(area(&s.app_env_edit, f, "Environment variables", 4, |s| &mut s.app_env_edit).placeholder("TZ=UTC").build(k).key(f.key())))
}

/// The window picker, then what each model and each activity spent in it.
fn usage_breakdown(s: &UiState, k: &Kit) -> Option<El> {
    let selected = s.usage_window.min(usage::WINDOWS.len() - 1);
    let w = s.usage_windows.get(selected)?;
    let labels: Vec<&str> = usage::WINDOWS.iter().map(|(label, _)| *label).collect();
    let seg_k = theme::segmented_kit(k);
    let picker = SegmentedControl::new(&labels, Some(selected)).label("Usage time window").fit().on_pick(|s: &mut UiState, i, tx| { tx.instant(); s.usage_window = i; }).build(&seg_k).key("loom-settings-usage-window");
    let money = |t: &usage::Totals| t.cost_usd.map_or_else(|| "–".to_owned(), |c| format_usd(c, 2));
    let line = |key: String, name: String, t: &usage::Totals| {
        let cache = t.cache_hit_pct().map_or_else(String::new, |p| format!(" · {p}% from cache"));
        let detail = format!("{}{cache}", loom_core::words::plural(t.turns as usize, "turn"));
        row()
            .key(key)
            .w_full()
            .px(14.0)
            .py(4.0)
            .gap(12.0)
            .center_y()
            .child(text(name).font(k.ty.caption()).color(k.c.text_base).grow(1.0).shrink())
            .child(text(detail).font(k.ty.caption()).color(k.c.text_muted).nowrap())
            .child(text(money(t)).font(k.ty.caption().features(theme::ALLO_TABULAR_FEATURES)).color(k.c.text_base).nowrap())
    };
    let heading = |label: &str| row().w_full().px(14.0).pt(8.0).child(text(label.to_owned()).font(k.ty.caption()).color(k.c.text_faint));
    let mut out = col().w_full().pb(8.0).gap(2.0).child(row().w_full().px(14.0).gap(12.0).center_y().child(picker).child(col().grow(1.0)).child(text(money(&w.total)).font(k.ty.ui_medium).color(k.c.text_base).nowrap()));
    if w.total.turns == 0 {
        return Some(out.child(row().w_full().px(14.0).pt(8.0).child(text("No usage in this window.").font(k.ty.caption()).color(k.c.text_muted))));
    }
    out = out.child(heading("Model"));
    for (i, (name, t)) in w.models.iter().enumerate() {
        out = out.child(line(format!("loom-settings-usage-model:{i}"), name.clone(), t));
    }
    out = out.child(heading("Activity"));
    for (name, t) in &w.scopes {
        let label = match name.as_str() {
            "thread" => "Threads",
            "coordinator" => "Coordinator",
            "advisor" => "Advisor",
            other => other,
        };
        out = out.child(line(format!("loom-settings-usage-scope:{name}"), label.to_owned(), t));
    }
    Some(out)
}

/// Compact 1-line Usage summary across all active projects (inside Advanced).
fn usage_summary(s: &UiState, k: &Kit) -> El {
    let (detail, cost_str, cost_ink) = match &s.usage_all {
        None => ("Reading usage across projects…".to_owned(), "–".to_owned(), k.c.text_muted),
        Some((rows, total)) => {
            let cov = total.coverage();
            let unpriced_s = loom_core::words::number(total.unpriced_turns as usize);
            let (cs, ink) = match (cov, total.cost_usd) {
                (usage::Coverage::Priced, Some(c)) => (format_usd(c, 2), k.c.text_base),
                (usage::Coverage::Priced, None) => ("–".into(), k.c.text_base),
                (usage::Coverage::Partial, Some(c)) => (format!("{}+ · {unpriced_s} unpriced", format_usd(c, 2)), k.c.text_muted),
                (usage::Coverage::Partial, None) | (usage::Coverage::Unpriced, _) => (format!("– · {unpriced_s} unpriced"), k.c.text_muted),
            };
            let d = if total.turns == 0 {
                "No usage recorded yet.".to_owned()
            } else {
                format!("{} · {} tokens · {}", loom_core::words::plural(total.turns as usize, "turn"), theme::tokens(total.tokens()), loom_core::words::plural(rows.len(), "project"))
            };
            (d, cs, ink)
        }
    };
    theme::lifted_card(k).key("loom-settings-usage").child(
        row()
            .key("loom-settings-usage-row:total")
            .w_full()
            .px(14.0)
            .py(10.0)
            .gap(12.0)
            .center_y()
            .child(col().grow(1.0).shrink().gap(2.0).child(text("Usage across all projects").font(k.ty.ui_medium).color(k.c.text_base)).child(text(detail).font(k.ty.caption()).color(k.c.text_muted).wrap()))
            .child(text(cost_str).font(k.ty.body_medium.features(theme::ALLO_TABULAR_FEATURES)).color(cost_ink).nowrap()),
    )
    .children(usage_breakdown(s, k))
}

fn advanced_tools_card(s: &UiState, k: &Kit, c: &Config) -> El {
    let gh = match s.app_settings.as_ref().and_then(|a| a.gh.clone()) {
        Some(Ok(path)) => status_line(k, "loom-settings-gh", true, format!("gh · {}", path.display())),
        Some(Err(why)) => status_line(k, "loom-settings-gh", false, format!("gh · {why}")),
        None => status_line(k, "loom-settings-gh", false, "gh · not checked yet".to_owned()),
    };
    let pi_bin = path_control(k, "loom-settings-pi-bin", "pi", c.pi_bin.as_deref(), "Auto-detected from login shell", false, ConfigEdit::PiBin);
    let pi_card = theme::lifted_card(k).py(10.0).gap(6.0).child(row().w_full().px(theme::CARD_PAD).child(with_saved(s, k, "loom-settings-pi-bin", text("pi binary").font(k.ty.ui_medium).color(k.c.text_base)))).child(pi_bin);
    let detected_card = theme::lifted_card(k).key("loom-settings-detected-tools").py(10.0).gap(6.0).child(row().w_full().px(theme::CARD_PAD).child(text("Detected tools").font(k.ty.ui_medium).color(k.c.text_base))).child(row().w_full().px(theme::CARD_PAD).child(gh));
    col().w_full().gap(10.0).child(pi_card).child(detected_card)
}

fn advanced_timing_rows(s: &UiState, k: &Kit, layer: &mut Vec<El>, c: &Config) -> El {
    let coord = choice(s, k, layer, ("loom-settings-coordinator-timeout", "Coordinator turn timeout"), &[60, 120, 180, 300, 600], c.coordinator_timeout_secs, |v| secs_words(v, None), ConfigEdit::CoordinatorTimeoutSecs);
    let grace = choice(s, k, layer, ("loom-settings-stdin-grace", "Worker stdin grace"), &[60, 120, 300, 600], c.idle_grace_secs, |v| secs_words(v, None), ConfigEdit::IdleGraceSecs);
    let limit = choice(s, k, layer, ("loom-settings-limit-grace", "Limit reset grace"), &[0i64, 30, 60, 120, 300], c.limit_grace_secs, |v| secs_words(v.max(0) as u64, Some("None")), ConfigEdit::LimitGraceSecs);
    let batch = choice(s, k, layer, ("loom-settings-report-batch", "Report batching"), &[0, 30, 60, 90, 180, 300], c.report_batch_secs, |v| secs_words(v, Some("Off")), ConfigEdit::ReportBatchSecs);
    col()
        .w_full()
        .gap(10.0)
        .child(setting(k, "Coordinator turn timeout", "Stop coordinator turns past this duration.", coord))
        .child(setting(k, "Worker stdin grace", "Close quiet worker stdin after this long.", grace))
        .child(setting(k, "Limit reset grace", "Wait after limit reset before resuming.", limit))
        .child(setting(k, "Report batching", "Batch non-urgent thread reports up to this window.", batch))
}

/// Advanced: Keep awake, pi binary & tools, Env vars, Worktree location, compact 1-line Usage summary, Timing, Data location.
fn advanced(s: &UiState, k: &Kit, layer: &mut Vec<El>) -> El {
    let c = cfg(s);
    let awake_switch = switch(s, k, "loom-settings-keep-awake", "Keep the Mac awake", c.keep_awake, ConfigEdit::KeepAwake);
    let veridian_on = s.strand_palette.is_veridian();
    let veridian_switch = with_saved(
        s, k, "loom-settings-veridian-strand",
        Switch::new(veridian_on).label("Veridian active track".to_owned()).hide_label().on_toggle(move |s: &mut UiState| { s.set_veridian_strand(!veridian_on); s.mark_saved("loom-settings-veridian-strand"); }).build(k).key("loom-settings-veridian-strand"),
    );
    let root = s.app_settings.as_ref().map(|a| a.worktree_root.display().to_string()).unwrap_or_default();
    let worktrees = path_control(k, "loom-settings-worktree-root", "worktree folder", c.worktree_root.as_deref(), &format!("Default: {root}"), true, ConfigEdit::WorktreeRoot);
    let open = s.disclosures.loom_timing;
    let disclosure = Button::new(if open { "Hide timing" } else { "Show timing" })
        .variant(ButtonVariant::Ghost).control_size(ControlSize::Small).icon(if open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON })
        .on_press(move |s: &mut UiState| s.disclosures.loom_timing = !open).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-timing-toggle");
    let worktrees_card = theme::lifted_card(k).py(10.0).gap(6.0).child(row().w_full().px(theme::CARD_PAD).child(with_saved(s, k, "loom-settings-worktree-root", text("Worktree location").font(k.ty.ui_medium).color(k.c.text_base)))).child(worktrees);
    let mut out = col()
        .key("loom-settings-advanced")
        .w_full()
        .gap(10.0)
        .child(section(k, "System", ""))
        .child(setting(k, "Keep the Mac awake", "Hold caffeinate -i while threads run.", awake_switch))
        .child(setting(k, "Veridian active track", "Tint only the active 22 pt composer progress track green while working. Buttons, links, and chrome stay Loom Indigo.", veridian_switch))
        .child(cli_tools(s, k))
        .child(advanced_tools_card(s, k, &c))
        .child(env_editor(s, k))
        .child(section(k, "Worktrees", "Default folder for new code-thread checkouts."))
        .child(worktrees_card)
        .child(section(k, "Usage", ""))
        .child(usage_summary(s, k))
        .child(section(k, "Timing", "Timeouts and batching windows."))
        .child(row().child(disclosure));
    if open {
        out = out.child(advanced_timing_rows(s, k, layer, &c));
    }
    let budgets: [Option<u64>; 5] = [None, Some(50), Some(100), Some(500), Some(1000)];
    let now = c.max_budget_usd.map(|v| (v * 100.0).round() as u64);
    let budget = choice(s, k, layer, ("loom-settings-max-budget", "Max budget per call"), &budgets, now, |v| v.map_or_else(|| "Off".to_owned(), |c| format_usd(c as f64 / 100.0, 2)), |v| ConfigEdit::MaxBudgetUsd(v.map(|c| c as f64 / 100.0)));
    let home = s.app_settings.as_ref().map(|a| a.home.clone());
    let home_words = home.as_ref().map(|h| h.display().to_string()).unwrap_or_else(|| "Not known yet".to_owned());
    let reveal = home.map(|h| Button::new("Show in Finder").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(move |s: &mut UiState, tx: &mut Tx| { if tx.open_path(&h).is_err() { s.toast("Could not open the data folder."); } }).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-home-reveal"));
    let home_line = row().key("loom-settings-home").w_full().gap(8.0).center_y().px(14.0).child(trunc::middle(text(home_words.clone()).key("loom-settings-home-path").font(k.ty.caption()).color(k.c.text_muted), home_words).grow(1.0).shrink()).children(reveal);
    out.child(section(k, "Developer", "Testing caps and local Tip-of-Tree (ToT) builds for /Applications/Loom.app."))
        .child(setting(k, "Max budget per call", "Per-call --max-budget-usd cap for testing.", budget))
        .child(tot_build_card(s, k))
        .child(section(k, "Data location", "LOOM_HOME directory on this Mac."))
        .child(home_line)
}

fn tot_building_body(s: &UiState, k: &Kit) -> El {
    let elapsed = (s.clock - s.tot.started).max(0.0) as u64;
    let head = tot_card_header(k, &theme::REBUILD, k.c.text_accent, "Building local ToT", "Phase 1 · Staging", k.c.text_accent, "Loom stays running until staging finishes. Cancelling leaves /Applications/Loom.app untouched.");
    let prog = tot_progress_box(k, &s.tot.step, elapsed, s.tot.pct, k.c.text_accent);
    let log_open = s.tot.disclosures.log_open;
    let log_toggle = Button::new(if log_open { "Hide build log" } else { "Show build log" })
        .variant(ButtonVariant::Ghost).control_size(ControlSize::Small).icon(if log_open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON })
        .on_press(move |s: &mut UiState| s.tot.disclosures.log_open = !log_open).build(k).press_scale(theme::motion::PRESS_SCALE).ml(-theme::TRIGGER_PAD_X).key("loom-settings-tot-log-toggle");
    let cancel = Button::new("Cancel build").variant(ButtonVariant::Danger).control_size(ControlSize::Regular).on_press(crate::totbuild::cancel_running).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-tot-cancel");
    let actions = row().w_full().gap(8.0).center_y().child(log_toggle).child(rune::spacer()).child(cancel);
    let mut c = col().w_full().gap(10.0).child(head).child(prog);
    if log_open {
        let tail = if s.tot.log_lines.is_empty() {
            "Waiting for build output…".to_owned()
        } else {
            let start = s.tot.log_lines.len().saturating_sub(80);
            s.tot.log_lines[start..].join("\n")
        };
        c = c.child(tot_log_well(k, tail, k.c.text_muted, "loom-settings-tot-log-well"));
    }
    c.child(actions)
}

fn tot_busy_body(s: &UiState, k: &Kit) -> El {
    use crate::totbuild::TotPhase;
    let elapsed = (s.clock - s.tot.started).max(0.0) as u64;
    let (title, pill_text, pill_ink, desc, can_cancel) = match s.tot.phase {
        TotPhase::Reverting => (
            "Reverting to official release",
            if s.tot.sha256_verified { "SHA-256 verified" } else { "Phase 1 · Downloading" },
            if s.tot.sha256_verified { k.c.success.icon } else { k.c.text_accent },
            "Downloading latest official release DMG and verifying its SHA-256 checksum before swapping.",
            true,
        ),
        TotPhase::RestoringBackup => ("Restoring pre-swap backup", "Phase 1 · Staging", k.c.success.icon, "Staging $LOOM_HOME/backups/Loom.app.prev before restarting Loom.", true),
        TotPhase::Swapping | TotPhase::StandingBy | TotPhase::Building | TotPhase::StagedWaitingConfirm { .. } | TotPhase::Failed { .. } => {
            ("Swapping Loom.app", "Phase 2 · Restarting", k.c.text_accent, "Detached swapper is waiting for Loom to quit and will relaunch automatically.", false)
        }
    };
    let head = tot_card_header(k, &theme::REBUILD, pill_ink, title, pill_text, pill_ink, desc);
    let prog = tot_progress_box(k, &s.tot.step, elapsed, s.tot.pct, k.c.success.icon);
    let mut c = col().w_full().gap(10.0).child(head).child(prog);
    if can_cancel {
        let cancel_label = if s.tot.phase == TotPhase::Reverting { "Cancel revert" } else { "Cancel restore" };
        let cancel = Button::new(cancel_label).variant(ButtonVariant::Danger).control_size(ControlSize::Regular).on_press(crate::totbuild::cancel_running).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-tot-cancel");
        c = c.child(row().w_full().justify_end().child(cancel));
    }
    c
}

fn tot_standby_body(s: &UiState, k: &Kit) -> El {
    use loom_core::build_identity::BuildChannel;
    let is_tot = s.tot.identity.channel == BuildChannel::Tot;
    let (tile_icon, tile_ink, pill_ink, desc) = if is_tot {
        let branch = s.tot.identity.branch.as_deref().unwrap_or("local checkout");
        (&theme::BRANCH, k.c.warning.icon, k.c.warning.icon, format!("Built from {branch} · Base version {}.", s.tot.identity.version))
    } else {
        (&theme::CHECK, k.c.success.icon, k.c.success.icon, "Build release binaries from a local Loom checkout and atomically swap /Applications/Loom.app.".to_owned())
    };
    let head = tot_card_header(k, tile_icon, tile_ink, "Local ToT build", &s.tot.identity.pill_text(), pill_ink, &desc);
    let repo_block = tot_repo_block(s, k);
    let repo_valid = s.tot.repo_probe.as_ref().is_some_and(|r| r.valid);
    let dirty_count = s.tot.repo_probe.as_ref().map_or(0, |r| r.dirty_count);
    let dirty_banner = (repo_valid && dirty_count > 0).then(|| {
        let changes = loom_core::words::plural(dirty_count, "uncommitted change");
        theme::banner(k, k.c.warning.icon, format!("Working tree has {changes}. Building now will include your local edits in the ToT bundle."), None).key("loom-settings-tot-dirty-banner")
    });
    let footer = if is_tot { tot_running_footer(s, k, repo_valid) } else { tot_release_footer(k, repo_valid) };
    col().w_full().gap(10.0).child(head).child(repo_block).children(dirty_banner).child(footer)
}

/// Settings › Advanced › Developer › Local ToT build & swap + revert to latest release.
fn tot_build_card(s: &UiState, k: &Kit) -> El {
    use crate::totbuild::TotPhase;
    let phase_key = match &s.tot.phase {
        TotPhase::Building => "loom-settings-tot-body-building",
        TotPhase::Reverting => "loom-settings-tot-body-reverting",
        TotPhase::RestoringBackup => "loom-settings-tot-body-restoring",
        TotPhase::Swapping => "loom-settings-tot-body-swapping",
        TotPhase::Failed { .. } => "loom-settings-tot-body-failed",
        TotPhase::StandingBy | TotPhase::StagedWaitingConfirm { .. } => "loom-settings-tot-body-ready",
    };
    let mut card = col().key(phase_key).w_full().px(theme::CARD_PAD).py(12.0).gap(10.0);
    if let Some(res) = &s.tot.last_rollback {
        let mut msg = res.message.clone();
        if let Some(detail) = &res.detail {
            msg.push(' ');
            msg.push_str(detail);
        }
        let dismiss = Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(|s: &mut UiState| s.tot.last_rollback = None).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-tot-rollback-dismiss");
        card = card.child(theme::banner(k, k.c.warning.icon, msg, Some(dismiss)).key("loom-settings-tot-rollback-banner"));
    }
    let body = match &s.tot.phase {
        TotPhase::Building => tot_building_body(s, k),
        TotPhase::Reverting | TotPhase::RestoringBackup | TotPhase::Swapping => tot_busy_body(s, k),
        TotPhase::Failed { kind, excerpt, .. } => tot_failed_body(s, k, *kind, excerpt),
        TotPhase::StandingBy | TotPhase::StagedWaitingConfirm { .. } => tot_standby_body(s, k),
    };
    theme::lifted_card(k).key("loom-settings-tot-card").child(card.child(body))
}

fn tot_failed_body(s: &UiState, k: &Kit, kind: crate::totbuild::TotAction, excerpt: &str) -> El {
    use crate::totbuild::TotAction;
    let (title, retry_label, desc) = match kind {
        TotAction::BuildTot => ("Build failed", "Retry build", "./scripts/bundle.sh exited with an error. /Applications/Loom.app was not modified."),
        TotAction::RevertRelease => ("Revert failed", "Retry revert", "Official release download or verification failed. /Applications/Loom.app was not modified."),
        TotAction::RestoreBackup => ("Restore failed", "Retry restore", "Pre-swap backup could not be staged. /Applications/Loom.app was not modified."),
    };
    let untouched_pill = format!("Running {} untouched", s.tot.identity.version);
    let head = tot_card_header(k, &theme::WARN, k.c.danger.icon, title, &untouched_pill, k.c.success.icon, desc);
    let well = tot_log_well(k, excerpt.to_owned(), k.c.danger.icon, "loom-settings-tot-error-well");
    let copy_text = excerpt.to_owned();
    let copy_btn = Button::new("Copy error").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut UiState, tx: &mut Tx| { tx.copy(&copy_text); s.toast("Copied error excerpt."); }).build(k).press_scale(theme::motion::PRESS_SCALE).ml(-theme::TRIGGER_PAD_X).key("loom-settings-tot-copy-error");
    let open_term = (kind == TotAction::BuildTot && s.tot.repo_probe.is_some()).then(|| Button::new("Open repo in Terminal").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(crate::totbuild::open_repo_in_terminal).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-tot-open-terminal"));
    let dismiss_btn = Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(crate::totbuild::dismiss_failure).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-tot-dismiss-fail");
    let retry_btn = Button::new(retry_label).variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).on_press(crate::totbuild::retry_failed).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-tot-retry");
    let actions = row().w_full().gap(8.0).center_y().child(copy_btn).children(open_term).child(rune::spacer()).child(dismiss_btn).child(retry_btn);
    col().w_full().gap(10.0).child(head).child(well).child(actions)
}

fn tot_running_footer(s: &UiState, k: &Kit, repo_valid: bool) -> El {
    use crate::totbuild::TotAction;
    let backup_open = s.tot.disclosures.backup_open;
    let left = match &s.tot.backup {
        Some(b) => Button::new(if backup_open { "Hide pre-swap backup".to_owned() } else { format!("Pre-swap backup ({})", b.identity.version) })
            .variant(ButtonVariant::Ghost).control_size(ControlSize::Small).icon(if backup_open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON })
            .on_press(move |s: &mut UiState| s.tot.disclosures.backup_open = !backup_open).build(k).press_scale(theme::motion::PRESS_SCALE).ml(-theme::TRIGGER_PAD_X).key("loom-settings-tot-backup-toggle"),
        None => text("No local pre-swap backup stored.").font(k.ty.caption()).color(k.c.text_muted),
    };
    let revert_btn = Button::new("Revert to latest release…").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).on_press(|s: &mut UiState| crate::totbuild::request(s, TotAction::RevertRelease)).build(k).press_scale(theme::motion::PRESS_SCALE).help("Download the latest official release DMG, verify SHA-256, and atomically swap").key("loom-settings-tot-revert");
    let rebuild_btn = Button::new("Rebuild & Swap ToT…").variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).disabled(!repo_valid).on_press(|s: &mut UiState| crate::totbuild::request(s, TotAction::BuildTot)).build(k).press_scale(theme::motion::PRESS_SCALE).help(if repo_valid { "Build scripts/bundle.sh from the local checkout and swap /Applications/Loom.app" } else { "Choose a valid local Loom checkout first" }).key("loom-settings-tot-rebuild");
    let mut out = col().w_full().gap(10.0).child(row().w_full().gap(8.0).center_y().child(left).child(rune::spacer()).child(revert_btn).child(rebuild_btn));
    if backup_open && let Some(b) = &s.tot.backup {
        let size_part = b.size_bytes.map(|n| format!(" · {}", crate::totbuild::format_bytes_short(n))).unwrap_or_default();
        let meta = format!("Loom {} ({}) · backups/Loom.app.prev{size_part}", b.identity.version, b.identity.channel.label());
        let meta_full = format!("Loom {} ({}) · {}{size_part}", b.identity.version, b.identity.channel.label(), b.path.display());
        let restore_btn = Button::new("Restore backup…").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(|s: &mut UiState| crate::totbuild::request(s, TotAction::RestoreBackup)).build(k).press_scale(theme::motion::PRESS_SCALE).key("loom-settings-tot-backup-restore");
        out = out.child(rune::hairline(k.c.border_weak).w_full()).child(
            row().key("loom-settings-tot-backup-row").w_full().gap(10.0).center_y()
                .child(col().grow(1.0).shrink().gap(2.0).child(text("Instant offline backup").font(k.ty.ui_medium).color(k.c.text_base)).child(trunc::middle(text(meta).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted), meta_full)))
                .child(restore_btn),
        );
    }
    out
}

fn tot_release_footer(k: &Kit, repo_valid: bool) -> El {
    let build_btn = Button::new("Build & Swap to ToT…").variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).disabled(!repo_valid).on_press(|s: &mut UiState| crate::totbuild::request(s, crate::totbuild::TotAction::BuildTot)).build(k).press_scale(theme::motion::PRESS_SCALE).help(if repo_valid { "Build scripts/bundle.sh from the local checkout and swap /Applications/Loom.app" } else { "Choose a valid local Loom checkout first" }).key("loom-settings-tot-build");
    row().w_full().gap(10.0).center_y().child(text("Pre-swap backup kept automatically for rollback.").font(k.ty.caption()).color(k.c.text_muted).wrap().grow(1.0).shrink()).child(build_btn)
}

fn tot_card_header(
    k: &Kit,
    icon: &'static rune::Icon,
    tile_ink: rune::Color,
    title: &str,
    pill_label: &str,
    pill_ink: rune::Color,
    desc: &str,
) -> El {
    let title_row = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text(title.to_owned()).font(k.ty.ui_medium).color(k.c.text_base))
        .child(theme::pill(k, pill_label, pill_ink).key("loom-settings-tot-channel-pill"));
    row()
        .w_full()
        .gap(12.0)
        .items_start()
        .child(theme::state_tile(k, icon, tile_ink))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(2.0)
                .child(title_row)
                .child(text(desc.to_owned()).font(k.ty.caption()).color(k.c.text_muted).wrap()),
        )
}

fn tot_repo_meta(k: &Kit, p: &crate::totbuild::RepoProbe) -> El {
    if let Some(err) = &p.error {
        return text(err.clone()).key("loom-settings-tot-repo-error").font(k.ty.caption()).color(k.c.danger.icon).wrap();
    }
    let mut meta = row().key("loom-settings-tot-repo-meta").w_full().gap(8.0).center_y();
    if let Some(branch) = &p.branch {
        meta = meta.child(text(branch.clone()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted));
    }
    if let Some(sha) = &p.sha {
        meta = meta.child(text("·").font(k.ty.caption()).color(k.c.text_faint)).child(text(sha.clone()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted));
    }
    if let Some((ahead, tag)) = &p.ahead_of_tag {
        meta = meta.child(text("·").font(k.ty.caption()).color(k.c.text_faint)).child(text(format!("{} ahead of {tag}", loom_core::words::plural(*ahead, "commit"))).font(k.ty.caption()).color(k.c.text_muted));
    }
    let status_pill = if p.dirty_count > 0 {
        theme::pill(k, loom_core::words::plural(p.dirty_count, "uncommitted change"), k.c.warning.icon)
    } else {
        theme::pill(k, "clean", k.c.success.icon)
    };
    meta.child(status_pill)
}

fn tot_repo_block(s: &UiState, k: &Kit) -> El {
    let c = cfg(s);
    let configured = c.tot_repo_path.is_some();
    let probe = s.tot.repo_probe.as_ref();
    let path_words = probe
        .map(|p| p.path.display().to_string())
        .or_else(|| c.tot_repo_path.clone())
        .unwrap_or_else(|| "Auto-detected (~/Developer/loom or open Loom project)".to_owned());
    let path_ink = if probe.is_some() || configured { k.c.text_base } else { k.c.text_muted };
    let choose = Button::new("Choose Folder…")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press(|_: &mut UiState, tx: &mut Tx| {
            tx.open_folder(FileDialogOptions { title: "Choose local Loom checkout".into(), ..Default::default() }, |s: &mut UiState, r, _| {
                if let Ok(Some(p)) = r {
                    let path_str = p.to_string_lossy().into_owned();
                    if let Some(a) = s.app_settings.as_mut() { a.cfg.tot_repo_path = Some(path_str.clone()); }
                    apply(s, "loom-settings-tot-repo", ConfigEdit::TotRepoPath(Some(path_str)));
                    crate::totbuild::refresh_async(s);
                }
            });
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("loom-settings-tot-repo-choose");
    let clear = configured.then(|| {
        Button::new("Clear")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut UiState| {
                if let Some(a) = s.app_settings.as_mut() { a.cfg.tot_repo_path = None; }
                apply(s, "loom-settings-tot-repo", ConfigEdit::TotRepoPath(None));
                crate::totbuild::refresh_async(s);
            })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key("loom-settings-tot-repo-clear")
    });
    let path_row = row()
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .fill(theme::log_well(k))
        .border(1.0, k.c.border_weak)
        .child(trunc::middle(text(path_words.clone()).key("loom-settings-tot-repo-path").font(theme::mono(k.ty.text_xsmall)).color(path_ink), path_words).grow(1.0).shrink())
        .children(saved_mark(s, k, "loom-settings-tot-repo"))
        .child(choose)
        .children(clear);
    let mut out = col().w_full().gap(6.0).child(path_row);
    if let Some(p) = probe {
        out = out.child(tot_repo_meta(k, p));
    }
    out
}

fn tot_progress_box(k: &Kit, step: &str, elapsed_secs: u64, pct: u8, fill_ink: rune::Color) -> El {
    let ratio = (pct.min(100) as f32) / 100.0;
    let track = k.c.layer_02;
    let bar = rune::canvas_with(move |size, _| {
        let mut shape = rune::Shape::with_capacity(2);
        if size[0] <= 0.0 || size[1] <= 0.0 {
            return shape;
        }
        let r = size[1] / 2.0;
        shape = shape.rounded_rect([0.0, 0.0, size[0], size[1]], r, track);
        let fill_w = (size[0] * ratio).clamp(0.0, size[0]);
        if fill_w > 0.0 {
            let fr = r.min(fill_w / 2.0);
            shape = shape.rounded_rect([0.0, 0.0, fill_w, size[1]], fr, fill_ink);
        }
        shape
    })
    .key("loom-settings-tot-progress-bar")
    .w_full()
    .h(6.0)
    .inert()
    .a11y_hidden();

    let head = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(text(step.to_owned()).key("loom-settings-tot-progress-step").font(k.ty.caption()).color(k.c.text_base).wrap().grow(1.0).shrink())
        .child(text(format!("{elapsed_secs}s")).key("loom-settings-tot-progress-elapsed").font(theme::mono(k.ty.text_xsmall).features("'tnum' 1")).color(k.c.text_muted).nowrap());

    col()
        .key("loom-settings-tot-progress")
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .radius(k.radius.md)
        .fill(theme::log_well(k))
        .border(1.0, k.c.border_weak)
        .child(head)
        .child(bar)
}

fn tot_log_well(k: &Kit, content: String, ink: rune::Color, key: &'static str) -> El {
    let inner = col()
        .w_full()
        .max_h(160.0)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(theme::SCROLL_FADE)
        .px(12.0)
        .py(10.0)
        .child(text(content).key(format!("{key}-text")).font(theme::mono(k.ty.text_xsmall)).color(ink).wrap_anywhere());
    col()
        .key(key)
        .w_full()
        .radius(k.radius.md)
        .fill(theme::log_well(k))
        .border(1.0, k.c.border_weak)
        .child(k.scroll_bar(inner))
}

#[cfg(test)]
mod tests {
    use super::model_sort_key;

    #[test]
    fn visible_models_sort_by_family_and_version_descending() {
        let mut labels = vec![
            "Claude Sonnet 4.5",
            "Claude Haiku 4.5",
            "Claude Opus 4.5",
            "Claude Opus 5.5",
            "Claude Sonnet 5.5",
        ];
        labels.sort_by_key(|l| model_sort_key(l));
        assert_eq!(labels, [
            "Claude Opus 5.5",
            "Claude Opus 4.5",
            "Claude Sonnet 5.5",
            "Claude Sonnet 4.5",
            "Claude Haiku 4.5",
        ]);
    }
}
