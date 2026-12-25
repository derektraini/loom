//! Native Rune Phase 2 form renderers (`Form`, `Submit`, `Input`, `TextArea`, `Select`,
//! `Segmented`, `Radio`, `Toggle`, `Checkbox`, `Stepper`, `Slider`, and bound `Checklist`).

pub(super) struct RangeSpec<'a> {
    pub(super) default: f64,
    pub(super) min: f64,
    pub(super) max: f64,
    pub(super) step: f64,
    pub(super) unit: Option<&'a str>,
}

use std::collections::HashMap;
use std::sync::LazyLock;

use loom_core::openui::{
    FieldOption, FieldValue, FormControlMeta, InputKind, Node, Variant, collect_controls, format_num,
    format_submit_message, validate_form,
};
use rune::{El, TextEdit, Tx, col, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Checkbox, ControlSize, Kit, RadioGroup, RadioItem, SegmentedControl,
    Slider, Switch, TextArea, TextInput, glyphs,
};

use crate::state::UiState;
use crate::{theme, trunc};

use super::{Cx, button_variant, trigger_action};

static EMPTY_FIELD_EDIT: LazyLock<TextEdit> = LazyLock::new(|| TextEdit::new(""));

fn field_label(k: &Kit, label: &str, required: bool) -> El {
    let mut r = row()
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .center_y()
        .child(text(label.to_owned()).font(k.ty.small_medium).color(k.c.text_base).wrap_anywhere().shrink().min_w(0.0));
    if required {
        r = r.child(text("*").font(k.ty.small_medium).color(k.c.danger.fg));
    }
    r
}

fn field_error(k: &Kit, err: Option<&str>) -> Option<El> {
    let msg = err?;
    Some(text(msg.to_owned()).font(k.ty.text_xsmall).color(k.c.danger.fg).wrap_anywhere().w_full())
}

fn merged_values(
    controls: &[FormControlMeta],
    st: Option<&crate::genui::GenUiCardState>,
) -> HashMap<String, FieldValue> {
    let mut map = HashMap::with_capacity(controls.len());
    for ctl in controls {
        let v = st
            .and_then(|s| s.text_edits.get(&ctl.bind))
            .map(|ed| FieldValue::Text(ed.text.clone()))
            .or_else(|| st.and_then(|s| s.values.get(&ctl.bind)).cloned())
            .unwrap_or_else(|| ctl.default.clone());
        map.insert(ctl.bind.clone(), v);
    }
    map
}

