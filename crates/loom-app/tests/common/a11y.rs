//! Driving and checking the app as a screen reader meets it, through Rune's AccessKit tree
//! (`Runtime::accessibility_json` and `Runtime::accessibility_action`), not pointer coordinates.
//!
//! Ported in spirit from vercel-labs/ui (`@ui-sdk/core/agent` `snapshot`/`act` and
//! `@ui-sdk/core/testing` `checkPattern`; see docs/research/vercel-labs-ui.md):
//!
//! - [`snapshot`] lists every control with its name, value, states and actions; [`find`] takes a
//!   control by key or by the whole words of its name and refuses a name two controls share;
//!   [`act`], [`press`] and [`set_text`] run AccessKit actions on it.
//! - [`clashes`] finds names a lookup cannot tell apart; [`structure`] checks the WAI-ARIA rules a
//!   tree shows at rest (radio groups, tabs, listboxes, menus, dialogs, disclosures).
//! - [`check_combobox`], [`check_dialog`], [`check_radio_group`] and [`check_disclosure`] press the
//!   pattern's keys from where focus is, and return every problem (empty when none).

use loom_app::state::UiState;
use rune::accesskit::{Action, ActionData};
use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::Value;

// ---- reading the tree -----------------------------------------------------------------------

pub fn str_list(v: &Value, k: &str) -> Vec<String> {
    v[k].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

pub fn has_state(v: &Value, state: &str) -> bool {
    str_list(v, "states").iter().any(|s| s == state)
}

/// The node keyed `key`, depth first.
pub fn node<'a>(n: &'a Value, key: &str) -> Option<&'a Value> {
    if n["key"].as_str() == Some(key) {
        return Some(n);
    }
    n["children"].as_array().into_iter().flatten().find_map(|c| node(c, key))
}

pub fn nodes_with_role<'a>(n: &'a Value, role: &str, out: &mut Vec<&'a Value>) {
    if n["role"].as_str() == Some(role) {
        out.push(n);
    }
    for c in n["children"].as_array().into_iter().flatten() {
        nodes_with_role(c, role, out);
    }
}

fn with_role<'a>(n: &'a Value, role: &str) -> Vec<&'a Value> {
    let mut v = Vec::new();
    nodes_with_role(n, role, &mut v);
    v
}

/// The focused node's key, if it has one.
pub fn focused(rt: &Runtime<UiState>) -> Option<String> {
    fn walk(n: &Value) -> Option<String> {
        if has_state(n, "focused") {
            return Some(n["key"].as_str().unwrap_or("<no key>").to_owned());
        }
        n["children"].as_array().into_iter().flatten().find_map(walk)
    }
    walk(&rt.accessibility_json())
}

fn label(n: &Value) -> String {
    format!("{} {:?} ({})", n["key"].as_str().unwrap_or("<no key>"), n["name"].as_str().unwrap_or(""), n["role"].as_str().unwrap_or(""))
}

// ---- snapshot, find, act ----------------------------------------------------------------------

/// One control as an agent or a screen reader meets it.
#[derive(Clone, Debug)]
pub struct Control {
    pub key: Option<String>,
    pub role: String,
    pub name: String,
    pub value: Option<String>,
    pub states: Vec<String>,
    pub actions: Vec<String>,
    /// The named dialogs it sits in, outermost first: a control's scope for name clashes.
    pub within: Vec<String>,
}

impl Control {
    pub fn has(&self, state: &str) -> bool {
        self.states.iter().any(|s| s == state)
    }
    pub fn describe(&self) -> String {
        format!("{} {:?} ({})", self.key.as_deref().unwrap_or("<no key>"), self.name, self.role)
    }
}

/// Actions that do something; `focus` and scrolling alone do not make a node a control.
const DOES: [&str; 6] = ["click", "set-value", "increment", "decrement", "expand", "collapse"];

/// Every control in the accessibility tree, in reading order.
pub fn snapshot(rt: &Runtime<UiState>) -> Vec<Control> {
    snapshot_of(&rt.accessibility_json())
}

