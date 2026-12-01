//! The Scheduled tab: local schedules that fire while Loom is open, and while it is closed when
//! background runs are on (a launchd agent; see `loom_core::background`).

use crate::state::{ProjectView, UiState};
use crate::theme;
use crate::trunc;
use loom_core::hub::Command;
use loom_core::schedule::format_local;
use rune::{El, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Field, Kit, Switch, TextArea, TextInput};

pub fn tab(s: &UiState, k: &Kit, v: &ProjectView) -> El {
    let slug = s.current.clone().unwrap_or_default();
    let bg = s.background_schedules;
    let bg_switch = Switch::new(bg).label("Run while Loom is closed").hide_label().on_toggle(move |s: &mut UiState| s.send(Command::SetBackground(!bg))).build(k).key("sched-background");
    let head = row().w_full().px(12.0).pb(8.0).gap(8.0).center_y().child(bg_switch).child(theme::faint(k, if bg { "Also runs while Loom is closed" } else { "Runs only while Loom is open" })).child(spacer()).child(
        Button::new(if s.sched_form { "Cancel" } else { "New schedule" }).variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(|s: &mut UiState| s.sched_form = !s.sched_form).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key("sched-new"),
    );
    let mut list = col().key("sched-list").w_full().px(12.0).pb(16.0).gap(8.0);
    if s.sched_form {
        let sl = slug.clone();
        let valid = !s.sched_title.text.trim().is_empty() && !s.sched_prompt.text.trim().is_empty() && loom_core::schedule::Cron::parse(&s.sched_cron.text).is_ok();
        list = list.child(
            theme::card(k).key("sched-form").child(
                col()
                    .w_full()
                    .padding(12.0)
                    .gap(10.0)
                    .child(Field::new().label("Title").control(TextInput::new(&s.sched_title).label("Schedule title").placeholder("Weekly dependency report").width(None).on_edit(|s: &mut UiState| &mut s.sched_title).build(k).key("sched-title")).build(k))
                    .child(Field::new().label("Prompt").control(TextArea::new(&s.sched_prompt).label("Schedule prompt").placeholder("What should be done each time").width(None).rows(3).on_edit(|s: &mut UiState| &mut s.sched_prompt).build(k).key("sched-prompt")).build(k))
                    .child(Field::new().label("When (cron: minute hour day month weekday)").control(TextInput::new(&s.sched_cron).label("Cron expression").width(None).invalid(loom_core::schedule::Cron::parse(&s.sched_cron.text).is_err()).on_edit(|s: &mut UiState| &mut s.sched_cron).build(k).key("sched-cron")).build(k))
                    .child(row().w_full().justify_end().child(
                        Button::new("Add schedule")
                            .variant(ButtonVariant::Contrast)
                            .control_size(ControlSize::Small)
                            .disabled(!valid)
                            .on_press(move |s: &mut UiState| {
                                s.send(Command::AddSchedule { slug: sl.clone(), title: s.sched_title.text.clone(), prompt: s.sched_prompt.text.clone(), cron: s.sched_cron.text.clone() });
                                s.sched_title.clear();
                                s.sched_prompt.clear();
                                s.sched_form = false;
                            })
                            .build(k).press_scale(crate::theme::motion::PRESS_SCALE)
                            .key("sched-add"),
                    )),
            ),
        );
    }
    if v.schedules.is_empty() && !s.sched_form {
        return col().key("scheduled").w_full().grow(1.0).min_h(0.0).child(head).child(col().key("sched-empty").w_full().grow(1.0).center().padding(24.0).gap(6.0).child(crate::dither::loom_illustration(96.0, 60.0, k.c.text_faint)).child(text("Nothing scheduled").font(k.ty.ui_medium).color(k.c.text_base)).child(
            text("A schedule sends its prompt to the coordinator at the set time, which routes it like any request. Ask in the conversation (\"every Monday at 9, report outdated dependencies\") or add one here.").font(k.ty.small).color(k.c.text_muted).wrap().align(rune::Align::Center),
        ));
    }
    for sc in &v.schedules {
        let (a, b, c) = (slug.clone(), slug.clone(), slug.clone());
        let (ia, ib, ic) = (sc.id.clone(), sc.id.clone(), sc.id.clone());
        let next = match (sc.enabled, sc.next_run) {
            (false, _) => "Off".to_owned(),
            (true, Some(t)) => format!("Next {}", format_local(t)),
            (true, None) => "No upcoming run".to_owned(),
        };
        let last = sc.last_run.map(|t| format!(" · last {}", format_local(t))).unwrap_or_default();
        list = list.child(
            theme::card(k)
                .key(format!("sched:{}", sc.id))
                .child(
                    row()
                        .w_full()
                        .px(12.0)
                        .pt(10.0)
                        .gap(8.0)
                        .center_y()
                        .child(rune::icon(&theme::CLOCK, 16.0).color(k.c.icon_muted))
                        .child(text(sc.title.clone()).font(k.ty.ui).color(k.c.text_base).wrap().grow(1.0).shrink())
                        .child(Switch::new(sc.enabled).label("Enabled").hide_label().on_toggle(move |s: &mut UiState| s.send(Command::ToggleSchedule { slug: b.clone(), id: ib.clone() })).build(k).key(format!("sched-toggle:{}", sc.id))),
                )
                .child(
                    row()
                        .w_full()
                        .pl(36.0)
                        .pr(8.0)
                        .pb(6.0)
                        .gap(4.0)
                        .center_y()
                        .child({
                            let said = format!("{} · {next}{last}", sc.cron);
                            trunc::end(theme::faint(k, said.clone()), said).grow(1.0).shrink()
                        })
                        .child(Button::new("Run now").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut UiState| s.send(Command::RunSchedule { slug: a.clone(), id: ia.clone() })).build(k).press_scale(crate::theme::motion::PRESS_SCALE).key(format!("sched-run:{}", sc.id)))
                        .child(theme::icon_button(k, &theme::TRASH, "Delete schedule").small().on_press_tx(move |s: &mut UiState, _: &mut Tx| s.send(Command::DeleteSchedule { slug: c.clone(), id: ic.clone() })).build().key(format!("sched-delete:{}", sc.id))),
                ),
        );
    }
    col().key("scheduled").w_full().grow(1.0).min_h(0.0).child(head).child(k.scroll_bar(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(list)))
}