impl Cx<'_> {
    fn field_text_val(&self, bind: &str, default: &str) -> String {
        if let Some(ed) = self.stored.and_then(|st| st.text_edits.get(bind)) {
            return ed.text.clone();
        }
        if let Some(FieldValue::Text(s)) = self.stored.and_then(|st| st.values.get(bind)) {
            return s.clone();
        }
        default.to_owned()
    }

    fn field_bool_val(&self, bind: &str, default: bool) -> bool {
        if let Some(FieldValue::Bool(b)) = self.stored.and_then(|st| st.values.get(bind)) {
            *b
        } else {
            default
        }
    }

    fn field_num_val(&self, bind: &str, default: f64) -> f64 {
        if let Some(FieldValue::Num(n)) = self.stored.and_then(|st| st.values.get(bind)) {
            *n
        } else {
            default
        }
    }

    fn field_err(&self, bind: &str) -> Option<&str> {
        self.stored.and_then(|st| st.errors.get(bind)).map(String::as_str)
    }

    pub(super) fn form_node(
        &mut self,
        title: Option<&str>,
        submit_label: Option<&str>,
        message: Option<&str>,
        confirm: Option<&str>,
        children: &[Node],
    ) -> El {
        let k = self.k;
        let has_submit = children.iter().any(|c| matches!(c, Node::Submit { .. }));
        let mut c = col().w_full().gap(10.0);
        if let Some(t) = title {
            let resolved = self.resolve(t).0;
            c = c.child(text(resolved).font(k.ty.body_medium).color(k.c.text_base).wrap().w_full());
        }
        for child in children {
            c = c.child(self.node(child, false));
        }
        if !has_submit && let Some(lbl) = submit_label {
            c = c.child(self.submit_node(lbl, message, Variant::Contrast, confirm, title));
        }
        c
    }

    pub(super) fn submit_node(
        &mut self,
        label: &str,
        message: Option<&str>,
        variant: Variant,
        confirm: Option<&str>,
        form_title: Option<&str>,
    ) -> El {
        let k = self.k;
        let idx = self.next_btn();
        let enabled = self.replies_live();
        let controls = self.controls.clone();
        let (sc, ek, ck) = self.card_ctx();
        let target = self.target.clone();
        let label_owned = self.resolve(label).0;
        let tmpl = message.map(str::to_owned);
        let title_owned = form_title.map(str::to_owned);
        let confirm_owned = confirm.map(|c| self.resolve(c).0);
        let danger = variant == Variant::Danger;
        let key = format!("{}:btn:{idx}", self.key);
        let err_count = self.stored.map_or(0, |st| st.errors.len());

        let btn = Button::new(label_owned.clone())
            .variant(button_variant(variant))
            .control_size(ControlSize::Regular)
            .disabled(!enabled)
            .on_press(move |s: &mut UiState, tx: &mut Tx| {
                let st = s.genui_cards.card(&ck);
                let vals = merged_values(&controls, st);
                let check = validate_form(&controls, &vals);
                if !check.errors.is_empty() {
                    s.genui_cards.set_form_errors(&sc, &ek, &ck, check.errors);
                    return;
                }
                s.genui_cards.clear_form_errors(&sc, &ek, &ck);
                let out = format_submit_message(tmpl.as_deref(), title_owned.as_deref(), &check.fields);
                let action = loom_core::openui::Action::ToAssistant(out);
                let ctx = (sc.clone(), ek.clone(), ck.clone());
                trigger_action(s, tx, &target, &action, &label_owned, confirm_owned.as_deref(), danger, Some(&ctx));
            })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key(key);

        let mut r = row().w_full().gap(10.0).center_y().child(btn);
        if err_count > 0 {
            let note = if err_count == 1 {
                "Fix 1 field above before submitting.".to_owned()
            } else {
                format!("Fix {err_count} fields above before submitting.")
            };
            r = r.child(text(note).font(k.ty.text_xsmall).color(k.c.danger.fg));
        }
        r
    }

    pub(super) fn input_node(
        &mut self,
        label: &str,
        bind: &str,
        default: &str,
        placeholder: Option<&str>,
        kind: InputKind,
        required: bool,
    ) -> El {
        let k = self.k;
        let enabled = self.replies_live();
        let err = self.field_err(bind).map(str::to_owned);
        let edit_ref = self.stored.and_then(|st| st.text_edits.get(bind));
        let owned_fallback;
        let shown_edit = match edit_ref {
            Some(ed) => ed,
            None if default.is_empty() => &*EMPTY_FIELD_EDIT,
            None => {
                owned_fallback = TextEdit::new(default);
                &owned_fallback
            }
        };
        let ph = placeholder.map(str::to_owned).unwrap_or_else(|| match kind {
            InputKind::Text => format!("Enter {label}…"),
            InputKind::Number => "0".to_owned(),
            InputKind::Email => "name@example.com".to_owned(),
            InputKind::Url => "https://…".to_owned(),
        });
        let (sc, ek, ck) = self.card_ctx();
        let (sc2, ek2, ck2) = (sc.clone(), ek.clone(), ck.clone());
        let b1 = bind.to_owned();
        let b2 = bind.to_owned();
        let init_val = default.to_owned();
        let key = format!("{}:field:{bind}", self.key);
        let ti = TextInput::new(shown_edit)
            .label(label.to_owned())
            .placeholder(ph)
            .width(None)
            .disabled(!enabled)
            .invalid(err.is_some())
            .on_edit(move |s: &mut UiState| s.genui_cards.field_edit_mut(&sc, &ek, &ck, &b1, &init_val))
            .on_change(move |s: &mut UiState, _: &mut Tx| s.genui_cards.on_field_text_change(&sc2, &ek2, &ck2, &b2));
        let mut c = col().w_full().gap(4.0).child(field_label(k, label, required)).child(ti.build(k).key(key));
        if let Some(e) = field_error(k, err.as_deref()) {
            c = c.child(e);
        }
        c
    }

    pub(super) fn textarea_node(
        &mut self,
        label: &str,
        bind: &str,
        default: &str,
        placeholder: Option<&str>,
        rows: u8,
        required: bool,
    ) -> El {
        let k = self.k;
        let enabled = self.replies_live();
        let err = self.field_err(bind).map(str::to_owned);
        let edit_ref = self.stored.and_then(|st| st.text_edits.get(bind));
        let owned_fallback;
        let shown_edit = match edit_ref {
            Some(ed) => ed,
            None if default.is_empty() => &*EMPTY_FIELD_EDIT,
            None => {
                owned_fallback = TextEdit::new(default);
                &owned_fallback
            }
        };
        let (sc, ek, ck) = self.card_ctx();
        let (sc2, ek2, ck2) = (sc.clone(), ek.clone(), ck.clone());
        let b1 = bind.to_owned();
        let b2 = bind.to_owned();
        let init_val = default.to_owned();
        let key = format!("{}:field:{bind}", self.key);
        let ta = TextArea::new(shown_edit)
            .label(label.to_owned())
            .placeholder(placeholder.unwrap_or("Enter details…").to_owned())
            .width(None)
            .rows(rows as usize)
            .disabled(!enabled)
            .invalid(err.is_some())
            .on_edit(move |s: &mut UiState| s.genui_cards.field_edit_mut(&sc, &ek, &ck, &b1, &init_val))
            .on_change(move |s: &mut UiState, _: &mut Tx| s.genui_cards.on_field_text_change(&sc2, &ek2, &ck2, &b2));
        let mut c = col().w_full().gap(4.0).child(field_label(k, label, required)).child(ta.build(k).key(key));
        if let Some(e) = field_error(k, err.as_deref()) {
            c = c.child(e);
        }
        c
    }

    pub(super) fn select_node(
        &mut self,
        label: &str,
        bind: &str,
        options: &[FieldOption],
        default: &str,
        required: bool,
    ) -> El {
        let k = self.k;
        let enabled = self.replies_live();
        let cur = self.field_text_val(bind, default);
        let err = self.field_err(bind).map(str::to_owned);
        let open = enabled && self.stored.and_then(|st| st.open_select.as_deref()) == Some(bind);
        let (sc, ek, ck) = self.card_ctx();
        let b_toggle = bind.to_owned();
        let key = format!("{}:field:{bind}", self.key);
        let picked = options.iter().find(|o| o.value == cur).map_or(cur.as_str(), |o| o.label.as_str());
        let shown = if cur.is_empty() { "Choose…".to_owned() } else { picked.to_owned() };
        let chevron = if open { &glyphs::CHEVRON_UP } else { &glyphs::CHEVRON_DOWN };
        let trigger_inner = row()
            .w_full()
            .h(30.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .justify_between()
            .radius(8.0)
            .fill(k.c.layer_01)
            .border(1.0, if err.is_some() { k.c.danger.fg } else { k.c.border_weak })
            .child(trunc::end(text(shown.clone()).font(k.ty.small).color(if cur.is_empty() { k.c.text_muted } else { k.c.text_base }), shown).grow(1.0).shrink().min_w(0.0))
            .child(icon(chevron, 12.0).color(k.c.text_muted).a11y_hidden());
        let trigger = if enabled {
            k.interactive(trigger_inner)
                .focusable(true)
                .role("button")
                .label(format!("{label}: {}", if cur.is_empty() { "choose" } else { picked }))
                .expanded(open)
                .on_press(move |s: &mut UiState| s.genui_cards.toggle_select(&sc, &ek, &ck, &b_toggle))
                .key(key)
        } else {
            k.disabled_dim(trigger_inner, true).key(key)
        };
        let mut c = col().w_full().gap(4.0).child(field_label(k, label, required)).child(trigger);
        if open {
            c = c.child(self.select_menu(bind, options, &cur));
        }
        if let Some(e) = field_error(k, err.as_deref()) {
            c = c.child(e);
        }
        c
    }

    fn select_menu(&self, bind: &str, options: &[FieldOption], cur: &str) -> El {
        let k = self.k;
        let (sc, ek, ck) = self.card_ctx();
        let mut menu = col().w_full().px(4.0).py(4.0).gap(2.0).radius(8.0).fill(k.c.layer_02).border(1.0, k.c.border_weak);
        for (i, opt) in options.iter().enumerate() {
            let active = opt.value == cur;
            let (sc_o, ek_o, ck_o) = (sc.clone(), ek.clone(), ck.clone());
            let b_o = bind.to_owned();
            let v_o = opt.value.clone();
            let mut item = row()
                .w_full()
                .h(26.0)
                .px(8.0)
                .gap(6.0)
                .center_y()
                .justify_between()
                .radius(6.0)
                .child(trunc::end(text(opt.label.clone()).font(if active { k.ty.small_medium } else { k.ty.small }).color(k.c.text_base), opt.label.clone()).grow(1.0).shrink().min_w(0.0));
            if active {
                item = item.fill(k.c.hover).child(icon(&glyphs::CHECK_SMALL, 12.0).color(k.c.text_accent).a11y_hidden());
            }
            let item = k
                .interactive(item)
                .role("button")
                .label(format!("{bind} option {}", opt.label))
                .on_press(move |s: &mut UiState| {
                    s.genui_cards.set_field_value(&sc_o, &ek_o, &ck_o, &b_o, FieldValue::Text(v_o.clone()));
                })
                .key(format!("{}:field:{bind}:opt:{i}", self.key));
            menu = menu.child(item);
        }
        menu
    }

    pub(super) fn segmented_node(&mut self, label: &str, bind: &str, options: &[FieldOption], default: &str) -> El {
        let k = self.k;
        let enabled = self.replies_live();
        let cur = self.field_text_val(bind, default);
        let selected = options.iter().position(|o| o.value == cur).unwrap_or(0);
        let labels: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
        let (sc, ek, ck) = self.card_ctx();
        let b_s = bind.to_owned();
        let opts_owned = options.to_vec();
        let seg_kit = theme::segmented_kit(k);
        let key = format!("{}:field:{bind}", self.key);
        let mut seg = SegmentedControl::new(&labels, Some(selected)).fit();
        if enabled {
            seg = seg.on_pick(move |s: &mut UiState, idx: usize, _: &mut Tx| {
                if let Some(val) = opts_owned.get(idx) {
                    s.genui_cards.set_field_value(&sc, &ek, &ck, &b_s, FieldValue::Text(val.value.clone()));
                }
            });
        }
        let el = seg.build(&seg_kit).label(label.to_owned()).key(key);
        let seg = if enabled { el } else { k.disabled_dim(el, true) };
        col().w_full().gap(4.0).child(field_label(k, label, false)).child(row().w_full().child(seg))
    }

    pub(super) fn radio_node(
        &mut self,
        label: &str,
        bind: &str,
        options: &[FieldOption],
        default: &str,
        required: bool,
    ) -> El {
        let k = self.k;
        let enabled = self.replies_live();
        let cur = self.field_text_val(bind, default);
        let err = self.field_err(bind).map(str::to_owned);
        let (sc, ek, ck) = self.card_ctx();
        let mut group = RadioGroup::new();
        for opt in options {
            let (sc_o, ek_o, ck_o) = (sc.clone(), ek.clone(), ck.clone());
            let b_o = bind.to_owned();
            let v_o = opt.value.clone();
            let shown = opt.description.as_ref().map_or_else(|| opt.label.clone(), |d| format!("{} · {d}", opt.label));
            let item = RadioItem::new(shown, opt.value == cur)
                .disabled(!enabled)
                .on_select(move |s: &mut UiState| {
                    s.genui_cards.set_field_value(&sc_o, &ek_o, &ck_o, &b_o, FieldValue::Text(v_o.clone()));
                });
            group = group.item(item);
        }
        let mut c = col()
            .w_full()
            .gap(4.0)
            .child(field_label(k, label, required))
            .child(group.build(k).label(label.to_owned()).key(format!("{}:field:{bind}", self.key)));
        if let Some(e) = field_error(k, err.as_deref()) {
            c = c.child(e);
        }
        c
    }

    pub(super) fn toggle_node(&mut self, label: &str, bind: &str, default: bool, description: Option<&str>) -> El {
        let k = self.k;
        let enabled = self.replies_live();
        let on = self.field_bool_val(bind, default);
        let (sc, ek, ck) = self.card_ctx();
        let b_t = bind.to_owned();
        let sw = Switch::new(on)
            .label(label.to_owned())
            .hide_label()
            .disabled(!enabled)
            .on_toggle(move |s: &mut UiState| {
                s.genui_cards.set_field_value(&sc, &ek, &ck, &b_t, FieldValue::Bool(!on));
            })
            .build(k)
            .key(format!("{}:field:{bind}", self.key));
        let mut info = col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(text(label.to_owned()).font(k.ty.small_medium).color(k.c.text_base).wrap_anywhere().w_full());
        if let Some(d) = description {
            info = info.child(text(self.resolve(d).0).font(k.ty.text_xsmall).color(k.c.text_muted).wrap_anywhere().w_full());
        }
        row().w_full().gap(10.0).center_y().justify_between().child(info).child(sw)
    }

    pub(super) fn checkbox_node(&mut self, label: &str, bind: &str, default: bool, description: Option<&str>) -> El {
        let k = self.k;
        let enabled = self.replies_live();
        let on = self.field_bool_val(bind, default);
        let (sc, ek, ck) = self.card_ctx();
        let b_c = bind.to_owned();
        let mut cb = Checkbox::new(on)
            .label(label.to_owned())
            .disabled(!enabled)
            .on_toggle(move |s: &mut UiState| {
                s.genui_cards.set_field_value(&sc, &ek, &ck, &b_c, FieldValue::Bool(!on));
            });
        if let Some(d) = description {
            cb = cb.description(self.resolve(d).0);
        }
        row().w_full().child(cb.build(k).key(format!("{}:field:{bind}", self.key)))
    }

    pub(super) fn stepper_node(
        &mut self,
        label: &str,
        bind: &str,
        r: RangeSpec<'_>,
    ) -> El {
        let k = self.k;
        let enabled = self.replies_live();
        let cur = self.field_num_val(bind, r.default).clamp(r.min, r.max);
        let (sc, ek, ck) = self.card_ctx();
        let (sc2, ek2, ck2) = (sc.clone(), ek.clone(), ck.clone());
        let (b1, b2) = (bind.to_owned(), bind.to_owned());
        let down_val = (cur - r.step).max(r.min);
        let up_val = (cur + r.step).min(r.max);
        let dec = Button::new("-")
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Regular)
            .disabled(!enabled || cur <= r.min + 1e-9)
            .on_press(move |s: &mut UiState| {
                s.genui_cards.set_field_value(&sc, &ek, &ck, &b1, FieldValue::Num(down_val));
            })
            .build(k)
            .label(format!("Decrease {label}"))
            .key(format!("{}:field:{bind}:dec", self.key));
        let inc = Button::new("+")
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Regular)
            .disabled(!enabled || cur >= r.max - 1e-9)
            .on_press(move |s: &mut UiState| {
                s.genui_cards.set_field_value(&sc2, &ek2, &ck2, &b2, FieldValue::Num(up_val));
            })
            .build(k)
            .label(format!("Increase {label}"))
            .key(format!("{}:field:{bind}:inc", self.key));
        let readout = text(format_num(cur as f32, r.unit)).font(rune::TextStyle { ..k.ty.small_medium }.features("'tnum' 1")).color(k.c.text_base).nowrap();
        row()
            .w_full()
            .min_w(0.0)
            .gap(10.0)
            .center_y()
            .justify_between()
            .child(text(label.to_owned()).font(k.ty.small_medium).color(k.c.text_base).wrap_anywhere().grow(1.0).shrink().min_w(0.0))
            .child(row().gap(8.0).center_y().child(dec).child(readout).child(inc))
    }

    pub(super) fn slider_node(
        &mut self,
        label: &str,
        bind: &str,
        r: RangeSpec<'_>,
    ) -> El {
        let k = self.k;
        let enabled = self.replies_live();
        let cur = self.field_num_val(bind, r.default).clamp(r.min, r.max);
        let (sc, ek, ck) = self.card_ctx();
        let b_s = bind.to_owned();
        let shown = format_num(cur as f32, r.unit);
        let key = format!("{}:field:{bind}", self.key);
        let sl = Slider::new(&key, cur as f32)
            .range((r.min as f32)..=(r.max as f32))
            .step(r.step as f32)
            .label(label.to_owned())
            .hide_label()
            .value_text(shown.clone())
            .disabled(!enabled)
            .fill()
            .on_change(move |s: &mut UiState, val: f32, _done: bool| {
                s.genui_cards.set_field_value(&sc, &ek, &ck, &b_s, FieldValue::Num(f64::from(val)));
            })
            .build(k);
        let head = row()
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .justify_between()
            .center_y()
            .child(text(label.to_owned()).font(k.ty.small_medium).color(k.c.text_base).wrap_anywhere().grow(1.0).shrink().min_w(0.0))
            .child(text(shown).font(rune::TextStyle { ..k.ty.small_medium }.features("'tnum' 1")).color(k.c.text_accent).nowrap());
        col().w_full().gap(4.0).child(head).child(sl)
    }

    pub(super) fn interactive_checklist(&mut self, items: &[(String, bool)], bind: &str) -> El {
        let k = self.k;
        let enabled = self.replies_live();
        let defaults: Vec<bool> = items.iter().map(|(_, c)| *c).collect();
        let current: Vec<bool> = match self.stored.and_then(|st| st.values.get(bind)) {
            Some(FieldValue::List(bits)) if bits.len() == items.len() => bits.clone(),
            _ => defaults.clone(),
        };
        let (sc, ek, ck) = self.card_ctx();
        let mut c = col().w_full().gap(6.0);
        for (i, ((label, _), &on)) in items.iter().zip(current.iter()).enumerate() {
            let (sc_i, ek_i, ck_i) = (sc.clone(), ek.clone(), ck.clone());
            let b_i = bind.to_owned();
            let defs_i = defaults.clone();
            let shown = self.resolve(label).0;
            let cb = Checkbox::new(on)
                .label(shown)
                .disabled(!enabled)
                .on_toggle(move |s: &mut UiState| {
                    s.genui_cards.toggle_checklist_item(&sc_i, &ek_i, &ck_i, &b_i, i, &defs_i);
                })
                .build(k)
                .key(format!("{}:field:{bind}:item:{i}", self.key));
            c = c.child(row().w_full().child(cb));
        }
        c
    }
}

