//! Custom side-panel helpers built strictly from existing `rune-kit` controls
//! (`Slider`, `Switch`, `SegmentedControl`, `Button`) and `loom_app::theme` tokens.
//! Never depends on `rune-knobs`.

use loom_app::theme;
use rune::{El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SegmentedControl, Slider, Switch};

/// A side-column card grouping related story controls under a sentence-case heading.
pub fn section(k: &Kit, title: &str, children: impl IntoIterator<Item = El>) -> El {
    theme::lifted_card(k)
        .w_full()
        .padding(10.0)
        .gap(8.0)
        .child(text(title.to_owned()).font(k.ty.text_xsmall_medium).color(k.c.text_muted))
        .children(children)
}

/// Configuration for [`slider_row`].
pub struct SliderSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub value: f32,
    pub range: std::ops::RangeInclusive<f32>,
    pub step: f32,
    pub readout: String,
}

/// A labelled `rune_kit::Slider` with a tabular-numeral readout aligned above the track.
pub fn slider_row<S: 'static>(
    k: &Kit,
    spec: SliderSpec,
    on_change: impl Fn(&mut S, f32, bool) + 'static,
) -> El {
    let head = row()
        .w_full()
        .justify_between()
        .center_y()
        .gap(8.0)
        .child(text(spec.label).font(k.ty.small).color(k.c.text_muted).wrap().grow(1.0).shrink().min_w(0.0))
        .child(theme::tech(k, spec.readout.clone()).color(k.c.text_base).nowrap());
    let slider = Slider::new(spec.key, spec.value)
        .range(spec.range)
        .step(spec.step)
        .label(spec.label)
        .hide_label()
        .value_text(spec.readout)
        .fill()
        .on_change(on_change)
        .build(k)
        .key(format!("{}-control", spec.key));
    col().key(spec.key).w_full().gap(4.0).child(head).child(slider)
}

/// A labelled `rune_kit::Switch` aligned across the full side-panel width.
pub fn switch_row<S: 'static>(
    k: &Kit,
    key: &'static str,
    label: &'static str,
    checked: bool,
    on_toggle: impl Fn(&mut S) + 'static,
) -> El {
    let sw = Switch::new(checked)
        .label(label)
        .hide_label()
        .on_toggle(on_toggle)
        .build(k)
        .key(format!("{key}-control"));
    row()
        .key(key)
        .w_full()
        .min_h(22.0)
        .justify_between()
        .center_y()
        .gap(8.0)
        .child(text(label).font(k.ty.small).color(k.c.text_base).wrap().grow(1.0).shrink().min_w(0.0))
        .child(sw)
}

/// A `rune_kit::SegmentedControl` fitted cleanly inside the side panel (`.fit().scrolls(false)`).
pub fn segments<S: 'static>(
    k: &Kit,
    key: &'static str,
    label: &'static str,
    options: &[&str],
    selected: Option<usize>,
    on_pick: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
) -> El {
    let selected = selected.map(|i| i.min(options.len().saturating_sub(1)));
    let seg_k = loom_app::theme::segmented_kit(k);
    let ctrl = SegmentedControl::new(options, selected)
        .label(label)
        .fit()
        .scrolls(false)
        .on_pick(on_pick)
        .build(&seg_k)
        .key(format!("{key}-control"));
    col()
        .key(key)
        .w_full()
        .gap(4.0)
        .child(text(label).font(k.ty.small).color(k.c.text_muted))
        .child(ctrl)
}

/// An outline or ghost action button in the side panel.
pub fn action_btn<S: 'static>(
    k: &Kit,
    key: &'static str,
    label: &'static str,
    variant: ButtonVariant,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    Button::new(label)
        .variant(variant)
        .control_size(ControlSize::Regular)
        .on_press(on_press)
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(key)
}

/// A copy-to-clipboard Contrast button in the side panel (one Contrast button per side panel).
pub fn copy_btn<S: 'static>(
    k: &Kit,
    key: &'static str,
    label: &'static str,
    build_text: impl Fn(&S) -> String + 'static,
) -> El {
    Button::new(label)
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Regular)
        .help("Copy the current values to the clipboard")
        .on_press(move |s: &mut S, tx: &mut Tx| tx.copy(build_text(s)))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(key)
}

/// A wrapped secondary note inside a side-panel section.
pub fn note(k: &Kit, msg: impl Into<String>) -> El {
    text(msg.into()).font(k.ty.text_xsmall).color(k.c.text_faint).wrap().w_full()
}
