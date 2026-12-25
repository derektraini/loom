//! The Scheduled tab inside Overview (`Plan | Files | Scheduled`): local-only per-project
//! recurring jobs, sleep-safe status, and progressive-disclosure guardrails.

use crate::state::{ProjectView, ScheduleFormMode, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use loom_core::model::DisplayState;
use loom_core::schedule::{
    CatchUpPolicy, QuietHours, ScheduleGuardrails, ScheduleOp, ScheduleOutcome,
    SchedulePauseReason, SchedulePreset, ScheduleScope, ScheduledJob, ScheduledJobDraft,
};
use rune::{El, ScrollSpec, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SegmentedControl, TextArea, TextInput};

const RUN_CAP_CHOICES: [f64; 4] = [0.50, 1.50, 3.00, 5.00];
const MONTH_CAP_CHOICES: [f64; 4] = [5.00, 15.00, 30.00, 50.00];
const FAILURE_CHOICES: [u8; 3] = [2, 3, 5];

/// The Scheduled tab body rendered inside Overview's fixed 640×560 sheet (0 px CLS).
pub fn tab(s: &UiState, k: &Kit, v: &ProjectView, slug: &str) -> El {
    let sched = &v.schedules;
    let head = header_bar(s, k, sched);
    let mut stack = col()
        .key("sched-scroll-body")
        .w_full()
        .px(super::overview::SHEET_PAD)
        .pb(super::overview::SHEET_PAD)
        .gap(10.0);

    if s.schedule_form.mode == ScheduleFormMode::Editing {
        stack = stack.child(job_editor_card(s, k, slug));
    }
    if s.schedule_form.mode == ScheduleFormMode::Guardrails {
        stack = stack.child(guardrails_card(k, slug, &sched.guardrails));
    }
    if sched.jobs.is_empty() {
        stack = stack.child(empty_card(k));
    } else {
        let mut list = col().key("sched-list").w_full().gap(8.0).role("list").label("Scheduled jobs");
        for job in &sched.jobs {
            list = list.child(job_row(k, slug, job));
        }
        stack = stack.child(list);
    }

    let scroll = k.scroll_bar(
        col()
            .key("sched-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(theme::SCROLL_FADE)
            .child(stack),
    );

    col()
        .key("sched-tab")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(10.0)
        .child(head)
        .child(scroll)
}

fn header_bar(s: &UiState, k: &Kit, sched: &loom_core::schedule::ProjectSchedules) -> El {
    let budget_line = format!("${:.2} / ${:.2} this month · max 1 slot", sched.month_spend_usd, sched.guardrails.monthly_cap_usd);
    let guards_open = s.schedule_form.mode == ScheduleFormMode::Guardrails;
    let guards_btn = Button::new(if guards_open { "Hide guardrails" } else { "Guardrails" })
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Configure per-run cap, monthly cap, failure breaker, and quiet hours")
        .on_press(|s: &mut UiState| {
            s.schedule_form.mode = if s.schedule_form.mode == ScheduleFormMode::Guardrails {
                ScheduleFormMode::Closed
            } else {
                ScheduleFormMode::Guardrails
            };
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("sched-guardrails-toggle");

    let new_open = s.schedule_form.mode == ScheduleFormMode::Editing;
    let new_btn = Button::new(if new_open { "Close form" } else { "New schedule" })
        .variant(if new_open { ButtonVariant::Ghost } else { ButtonVariant::Contrast })
        .control_size(ControlSize::Regular)
        .help("Add a local recurring schedule for this project")
        .on_press(|s: &mut UiState| {
            if s.schedule_form.mode == ScheduleFormMode::Editing {
                s.schedule_form.mode = ScheduleFormMode::Closed;
            } else {
                s.schedule_form.reset_new();
                s.schedule_form.mode = ScheduleFormMode::Editing;
            }
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("sched-new-btn");

    row()
        .key("sched-head")
        .w_full()
        .px(super::overview::SHEET_PAD)
        .gap(8.0)
        .center_y()
        .child(trunc::end(theme::tech(k, budget_line.clone()).key("sched-budget"), budget_line).grow(1.0).shrink().min_w(0.0))
        .child(guards_btn)
        .child(new_btn)
}

fn empty_card(k: &Kit) -> El {
    theme::lifted_card(k)
        .key("sched-empty")
        .w_full()
        .padding(14.0)
        .gap(6.0)
        .child(text("No scheduled jobs yet").font(k.ty.ui_medium).color(k.c.text_base))
        .child(
            text("Schedules run inside Loom while open, pause cleanly on Mac sleep, and fold clean runs into Coordinator's away digest without adding Needs you cards.")
                .font(k.ty.caption())
                .color(k.c.text_muted)
                .wrap()
                .w_full(),
        )
}

fn editor_actions(s: &UiState, k: &Kit, slug: &str) -> El {
    let can_save = !s.schedule_form.name.text.trim().is_empty() && !s.schedule_form.prompt.text.trim().is_empty();
    let sl = slug.to_owned();
    let save_btn = Button::new("Save schedule")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Regular)
        .disabled(!can_save)
        .on_press(move |s: &mut UiState| {
            let catalog = SchedulePreset::catalog();
            let preset = catalog.get(s.schedule_form.preset_idx).map(|(_, p)| p.clone()).unwrap_or_default();
            let scope = if s.schedule_form.worktree { ScheduleScope::Worktree { repo: None } } else { ScheduleScope::Research };
            let draft = ScheduledJobDraft {
                id: s.schedule_form.editing_id.clone(),
                name: s.schedule_form.name.text.clone(),
                prompt: s.schedule_form.prompt.text.clone(),
                preset,
                scope,
                catch_up: CatchUpPolicy::Coalesce,
            };
            s.send(Command::Schedule { slug: sl.clone(), op: ScheduleOp::Upsert(draft) });
            s.schedule_form.mode = ScheduleFormMode::Closed;
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("sched-form-save");

    let cancel_btn = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .on_press(|s: &mut UiState| s.schedule_form.mode = ScheduleFormMode::Closed)
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("sched-form-cancel");

    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(theme::faint(k, "Defaults to read-only Research; worktrees never auto-merge."))
        .child(spacer())
        .child(cancel_btn)
        .child(save_btn)
}

fn job_editor_card(s: &UiState, k: &Kit, slug: &str) -> El {
    let presets = SchedulePreset::catalog();
    let preset_labels: Vec<String> = presets.iter().map(|(l, _)| (*l).to_owned()).collect();
    let chosen_preset = s.schedule_form.preset_idx.min(presets.len().saturating_sub(1));
    let seg_k = theme::segmented_kit(k);

    let name_in = TextInput::new(&s.schedule_form.name)
        .label("Schedule name")
        .placeholder("Nightly dependency audit")
        .width(None)
        .on_edit(|s: &mut UiState| &mut s.schedule_form.name)
        .build(k)
        .key("sched-form-name");

    let prompt_in = TextArea::new(&s.schedule_form.prompt)
        .label("Prompt")
        .placeholder("Check for outdated crates or failing tests and summarize anything actionable.")
        .width(None)
        .auto_grow(2, 4)
        .on_edit(|s: &mut UiState| &mut s.schedule_form.prompt)
        .build(k)
        .key("sched-form-prompt");

    let preset_row_0 = SegmentedControl::new(&preset_labels[..3], (chosen_preset < 3).then_some(chosen_preset))
        .label("Daily cadence presets")
        .fit()
        .scrolls(false)
        .on_pick(|s: &mut UiState, i, _| s.schedule_form.preset_idx = i)
        .build(&seg_k)
        .key("sched-form-preset-0");

    let preset_row_1 = SegmentedControl::new(&preset_labels[3..], (chosen_preset >= 3).then(|| chosen_preset - 3))
        .label("Weekly and hourly cadence presets")
        .fit()
        .scrolls(false)
        .on_pick(|s: &mut UiState, i, _| s.schedule_form.preset_idx = i + 3)
        .build(&seg_k)
        .key("sched-form-preset-1");

    let scope_seg = SegmentedControl::new(&["Research", "Worktree PR"], Some(usize::from(s.schedule_form.worktree)))
        .label("Execution scope")
        .fit()
        .scrolls(false)
        .on_pick(|s: &mut UiState, i, _| s.schedule_form.worktree = i == 1)
        .build(&seg_k)
        .key("sched-form-scope");

    let heading = if s.schedule_form.editing_id.is_some() { "Edit schedule" } else { "New recurring schedule" };
    theme::lifted_card(k)
        .key("sched-form")
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .child(text(heading).font(k.ty.ui_medium).color(k.c.text_base))
        .child(name_in)
        .child(prompt_in)
        .child(row().w_full().gap(6.0).flex_wrap().center_y().child(preset_row_0))
        .child(row().w_full().gap(8.0).flex_wrap().center_y().child(preset_row_1).child(scope_seg))
        .child(editor_actions(s, k, slug))
}

fn guardrail_seg(
    k: &Kit,
    slug: &str,
    g: &ScheduleGuardrails,
    meta: (&str, &str, &'static str),
    labels: &[String],
    selected: Option<usize>,
    apply: fn(&mut ScheduleGuardrails, usize),
) -> El {
    let seg_k = theme::segmented_kit(k);
    let (title, a11y, key) = meta;
    let sl = slug.to_owned();
    let base = g.clone();
    let ctrl = SegmentedControl::new(labels, selected)
        .label(a11y)
        .fit()
        .scrolls(false)
        .on_pick(move |s: &mut UiState, i, _| {
            let mut next = base.clone();
            apply(&mut next, i);
            s.send(Command::Schedule { slug: sl.clone(), op: ScheduleOp::UpdateGuardrails(next) });
        })
        .build(&seg_k)
        .key(key);
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text(title).font(k.ty.caption()).color(k.c.text_muted))
        .child(spacer())
        .child(ctrl)
}

fn guardrails_card(k: &Kit, slug: &str, g: &ScheduleGuardrails) -> El {
    let run_labels: Vec<String> = RUN_CAP_CHOICES.iter().map(|v| format!("${v:.2}")).collect();
    let run_idx = RUN_CAP_CHOICES.iter().position(|v| (*v - g.per_run_cap_usd).abs() < 0.01);
    let mo_labels: Vec<String> = MONTH_CAP_CHOICES.iter().map(|v| format!("${v:.0}")).collect();
    let mo_idx = MONTH_CAP_CHOICES.iter().position(|v| (*v - g.monthly_cap_usd).abs() < 0.05);
    let fail_labels: Vec<String> = FAILURE_CHOICES.iter().map(|v| format!("{v}×")).collect();
    let fail_idx = FAILURE_CHOICES.iter().position(|v| *v == g.max_consecutive_failures);
    let quiet_labels = vec!["10 PM – 8 AM".to_owned(), "Always quiet".to_owned(), "Off".to_owned()];
    let quiet_idx = match g.quiet_hours {
        QuietHours::Window { .. } => Some(0),
        QuietHours::AlwaysQuiet => Some(1),
        QuietHours::Off => Some(2),
    };

    theme::lifted_card(k)
        .key("sched-guardrails")
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .child(text("Project schedule guardrails").font(k.ty.ui_medium).color(k.c.text_base))
        .child(guardrail_seg(k, slug, g, ("Per-run cap", "Per-run spend cap", "sched-guard-run"), &run_labels, run_idx, |n, i| {
            if let Some(&v) = RUN_CAP_CHOICES.get(i) { n.per_run_cap_usd = v; }
        }))
        .child(guardrail_seg(k, slug, g, ("Monthly cap", "Monthly spend cap", "sched-guard-month"), &mo_labels, mo_idx, |n, i| {
            if let Some(&v) = MONTH_CAP_CHOICES.get(i) { n.monthly_cap_usd = v; }
        }))
        .child(guardrail_seg(k, slug, g, ("Auto-pause after", "Failure breaker", "sched-guard-fail"), &fail_labels, fail_idx, |n, i| {
            if let Some(&v) = FAILURE_CHOICES.get(i) { n.max_consecutive_failures = v; }
        }))
        .child(guardrail_seg(k, slug, g, ("Quiet hours", "Quiet notification hours", "sched-guard-quiet"), &quiet_labels, quiet_idx, |n, i| {
            n.quiet_hours = match i {
                0 => QuietHours::Window { start_hour: 22, end_hour: 8 },
                1 => QuietHours::AlwaysQuiet,
                _ => QuietHours::Off,
            };
        }))
}

fn job_tile(k: &Kit, job: &ScheduledJob) -> El {
    let (icon, ink) = if job.active_tid.is_some() {
        (&theme::CLOCK, theme::state_color(k, DisplayState::Working))
    } else if job.paused {
        match &job.pause_reason {
            Some(SchedulePauseReason::FailureBreaker { .. }) => (&theme::WARN, theme::state_color(k, DisplayState::Failed)),
            Some(SchedulePauseReason::MonthlyBudget { .. } | SchedulePauseReason::RunBudget { .. }) => (&theme::WARN, theme::state_color(k, DisplayState::WaitingOnYou)),
            Some(SchedulePauseReason::User) | None => (&theme::PAUSE, k.c.text_muted),
        }
    } else {
        match &job.last_outcome {
            Some(ScheduleOutcome::Clean { .. }) => (&theme::CHECK, theme::state_color(k, DisplayState::ReadyForReview)),
            Some(ScheduleOutcome::Finding { .. } | ScheduleOutcome::BudgetParked { .. }) => (&theme::WARN, theme::state_color(k, DisplayState::WaitingOnYou)),
            Some(ScheduleOutcome::Failed { .. }) => (&theme::WARN, theme::state_color(k, DisplayState::Failed)),
            None => (&theme::CLOCK, k.c.text_muted),
        }
    };
    theme::state_tile(k, icon, ink)
}

fn job_meta_line(job: &ScheduledJob) -> String {
    let cadence = job.preset.label();
    if job.active_tid.is_some() {
        return format!("{cadence} · Working");
    }
    if job.paused {
        let why = job.pause_reason.as_ref().map_or_else(|| "Paused".to_owned(), SchedulePauseReason::summary);
        return format!("{cadence} · {why}");
    }
    match &job.last_outcome {
        Some(out) => format!("{cadence} · {}", out.short_line()),
        None => format!("{cadence} · Next {}", loom_core::clock::format_local(job.next_run_at)),
    }
}

fn job_actions(k: &Kit, slug: &str, job: &ScheduledJob) -> El {
    let (sl_run, id_run) = (slug.to_owned(), job.id.clone());
    let run_btn = Button::new("Run now")
        .variant(theme::SECONDARY_BUTTON)
        .control_size(ControlSize::Regular)
        .disabled(job.active_tid.is_some())
        .help("Run this scheduled job now (overrides monthly cap for this single run)")
        .on_press(move |s: &mut UiState| s.send(Command::Schedule { slug: sl_run.clone(), op: ScheduleOp::RunNow { job_id: id_run.clone() } }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("sched-run:{}", job.id));

    let (sl_tog, id_tog, next_paused) = (slug.to_owned(), job.id.clone(), !job.paused);
    let tog_btn = Button::new(if job.paused { "Resume" } else { "Pause" })
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help(if job.paused { "Resume recurring triggers and clear failure counter" } else { "Pause recurring triggers for this job" })
        .on_press(move |s: &mut UiState| s.send(Command::Schedule { slug: sl_tog.clone(), op: ScheduleOp::SetPaused { job_id: id_tog.clone(), paused: next_paused } }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("sched-toggle:{}", job.id));

    let job_edit = job.clone();
    let edit_btn = theme::icon_button(k, &theme::EDIT, "Edit schedule")
        .row()
        .help("Edit schedule name, prompt, cadence, or scope")
        .on_press(move |s: &mut UiState| s.schedule_form.load_job(&job_edit))
        .build()
        .key(format!("sched-edit:{}", job.id));

    let (sl_del, id_del) = (slug.to_owned(), job.id.clone());
    let del_btn = theme::icon_button(k, &theme::TRASH, "Delete schedule")
        .row()
        .help("Delete this recurring schedule")
        .on_press(move |s: &mut UiState| s.send(Command::Schedule { slug: sl_del.clone(), op: ScheduleOp::Delete { job_id: id_del.clone() } }))
        .build()
        .key(format!("sched-del:{}", job.id));

    row().gap(4.0).center_y().child(run_btn).child(tog_btn).child(edit_btn).child(del_btn)
}

fn job_row(k: &Kit, slug: &str, job: &ScheduledJob) -> El {
    let meta = job_meta_line(job);
    let title_row = row()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .center_y()
        .child(trunc::end(text(job.name.clone()).font(k.ty.ui_medium).color(k.c.text_base), job.name.clone()).shrink().min_w(0.0))
        .child(theme::pill(k, job.scope.label(), k.c.text_muted));

    theme::lifted_card(k)
        .key(format!("sched-job:{}", job.id))
        .w_full()
        .px(12.0)
        .py(10.0)
        .role("listitem")
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(10.0)
                .center_y()
                .child(job_tile(k, job))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(title_row)
                        .child(trunc::end(theme::tech(k, meta.clone()), meta).w_full().min_w(0.0)),
                )
                .child(job_actions(k, slug, job)),
        )
}