/// Returns true if a node tree contains a chart or table worth expanding in the wide modal.
pub(super) fn has_expandable_viz(nodes: &[Node]) -> bool {
    for n in nodes {
        match n {
            Node::BarChart { .. }
            | Node::BarList { .. }
            | Node::LineChart { .. }
            | Node::AreaChart { .. }
            | Node::ShareBar { .. }
            | Node::DonutChart { .. }
            | Node::Table { .. }
            | Node::DataTable { .. } => return true,
            Node::Card { children, .. }
            | Node::Stack { children, .. }
            | Node::Row { children, .. }
            | Node::Form { children, .. } => {
                if has_expandable_viz(children) {
                    return true;
                }
            }
            Node::Tabs { items } => {
                if items.iter().any(|t| has_expandable_viz(std::slice::from_ref(&t.content))) {
                    return true;
                }
            }
            Node::Disclosure { content, .. } => {
                if has_expandable_viz(std::slice::from_ref(content.as_ref())) {
                    return true;
                }
            }
            Node::Heading { .. }
            | Node::Text { .. }
            | Node::Badge { .. }
            | Node::KeyValue { .. }
            | Node::Checklist { .. }
            | Node::Progress { .. }
            | Node::Button { .. }
            | Node::Notice { .. }
            | Node::Metrics { .. }
            | Node::Metric(_)
            | Node::Ring { .. }
            | Node::Sparkline { .. }
            | Node::Steps { .. }
            | Node::Choice { .. }
            | Node::Suggestions { .. }
            | Node::Submit { .. }
            | Node::Input { .. }
            | Node::TextArea { .. }
            | Node::Select { .. }
            | Node::Segmented { .. }
            | Node::Radio { .. }
            | Node::Toggle { .. }
            | Node::Checkbox { .. }
            | Node::Stepper { .. }
            | Node::Slider { .. } => {}
        }
    }
    false
}

/// Extract form control metadata for a parsed document once per render.
pub(super) fn doc_controls(root: &Node) -> std::rc::Rc<Vec<FormControlMeta>> {
    std::rc::Rc::new(collect_controls(root))
}
