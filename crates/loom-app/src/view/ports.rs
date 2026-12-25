//! Per-thread and terminal listening-ports chip and Floating popover.
//!
//! Pure UI over `UiState::ports`; zero filesystem or process imports.

use crate::state::{Confirm, UiState};
use crate::theme;
use crate::trunc;
use loom_core::procs::ListeningPort;
use rune::{Align, El, ScrollSpec, Side, Tx, col, el, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

/// Menu key for one listening-ports popover anchored to `anchor_key`.
pub fn popover_menu_key(anchor_key: &str) -> String {
    format!("ports-popover:{anchor_key}")
}

/// Compact chip text: `:3010` for one port, `N ports` for multiple.
pub fn chip_label(ports: &[ListeningPort]) -> Option<String> {
    match ports {
        [] => None,
        [one] => Some(format!(":{}", one.port)),
        many => Some(format!("{} ports", many.len())),
    }
}

/// Shared listening-ports chip and Floating popover for `view/terminal.rs` and `view/thread.rs`.
/// Returns `None` when zero ports listen in `scope_key` (zero resting noise).
pub fn chip_and_popover(
    s: &UiState,
    k: &Kit,
    anchor_key: &'static str,
    scope_key: &str,
    port_offset: Option<u32>,
    layer: &mut Vec<El>,
) -> Option<El> {
    let ports = s.ports.for_scope(scope_key);
    let label = chip_label(ports)?;
    let num_ink = theme::value_inks(k).number;
    let mkey = popover_menu_key(anchor_key);
    let open = s.open_menu.as_deref() == Some(mkey.as_str());
    let mono = theme::mono(k.ty.text_xsmall);
    let a11y_label = match ports {
        [one] => format!("Listening port {}", one.port),
        many => format!("{} listening ports", many.len()),
    };
    let help = match ports {
        [one] => match &one.label {
            Some(l) => format!("{l} on :{} · Show listening ports", one.port),
            None => format!("{} on :{} · Show listening ports", one.process, one.port),
        },
        many => format!("{} listening ports · Press to open or stop", many.len()),
    };

    let trigger = row()
        .key(anchor_key)
        .h(24.0)
        .px(7.0)
        .gap(5.0)
        .center_y()
        .radius(k.radius.md)
        .fill(k.c.layer_02)
        .role("button")
        .label(a11y_label)
        .help(help)
        .has_popup(rune::HasPopup::Dialog)
        .expanded(open)
        .focusable(true)
        .child(text(label).font(mono).color(num_ink).nowrap());

    let chip = k.interactive(trigger).press_scale(theme::motion::PRESS_SCALE).on_press(move |s: &mut UiState| {
        s.open_menu = if s.open_menu.as_deref() == Some(mkey.as_str()) { None } else { Some(mkey.clone()) };
    });

    if open {
        layer.push(popover(s, k, anchor_key, ports, port_offset));
    }

    Some(chip)
}

/// Inline listening-port row with Open and Stop actions, shared by `ports-popover` and
/// `thread-details-popover`.
pub(super) fn inline_row(s: &UiState, k: &Kit, i: usize, p: &ListeningPort) -> El {
    port_row(s, k, i, p)
}

fn port_open_btn(k: &Kit, i: usize, p: &ListeningPort, primary: &str) -> El {
    let url = format!("http://127.0.0.1:{}", p.port);
    let open_url = url.clone();
    Button::new("Open")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .help(format!("Open {url} in browser"))
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            s.open_menu = None;
            if tx.open_url(&open_url).is_err() {
                tx.copy(open_url.clone());
                s.toast(format!("Could not open the browser. Copied {open_url}."));
            }
        })
        .build(k)
        .label(format!("Open {primary} on port {}", p.port))
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("ports-open:{i}"))
}

fn port_stop_btn(s: &UiState, k: &Kit, i: usize, p: &ListeningPort, proc_name: &str) -> El {
    let can_stop = p.start_time.is_some() && !s.ports.stop_inflight && p.pid > 1;
    let stop_label = format!("Stop {proc_name} on port {}", p.port);
    let stop_help = if p.start_time.is_none() {
        "Process start time is unavailable. Cannot stop safely.".to_owned()
    } else if s.ports.stop_inflight {
        "Stopping another process…".to_owned()
    } else {
        format!("Stop {proc_name} (pid {}) on :{}", p.pid, p.port)
    };
    let (pid, port, start, pname) = (p.pid, p.port, p.start_time, proc_name.to_owned());
    theme::icon_button(k, &theme::STOP, stop_label)
        .row()
        .help(stop_help)
        .disabled(!can_stop)
        .on_press(move |s: &mut UiState| {
            if let Some((start_tvsec, start_tvusec)) = start {
                s.open_menu = None;
                s.confirm = Some(Confirm::StopPortProcess { pid, start_tvsec, start_tvusec, port, process: pname.clone() });
            }
        })
        .build()
        .key(format!("ports-stop:{i}"))
}

