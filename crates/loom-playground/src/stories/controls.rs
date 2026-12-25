//! Tier 1 lab: `Components/Controls` — Loom's `Kit` controls, icon buttons, pills, badges,
//! banners, and truncation modes built from real `rune-kit` + `loom_app::theme` builders.

use crate::side;
use crate::stories::stage_frame;
use loom_app::theme;
use loom_app::trunc;
use rune::{Cx, El, Story, TextEdit, Tx, col, el, row};
use rune_kit::{Badge, BadgeVariant, Button, ButtonVariant, Checkbox, ControlSize, SegmentedControl, Slider, Switch, TextInput};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlState {
    Interactive,
    Disabled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LabelLength {
    Short,
    Long,
}

pub struct ControlsLab {
    state: ControlState,
    size: ControlSize,
    labels: LabelLength,
    switch_on: bool,
    checked: bool,
    tab: usize,
    slider_val: f32,
    gap: f32,
    width: f32,
    input: TextEdit,
    presses: u32,
}

impl Default for ControlsLab {
    fn default() -> Self {
        Self {
            state: ControlState::Interactive,
            size: ControlSize::Regular,
            labels: LabelLength::Short,
            switch_on: true,
            checked: true,
            tab: 0,
            slider_val: 0.65,
            gap: 8.0,
            width: 560.0,
            input: TextEdit::new("loom/checkout-redesign/t-0042-fix-flaky-totals"),
            presses: 0,
        }
    }
}

pub fn story() -> Story<ControlsLab> {
    Story::new("Components/Controls", ControlsLab::default, view)
        .side(side_panel)
        .trigger('t', "Toggle switch", |s, _| s.switch_on = !s.switch_on)
        .variant("Default", |_| {})
        .variant("Disabled", |s| s.state = ControlState::Disabled)
        .variant("Compact (Small)", |s| s.size = ControlSize::Small)
        .variant("Worst-Case Long Labels", |s| {
            s.labels = LabelLength::Long;
            s.width = 360.0;
        })
}

fn demo_button(k: &rune_kit::Kit, label: &str, variant: ButtonVariant, size: ControlSize, disabled: bool, key: &'static str) -> El {
    Button::new(label)
        .variant(variant)
        .control_size(size)
        .disabled(disabled)
        .on_press(|s: &mut ControlsLab| s.presses += 1)
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(key)
}

fn buttons_card(s: &ControlsLab, k: &rune_kit::Kit, disabled: bool) -> El {
    let size = s.size;
    let commit_label = if s.labels == LabelLength::Long { "Merge PR #428 into origin/release/next" } else { "Merge PR #42" };
    let primary_row = row()
        .w_full()
        .gap(s.gap)
        .flex_wrap()
        .center_y()
        .child(
            Button::new(commit_label)
                .variant(ButtonVariant::Contrast)
                .control_size(size)
                .disabled(disabled)
                .help("Single Contrast commit action in this region")
                .on_press(|s: &mut ControlsLab| s.presses += 1)
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("ctrl-contrast"),
        )
        .child(
            Button::new("Send")
                .variant(ButtonVariant::Submit)
                .control_size(size)
                .disabled(disabled)
                .icon(&theme::SEND)
                .help("Primary send action for a thread")
                .on_press(|s: &mut ControlsLab| s.presses += 1)
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("ctrl-submit"),
        )
        .child(demo_button(k, "Neutral", ButtonVariant::Neutral, size, disabled, "ctrl-neutral"))
        .child(demo_button(k, "Outline", ButtonVariant::Outline, size, disabled, "ctrl-outline"))
        .child(demo_button(k, "Ghost", ButtonVariant::Ghost, size, disabled, "ctrl-ghost"))
        .child(demo_button(k, "Delete", ButtonVariant::Danger, size, disabled, "ctrl-danger"));

    let icons_row = row()
        .w_full()
        .gap(s.gap)
        .center_y()
        .child(theme::icon_button(k, &theme::TERMINAL, "Terminal · ⌘J").disabled(disabled).on_press(|s: &mut ControlsLab| s.presses += 1).build().key("ctrl-icon-term"))
        .child(theme::icon_button(k, &theme::SLIDERS, "Project Settings · ⌘;").disabled(disabled).on_press(|s: &mut ControlsLab| s.presses += 1).build().key("ctrl-icon-gear"))
        .child(theme::icon_button(k, &theme::REVEAL, "Reveal in Finder").disabled(disabled).on_press(|s: &mut ControlsLab| s.presses += 1).build().key("ctrl-icon-reveal"))
        .child(theme::icon_button(k, &theme::TRASH, "Delete item").disabled(disabled).on_press(|s: &mut ControlsLab| s.presses += 1).build().key("ctrl-icon-trash"))
        .child(el().grow(1.0))
        .child(theme::tech(k, format!("presses={}", s.presses)).nowrap());

    theme::lifted_card(k)
        .key("ctrl-buttons-card")
        .padding(14.0)
        .gap(10.0)
        .child(theme::heading(k, "Button vocabulary & 24 pt icon buttons"))
        .child(primary_row)
        .child(icons_row)
}

fn inputs_card(s: &ControlsLab, k: &rune_kit::Kit, disabled: bool) -> El {
    let pills_row = row()
        .w_full()
        .gap(s.gap)
        .flex_wrap()
        .center_y()
        .child(theme::target_pill(k, &theme::HUB, "Coordinator", k.c.text_base, k.c.layer_03))
        .child(theme::target_pill(k, &theme::THREAD, "Thread", k.c.text_accent, k.c.text_accent.alpha(0.13)))
        .child(theme::inked_badge(k, Some(&theme::BRANCH), trunc::middle(theme::tech(k, "loom/checkout/t-0042-fix-totals").color(theme::value_inks(k).path), "loom/checkout/t-0042-fix-totals").shrink().min_w(0.0), theme::value_inks(k).path))
        .child(Badge::new("3 open").variant(BadgeVariant::Neutral).build(k));

    let seg_k = theme::segmented_kit(k);
    let tabs = SegmentedControl::new(&["General", "Workflow", "Environment", "Manage"], Some(s.tab))
        .label("Preview tabs")
        .fit()
        .as_tabs()
        .scrolls(false)
        .on_pick(|s: &mut ControlsLab, i, _| s.tab = i)
        .build(&seg_k)
        .key("ctrl-tabs");

    theme::lifted_card(k)
        .key("ctrl-inputs-card")
        .padding(14.0)
        .gap(10.0)
        .child(theme::heading(k, "Pills, switches, tabs & fields"))
        .child(pills_row)
        .child(tabs)
        .child(Switch::new(s.switch_on).label("Auto-run host checks before land").disabled(disabled).on_toggle(|s: &mut ControlsLab| s.switch_on = !s.switch_on).build(k).key("ctrl-switch"))
        .child(Checkbox::new(s.checked).label("Sign commits at Land").disabled(disabled).on_toggle(|s: &mut ControlsLab| s.checked = !s.checked).build(k).key("ctrl-checkbox"))
        .child(TextInput::new(&s.input).label("Branch").width(None).disabled(disabled).on_edit(|s: &mut ControlsLab| &mut s.input).build(k).key("ctrl-input"))
        .child(Slider::new("ctrl-slider", s.slider_val).range(0.0..=1.0).step(0.05).label("Density").fill().disabled(disabled).on_change(|s: &mut ControlsLab, v, _| s.slider_val = v).build(k).key("ctrl-slider-wrap"))
}

fn view(s: &ControlsLab, cx: &mut Cx<ControlsLab>) -> El {
    let k = theme::kit(cx.system_dark());
    let disabled = s.state == ControlState::Disabled;
    let banners = col()
        .w_full()
        .gap(8.0)
        .child(theme::banner(&k, k.c.warning.icon, "Waiting on you · permission needed before running cargo publish.", None))
        .child(theme::banner(&k, k.c.danger.icon, "Build failed in crates/loom-app/src/view/queue.rs:142.", None));

    let root = col()
        .key("controls-lab")
        .w_full()
        .gap(14.0)
        .child(buttons_card(s, &k, disabled))
        .child(inputs_card(s, &k, disabled))
        .child(banners);
    stage_frame(&k, s.width, root)
}

fn side_panel(s: &ControlsLab, cx: &mut Cx<ControlsLab>) -> El {
    let k = theme::kit(cx.system_dark());
    let is_disabled = s.state == ControlState::Disabled;
    let is_compact = s.size == ControlSize::Small;
    let is_long = s.labels == LabelLength::Long;
    let disabled = side::switch_row(&k, "ctrl-side-disabled", "Disabled", is_disabled, |s: &mut ControlsLab| {
        s.state = if s.state == ControlState::Disabled { ControlState::Interactive } else { ControlState::Disabled };
    });
    let compact = side::switch_row(&k, "ctrl-side-compact", "Compact (Small 20 pt)", is_compact, |s: &mut ControlsLab| {
        s.size = if s.size == ControlSize::Small { ControlSize::Regular } else { ControlSize::Small };
    });
    let long = side::switch_row(&k, "ctrl-side-long", "Long labels", is_long, |s: &mut ControlsLab| {
        s.labels = if s.labels == LabelLength::Long { LabelLength::Short } else { LabelLength::Long };
    });
    let switch_on = side::switch_row(&k, "ctrl-side-switch", "Switch checked", s.switch_on, |s: &mut ControlsLab| s.switch_on = !s.switch_on);
    let gap = side::slider_row(
        &k,
        side::SliderSpec {
            key: "ctrl-side-gap",
            label: "Control gap",
            value: s.gap,
            range: 4.0..=20.0,
            step: 2.0,
            readout: format!("{:.0} pt", s.gap),
        },
        |s: &mut ControlsLab, v, _| s.gap = v,
    );
    let width = side::slider_row(
        &k,
        side::SliderSpec {
            key: "ctrl-side-width",
            label: "Container width",
            value: s.width,
            range: 280.0..=theme::COLUMN,
            step: 20.0,
            readout: format!("{:.0} pt", s.width),
        },
        |s: &mut ControlsLab, v, _| s.width = v,
    );
    let reset = side::action_btn(&k, "ctrl-side-reset", "Reset defaults", ButtonVariant::Outline, |s: &mut ControlsLab, _: &mut Tx| *s = ControlsLab::default());
    let copy = side::copy_btn(&k, "ctrl-side-copy", "Copy control metrics", |s: &ControlsLab| {
        format!("const GAP: f32 = {:.1};\nconst MAX_W: f32 = {:.1};\nconst COMPACT: bool = {};\n", s.gap, s.width, s.size == ControlSize::Small)
    });
    col()
        .w_full()
        .gap(10.0)
        .child(side::section(&k, "States", [disabled, compact, long, switch_on]))
        .child(side::section(&k, "Geometry", [gap, width]))
        .child(side::section(&k, "Actions", [copy, reset]))
}