pub fn snapshot_of(tree: &Value) -> Vec<Control> {
    fn walk(n: &Value, within: &mut Vec<String>, out: &mut Vec<Control>) {
        let role = n["role"].as_str().unwrap_or_default().to_owned();
        let name = n["name"].as_str().unwrap_or_default().to_owned();
        let actions = str_list(n, "actions");
        if actions.iter().any(|a| DOES.contains(&a.as_str())) {
            out.push(Control { key: n["key"].as_str().map(str::to_owned), role: role.clone(), name: name.clone(), value: n["value"].as_str().map(str::to_owned), states: str_list(n, "states"), actions, within: within.clone() });
        }
        let scope = matches!(role.as_str(), "dialog" | "alert-dialog") && !name.is_empty();
        if scope {
            within.push(name);
        }
        for c in n["children"].as_array().into_iter().flatten() {
            walk(c, within, out);
        }
        if scope {
            within.pop();
        }
    }
    let mut out = Vec::new();
    walk(tree, &mut Vec::new(), &mut out);
    out
}

/// Text as its words, folded, padded so a match lands on whole words.
pub fn words(t: &str) -> String {
    let w: Vec<String> = t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
    format!(" {} ", w.join(" "))
}

/// A control by its key, else by the words of its name. As in ui-sdk, an exact name does not beat
/// another name holding the same words: two matches are refused with both, never guessed.
pub fn find(rt: &Runtime<UiState>, needle: &str) -> Result<Control, String> {
    let all = snapshot(rt);
    if let Some(c) = all.iter().find(|c| c.key.as_deref() == Some(needle)) {
        return Ok(c.clone());
    }
    let w = words(needle);
    let hits: Vec<&Control> = all.iter().filter(|c| !w.trim().is_empty() && words(&c.name).contains(&w)).collect();
    match hits.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(format!("no control named {needle:?}")),
        many => Err(format!("{needle:?} names {} controls: {}", many.len(), many.iter().map(|c| c.describe()).collect::<Vec<_>>().join(", "))),
    }
}

/// Run one AccessKit action on a control found by name, the way VoiceOver would.
pub fn act(rt: &mut Runtime<UiState>, needle: &str, action: Action, data: Option<ActionData>) -> Result<(), String> {
    let c = find(rt, needle)?;
    if c.has("disabled") {
        return Err(format!("{} is disabled", c.describe()));
    }
    let key = c.key.clone().ok_or_else(|| format!("{} has no key to act on", c.describe()))?;
    if !rt.accessibility_action(&key, action, data) {
        return Err(format!("{} refused {action:?}", c.describe()));
    }
    rt.frame(1.0 / 60.0);
    Ok(())
}

pub fn press(rt: &mut Runtime<UiState>, needle: &str) -> Result<(), String> {
    act(rt, needle, Action::Click, None)
}

pub fn set_text(rt: &mut Runtime<UiState>, needle: &str, text: &str) -> Result<(), String> {
    act(rt, needle, Action::SetValue, Some(ActionData::Value(text.into())))
}

/// Names a whole-word lookup cannot tell apart within one scope: one is the other's words, or
/// two controls share a name (ui-sdk's agent-ready rule 1). Scroll views carry no name.
pub fn clashes(controls: &[Control]) -> Vec<String> {
    let named: Vec<&Control> = controls.iter().filter(|c| c.role != "scroll-view" && !c.name.is_empty()).collect();
    let mut out = Vec::new();
    for (i, a) in named.iter().enumerate() {
        for b in &named[i + 1..] {
            if a.within != b.within {
                continue;
            }
            let (wa, wb) = (words(&a.name), words(&b.name));
            if wa.contains(&wb) || wb.contains(&wa) {
                out.push(format!("{} / {}", a.describe(), b.describe()));
            }
        }
    }
    out
}

/// Controls in one scope with the same name, by name: a reader moving by controls hears the
/// same word for each ("Open, Open, Open"), and a lookup by name cannot pick one. Stricter than
/// [`clashes`], which also counts a name inside another ("Review" in "Review t-0001").
pub fn duplicates(controls: &[Control]) -> Vec<(String, Vec<String>)> {
    let mut by: std::collections::BTreeMap<(Vec<String>, String), Vec<String>> = Default::default();
    for c in controls.iter().filter(|c| c.role != "scroll-view" && !c.name.trim().is_empty()) {
        by.entry((c.within.clone(), words(&c.name))).or_default().push(c.key.clone().unwrap_or_else(|| "<no key>".into()));
    }
    by.into_iter().filter(|(_, keys)| keys.len() > 1).map(|((_, name), keys)| (name.trim().to_owned(), keys)).collect()
}