fn port_row(s: &UiState, k: &Kit, i: usize, p: &ListeningPort) -> El {
    let num_ink = theme::value_inks(k).number;
    let mono = theme::mono(k.ty.text_xsmall);
    let primary = p.label.clone().unwrap_or_else(|| if p.process.is_empty() { "Process".to_owned() } else { p.process.clone() });
    let proc_name = if p.process.is_empty() { "process" } else { p.process.as_str() };
    let sub = format!("{proc_name} · pid {}", p.pid);
    let port_col = text(format!(":{}", p.port)).font(mono).color(num_ink).nowrap();
    let meta = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(1.0)
        .child(trunc::end(text(primary.clone()).font(k.ty.ui).color(k.c.text_base).nowrap(), primary.clone()).shrink().min_w(0.0))
        .child(trunc::end(theme::tech(k, sub.clone()).nowrap(), sub).shrink().min_w(0.0));
    let row_fill = if k.dark { k.c.layer_01 } else { k.c.page };
    row()
        .key(format!("ports-row:{i}"))
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.md)
        .fill(row_fill)
        .role("listitem")
        .label(format!("Port {}, {proc_name}, pid {}", p.port, p.pid))
        .child(port_col)
        .child(meta)
        .child(port_open_btn(k, i, p, &primary))
        .child(port_stop_btn(s, k, i, p, proc_name))
}

fn popover(s: &UiState, k: &Kit, anchor_key: &'static str, ports: &[ListeningPort], port_offset: Option<u32>) -> El {
    let mut head = row()
        .key("ports-popover-head")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text("Listening ports").font(k.ty.ui_medium).color(k.c.text_base).nowrap());
    if let Some(off) = port_offset {
        head = head.child(
            el()
                .key("ports-popover-offset")
                .px(6.0)
                .py(1.0)
                .radius(k.radius.sm)
                .fill(k.c.layer_02)
                .child(theme::tech(k, format!("offset +{off}")).nowrap()),
        );
    }
    let refresh = theme::icon_button(k, &theme::REBUILD, "Refresh listening ports")
        .row()
        .on_press(crate::ports::refresh_now)
        .build()
        .key("ports-popover-refresh");
    head = head.child(spacer()).child(refresh);

    let mut list = col().key("ports-popover-list").w_full().gap(6.0).role("list").label("Listening ports");
    for (i, p) in ports.iter().enumerate() {
        list = list.child(port_row(s, k, i, p));
    }

    let scroll = k.scroll_bar(
        col()
            .w_full()
            .max_h(260.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(theme::SCROLL_FADE)
            .child(list),
    );

    let panel = col()
        .key("ports-popover")
        .w(340.0)
        .padding(12.0)
        .gap(10.0)
        .radius(k.radius.lg)
        .fill(k.c.surface_raised)
        .clip_rounded(k.radius.lg)
        .role("dialog")
        .label("Listening ports")
        .modal(true, |s: &mut UiState| s.open_menu = None)
        .focus_return(anchor_key)
        .anchored_fit(anchor_key, Side::Bottom, Align::End, 6.0)
        .anchored_in("main-pane")
        .origin(1.0, 0.0)
        .child(head)
        .child(scroll);

    theme::motion::appear(k.elevate(panel, &k.elevation.floating), theme::motion::POPOVER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_label_hides_zero_and_formats_single_or_many() {
        assert_eq!(chip_label(&[]), None);
        let one = ListeningPort { port: 3010, pid: 42, start_time: Some((1, 2)), process: "node".into(), label: Some("Web".into()), from_terminal: true };
        assert_eq!(chip_label(std::slice::from_ref(&one)).as_deref(), Some(":3010"));
        let two = ListeningPort { port: 8090, pid: 43, start_time: Some((1, 3)), process: "python3".into(), label: Some("API".into()), from_terminal: false };
        assert_eq!(chip_label(&[one, two]).as_deref(), Some("2 ports"));
    }

    #[test]
    fn chip_and_popover_renders_for_synthetic_ports() {
        let mut s = UiState::blank();
        let k = theme::kit(true);
        let mut layer = Vec::new();
        assert!(chip_and_popover(&s, &k, "thread-ports", "thread:demo:t-0001", Some(10), &mut layer).is_none());
        assert!(layer.is_empty());

        s.ports.ports_by_scope.insert(
            "thread:demo:t-0001".into(),
            vec![ListeningPort { port: 3010, pid: 1234, start_time: Some((100, 200)), process: "node".into(), label: Some("Web".into()), from_terminal: true }],
        );
        assert!(chip_and_popover(&s, &k, "thread-ports", "thread:demo:t-0001", Some(10), &mut layer).is_some());
        assert!(layer.is_empty(), "popover stays closed until menu key is set");

        s.open_menu = Some(popover_menu_key("thread-ports"));
        assert!(chip_and_popover(&s, &k, "thread-ports", "thread:demo:t-0001", Some(10), &mut layer).is_some());
        assert_eq!(layer.len(), 1, "popover pushed into overlay layer when open");
    }

    #[test]
    fn confirm_stop_port_process_opens_and_cancels_cleanly() {
        let mut s = UiState::blank();
        s.confirm = Some(Confirm::StopPortProcess {
            pid: 4321,
            start_tvsec: 1700000000,
            start_tvusec: 55,
            port: 3010,
            process: "node".into(),
        });
        assert_eq!(crate::layers::top_layer(&s), Some(crate::layers::Layer::Confirm));
        assert!(crate::layers::has_blocking_modal(&s));
        let mut tx = rune::Tx::default();
        assert!(crate::layers::dismiss_top(&mut s, &mut tx));
        assert!(s.confirm.is_none());
        assert!(!crate::layers::has_blocking_modal(&s));
    }
}
