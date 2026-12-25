//! Every dialog and toast close button is an icon-only control, so it has a tooltip, as every
//! other icon-only control in Loom does (DESIGN.md, Buttons: Icon-only).

mod common;
use common::*;
use rune::{Key, KeyEvent, Mods};
use serde_json::json;

fn close_help(rt: &rune::Runtime<loom_app::state::UiState>, within: &str) -> Option<String> {
    rt.elements().into_iter().find(|e| e.key.as_deref() == Some("close") && e.path.split('/').any(|seg| seg == within)).and_then(|e| e.help)
}

#[test]
fn dialog_and_toast_close_buttons_say_what_they_do() {
    let f = Fake::new("close-tooltips", json!([]));
    let mut rt = f.boot();

    // A dialog: the close button sits in its header, says "Close", and closes it; so does Escape.
    click(&mut rt, "sidebar-new");
    pump_until(&mut rt, 5.0, "the dialog", |rt| has(rt, "new-project-dialog"));
    assert_eq!(close_help(&rt, "new-project-dialog").as_deref(), Some("Close"));
    assert!(inside(&rt, "header", "close"), "the close button is in the header");
    click(&mut rt, "close");
    pump_until(&mut rt, 5.0, "closed by its button", |rt| !rt.state.new_project.open);
    click(&mut rt, "sidebar-new");
    pump_until(&mut rt, 5.0, "the dialog again", |rt| has(rt, "new-project-dialog") && rt.state.new_project.open);
    rt.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
    pump_until(&mut rt, 5.0, "closed by Escape", |rt| !rt.state.new_project.open);

    // A toast: its close button says "Dismiss" and removes it.
    rt.update(|s, _| s.toast("Saved to memory."));
    pump_until(&mut rt, 5.0, "the toast", |rt| rt.elements().iter().any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("toast:"))));
    let id = rt.state.toasts[0].id;
    let toast = format!("toast:{id}");
    assert_eq!(close_help(&rt, &toast).as_deref(), Some("Dismiss"));
    let close = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("close") && e.path.split('/').any(|seg| seg == toast)).expect("the toast's close button");
    assert!(close.rect[2] >= 24.0 - 0.5 && close.rect[3] >= 24.0 - 0.5, "a 24 pt hit target: {:?}", close.rect);
    click(&mut rt, "close");
    pump_until(&mut rt, 5.0, "dismissed", |rt| rt.state.toasts.is_empty());
    loom_app::bridge::shutdown(&mut rt.state);
}