/// Controls a reader hears no name for, and controls an action cannot reach (no key).
pub fn unnamed(controls: &[Control]) -> Vec<String> {
    controls.iter().filter(|c| c.role != "scroll-view" && (c.name.trim().is_empty() || c.key.is_none())).map(Control::describe).collect()
}

// ---- WAI-ARIA rules a tree shows at rest ---------------------------------------------------------

fn check_listbox_structure(tree: &Value, out: &mut Vec<String>) {
    for l in with_role(tree, "list-box") {
        let opts = with_role(l, "list-box-option");
        if l["name"].as_str().is_none_or(str::is_empty) {
            out.push(format!("listbox {} has no name", label(l)));
        }
        if opts.is_empty() {
            out.push(format!("listbox {} has no options", label(l)));
        }
        if !has_state(l, "multiselectable") && opts.iter().filter(|o| has_state(o, "selected")).count() > 1 {
            out.push(format!("single-select listbox {} has more than one option selected", label(l)));
        }
        for o in opts {
            if o["name"].as_str().is_none_or(str::is_empty) {
                out.push(format!("option {} has no name", label(o)));
            }
        }
    }
}

fn walk_collapsed_disclosures(n: &Value, out: &mut Vec<String>) {
    let acts = str_list(n, "actions");
    if has_state(n, "collapsed") && !acts.iter().any(|a| a == "expand" || a == "click") {
        out.push(format!("{} is collapsed but offers no way to expand", label(n)));
    }
    for c in n["children"].as_array().into_iter().flatten() {
        walk_collapsed_disclosures(c, out);
    }
}

/// The APG rules that hold without pressing anything, for every widget in the tree.
pub fn structure(tree: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for d in with_role(tree, "dialog").into_iter().chain(with_role(tree, "alert-dialog")) {
        if d["name"].as_str().is_none_or(str::is_empty) {
            out.push(format!("dialog {} has no name", label(d)));
        }
    }
    for g in with_role(tree, "radio-group") {
        let radios = with_role(g, "radio-button");
        if g["name"].as_str().is_none_or(str::is_empty) { out.push(format!("radio group {} has no name", label(g))); }
        if radios.is_empty() { out.push(format!("radio group {} has no radios", label(g))); }
        let on = radios.iter().filter(|r| has_state(r, "checked")).count();
        if on > 1 { out.push(format!("radio group {} has {on} radios checked", label(g))); }
        for r in radios {
            if !has_state(r, "checked") && !has_state(r, "unchecked") {
                out.push(format!("radio {} says neither checked nor unchecked", label(r)));
            }
        }
    }
    for t in with_role(tree, "tab-list") {
        let tabs = with_role(t, "tab");
        if tabs.is_empty() { out.push(format!("tab list {} has no tabs", label(t))); }
        let on = tabs.iter().filter(|r| has_state(r, "selected")).count();
        if on != 1 { out.push(format!("tab list {} has {on} tabs selected, not one", label(t))); }
    }
    check_listbox_structure(tree, &mut out);
    for m in with_role(tree, "menu") {
        if with_role(m, "menu-item").is_empty() && with_role(m, "menu-item-check-box").is_empty() && with_role(m, "menu-item-radio").is_empty() {
            out.push(format!("menu {} has no items", label(m)));
        }
    }
    walk_collapsed_disclosures(tree, &mut out);
    out
}

// ---- patterns, pressed --------------------------------------------------------------------------

pub fn key(rt: &mut Runtime<UiState>, k: Key) {
    rt.key(KeyEvent { key: k, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
}

fn settle(rt: &mut Runtime<UiState>) {
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

fn selected_option(rt: &Runtime<UiState>, list: &str) -> Option<String> {
    let tree = rt.accessibility_json();
    with_role(node(&tree, list)?, "list-box-option").into_iter().find(|o| has_state(o, "selected")).and_then(|o| o["key"].as_str().map(str::to_owned))
}

fn check_combobox_field(tree: &Value, field: &str, list: &str, selected_key: Option<&str>, problems: &mut Vec<String>) {
    fn focused_nodes<'a>(n: &'a Value, out: &mut Vec<&'a Value>) {
        if has_state(n, "focused") { out.push(n); }
        for c in n["children"].as_array().into_iter().flatten() { focused_nodes(c, out); }
    }
    let mut fields = Vec::new();
    focused_nodes(tree, &mut fields);
    match fields.as_slice() {
        [f] => {
            if !matches!(f["role"].as_str(), Some("combo-box" | "editable-combo-box")) {
                problems.push(format!("{field}: the focused field is a {:?}, not a combo-box", f["role"]));
            }
            if !has_state(f, "expanded") { problems.push(format!("{field}: the field does not say it is expanded")); }
            if f["controls"].as_array().is_none_or(|c| !c.iter().any(|k| k.as_str() == Some(list))) {
                problems.push(format!("{field}: the field does not name {list} as what it controls"));
            }
            if f["activeDescendant"].is_null() || f["activeDescendant"].as_str() != selected_key {
                problems.push(format!("{field}: the field's active descendant is not the selected option, so a reader never hears it"));
            }
            if f["autoComplete"].is_null() { problems.push(format!("{field}: the field has no autocomplete mode")); }
        }
        _ => problems.push(format!("{} focused fields, not one", fields.len())),
    }
}

/// An open combobox (`list` its listbox; focus in its text field), checked against the APG
/// combobox pattern. The keys pressed leave the popup closed.
pub fn check_combobox(rt: &mut Runtime<UiState>, field: &str, list: &str) -> Vec<String> {
    let tree = rt.accessibility_json();
    let Some(lb) = node(&tree, list) else { return vec![format!("no {list}")] };
    let mut problems = Vec::new();
    if lb["role"].as_str() != Some("list-box") {
        problems.push(format!("{list} is a {:?}, not a list-box", lb["role"]));
    }
    problems.extend(structure(lb));
    let opts = with_role(lb, "list-box-option");
    let selected: Vec<_> = opts.iter().filter(|o| has_state(o, "selected")).collect();
    if selected.len() != 1 {
        problems.push(format!("{} options are selected, not one", selected.len()));
    }
    check_combobox_field(&tree, field, list, selected.first().and_then(|o| o["key"].as_str()), &mut problems);
    let first = opts.first().and_then(|o| o["key"].as_str()).map(str::to_owned);
    let start = selected_option(rt, list);
    key(rt, Key::Down);
    if selected_option(rt, list) == start { problems.push("Down does not move the selection".into()); }
    key(rt, Key::Up);
    if selected_option(rt, list) != start { problems.push("Up does not move the selection back".into()); }
    key(rt, Key::End);
    let at_end = selected_option(rt, list);
    if at_end == start { problems.push("End does not move to the last option".into()); }
    key(rt, Key::Home);
    if at_end != start && selected_option(rt, list) != first { problems.push("Home does not move to the first option".into()); }
    key(rt, Key::Escape);
    settle(rt);
    if node(&rt.accessibility_json(), list).is_some() { problems.push("Escape does not close the listbox".into()); }
    problems
}

/// A modal dialog opened by `open` from the control keyed `trigger` (focused first), checked
/// against the APG dialog pattern: focus moves in, Tab stays in, Escape closes, focus returns.
pub fn check_dialog(rt: &mut Runtime<UiState>, trigger: &str, dialog: &str, open: impl FnOnce(&mut Runtime<UiState>)) -> Vec<String> {
    let mut problems = Vec::new();
    if !rt.accessibility_action(trigger, Action::Focus, None) {
        return vec![format!("{trigger} cannot take focus")];
    }
    rt.frame(1.0 / 60.0);
    open(rt);
    settle(rt);
    let tree = rt.accessibility_json();
    let Some(d) = node(&tree, dialog) else { return vec![format!("no {dialog} after opening it")] };
    if !matches!(d["role"].as_str(), Some("dialog" | "alert-dialog")) {
        problems.push(format!("{dialog} is a {:?}, not a dialog", d["role"]));
    }
    if !has_state(d, "modal") {
        problems.push(format!("{dialog} is not modal"));
    }
    problems.extend(structure(d));
    let inside = |rt: &Runtime<UiState>| {
        let tree = rt.accessibility_json();
        let f = focused(rt);
        node(&tree, dialog).is_some_and(|d| f.as_deref().is_some_and(|k| node(d, k).is_some()))
    };
    if !inside(rt) {
        problems.push(format!("opening {dialog} leaves focus outside it ({:?})", focused(rt)));
    }
    let focusable = {
        let d = node(&tree, dialog).expect("open dialog node in a11y tree");
        snapshot_of(d).len()
    };
    for i in 0..focusable + 2 {
        rt.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
        rt.frame(1.0 / 60.0);
        if !inside(rt) {
            problems.push(format!("Tab {} leaves {dialog} for {:?}", i + 1, focused(rt)));
            break;
        }
    }
    key(rt, Key::Escape);
    settle(rt);
    if node(&rt.accessibility_json(), dialog).is_some() {
        problems.push(format!("Escape does not close {dialog}"));
    } else if focused(rt).as_deref() != Some(trigger) {
        problems.push(format!("closing {dialog} returns focus to {:?}, not {trigger}", focused(rt)));
    }
    problems
}

fn checked_radio(rt: &Runtime<UiState>, group: &str) -> Option<String> {
    let tree = rt.accessibility_json();
    with_role(node(&tree, group)?, "radio-button").into_iter().find(|r| has_state(r, "checked")).and_then(|r| r["key"].as_str().map(str::to_owned))
}

/// A radio group keyed `group`, checked against the APG radio group pattern: arrows move focus
/// and check, wrapping; the group is one Tab stop.
pub fn check_radio_group(rt: &mut Runtime<UiState>, group: &str) -> Vec<String> {
    let tree = rt.accessibility_json();
    let Some(g) = node(&tree, group) else { return vec![format!("no {group}")] };
    let mut problems = structure(g);
    let radios: Vec<String> = with_role(g, "radio-button").iter().filter_map(|r| r["key"].as_str().map(str::to_owned)).collect();
    let Some(start) = checked_radio(rt, group).or_else(|| radios.first().cloned()) else { return problems };
    if !rt.accessibility_action(&start, Action::Focus, None) {
        problems.push(format!("{start} cannot take focus"));
        return problems;
    }
    rt.frame(1.0 / 60.0);
    for (k, name) in [(Key::Right, "Right"), (Key::Down, "Down")] {
        let before = checked_radio(rt, group);
        let at = focused(rt);
        key(rt, k);
        if focused(rt) == at {
            problems.push(format!("{name} does not move focus in {group}"));
        } else if checked_radio(rt, group) == before || checked_radio(rt, group) != focused(rt) {
            problems.push(format!("{name} moves focus but does not check the radio it lands on"));
        }
    }
    key(rt, Key::Left);
    key(rt, Key::Up);
    if checked_radio(rt, group).as_deref() != Some(start.as_str()) && focused(rt).as_deref() != Some(start.as_str()) {
        problems.push(format!("Left and Up do not move back to {start}"));
    }
    // One Tab stop: Tab from a radio leaves the group.
    rt.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
    if focused(rt).is_some_and(|f| radios.contains(&f)) {
        problems.push(format!("Tab moves between radios in {group}: a radio group is one Tab stop"));
    }
    problems
}

/// A disclosure button keyed `button`: it says expanded or collapsed, takes focus, and Space and
/// the AccessKit action each flip it.
pub fn check_disclosure(rt: &mut Runtime<UiState>, button: &str) -> Vec<String> {
    let state = |rt: &Runtime<UiState>| node(&rt.accessibility_json(), button).map(|n| (has_state(n, "expanded"), has_state(n, "collapsed")));
    let mut problems = Vec::new();
    match state(rt) {
        None => return vec![format!("no {button}")],
        Some((false, false)) => return vec![format!("{button} says neither expanded nor collapsed")],
        _ => {}
    }
    if !rt.accessibility_action(button, Action::Focus, None) {
        return vec![format!("{button} cannot take focus")];
    }
    rt.frame(1.0 / 60.0);
    // Space, not Return: on macOS Return goes to the default button, never a focused button
    // (AppKit; Rune's `takes_return`), where the APG's web pattern takes both.
    {
        let (k, name) = (Key::Text(" ".into()), "Space");
        let before = state(rt);
        key(rt, k);
        settle(rt);
        if state(rt) == before {
            problems.push(format!("{name} does not flip {button}"));
        }
    }
    let before = state(rt);
    let action = if before.is_some_and(|(open, _)| open) { Action::Collapse } else { Action::Expand };
    if !rt.accessibility_action(button, action, None) && !rt.accessibility_action(button, Action::Click, None) {
        problems.push(format!("{button} refuses {action:?} and Click"));
    }
    settle(rt);
    if state(rt) == before {
        problems.push(format!("{action:?} does not flip {button}"));
    }
    problems
}
