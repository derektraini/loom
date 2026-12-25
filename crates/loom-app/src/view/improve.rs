//! Native prompt improvement ("Depth Slip", Option A from t-0329):
//! - 24×24 pt trailing `theme::icon_button` beside Send in Coordinator and Thread composers (`⇧⌘P`).
//! - Non-blocking recessed Depth Slip (`theme::log_well` + 1 pt dashed `border_strong`, matching
//!   `btw_card`) docked above `composer-header` / `thread-composer-header`.

use crate::compose::Target;
use crate::state::{ImproveApply, ImproveSlip, UiState};
use crate::theme;
use crate::trunc;
use loom_core::improve::{ImprovePhase, ReceiptState, ToolReceipt};
use rune::{El, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButtonVariant, Kit};

fn key_prefix(target: Target) -> &'static str {
    match target {
        Target::Coordinator => "improve",
        Target::Thread => "thread-improve",
    }
}

/// 24×24 pt trailing prompt-improvement icon button placed immediately beside Send.
pub fn improve_button(s: &UiState, k: &Kit, target: Target, paused: bool) -> El {
    let slip = s.improve_slip(target);
    let running = slip.is_some_and(ImproveSlip::is_running);
    let ready = slip.is_some_and(|i| matches!(i.phase, ImprovePhase::Ready { .. }));
    let has_text = !s.draft(target).text.trim().is_empty() || !s.draft_pastes(target).is_empty();
    let key = match target {
        Target::Coordinator => "composer-improve",
        Target::Thread => "thread-composer-improve",
    };
    let help = if paused {
        "Paused: resume the project to improve prompts"
    } else if running {
        "Cancel prompt improvement (Esc)"
    } else if has_text {
        "Improve prompt with repo context (⇧⌘P)"
    } else {
        "Type a prompt to improve (⇧⌘P) · or /better to deepen the current task"
    };
    let variant = if running || ready { IconButtonVariant::Neutral } else { IconButtonVariant::GhostMuted };
    let disabled = paused || (!running && !has_text);
    theme::icon_button(k, &theme::IMPROVE, "Improve prompt")
        .variant(variant)
        .control_size(theme::rhythm(s.density()).composer_btn_size)
        .disabled(disabled)
        .help(help)
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            tx.instant();
            if s.improve_slip(target).is_some_and(ImproveSlip::is_running) {
                s.dismiss_improve(target);
                tx.focus(target.input(), false);
            } else {
                s.start_improve(target, None);
            }
        })
        .build()
        .key(key)
}

fn dismiss_to_composer(target: Target) -> impl Fn(&mut UiState, &mut Tx) + 'static {
    move |s: &mut UiState, tx: &mut Tx| {
        tx.instant();
        s.dismiss_improve(target);
        tx.focus(target.input(), false);
    }
}

fn esc_cap(k: &Kit, key: String) -> El {
    row()
        .key(key)
        .px(5.0)
        .h(18.0)
        .center_y()
        .radius(2.0)
        .border(1.0, k.c.border_base)
        .a11y_hidden()
        .child(text("Esc").font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted).nowrap())
}

fn slip_divider(k: &Kit, key: String) -> El {
    rune::el().key(key).w_full().h(1.0).fill(k.c.border_weak).a11y_hidden()
}

fn receipts_row(k: &Kit, p: &str, receipts: &[ToolReceipt], tool_count: usize, no_clobber: bool) -> El {
    let mut r = row().key(format!("{p}-receipts")).w_full().gap(8.0).flex_wrap().center_y();
    for (i, item) in receipts.iter().enumerate() {
        let (mark, mark_ink) = match item.state {
            ReceiptState::Ok => ("✓", k.c.success.icon),
            ReceiptState::Error => ("✗", k.c.danger.icon),
            ReceiptState::Running => ("·", k.c.text_accent),
        };
        let label = format!("{} {}", item.tool, item.detail);
        r = r.child(
            row()
                .key(format!("{p}-rcpt:{i}"))
                .max_w_full()
                .min_w(0.0)
                .gap(4.0)
                .center_y()
                .child(text(mark).font(theme::mono(k.ty.text_xsmall)).color(mark_ink).nowrap())
                .child(crate::trunc::end(text(label.clone()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint), label).shrink().min_w(0.0)),
        );
    }
    if tool_count > 0 {
        r = r.child(
            text(loom_core::words::plural(tool_count, "tool"))
                .key(format!("{p}-tool-count"))
                .font(theme::mono(k.ty.text_xsmall))
                .color(k.c.text_faint)
                .nowrap(),
        );
    }
    let tail = if no_clobber {
        text("You kept typing. Will ask before replacing.")
            .key(format!("{p}-noclobber-note"))
            .font(k.ty.text_xsmall_medium)
            .color(k.c.warning.icon)
            .nowrap()
    } else {
        text("Composer stays live")
            .key(format!("{p}-live-note"))
            .font(k.ty.text_xsmall)
            .color(k.c.text_faint)
            .nowrap()
    };
    r.child(tail)
}

fn running_slip(s: &UiState, k: &Kit, target: Target, slip: &ImproveSlip) -> El {
    let ImprovePhase::Running { phase, elapsed_secs, tool_count, receipts } = &slip.phase else { return col() };
    let p = key_prefix(target);
    let tag_ink = k.c.text_accent;
    let status = format!("{phase} · read-only");
    let cancel_btn = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Cancel prompt improvement (Esc)")
        .on_press(dismiss_to_composer(target))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("{p}-cancel"));
    let head = row()
        .key(format!("{p}-header"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(theme::pill(k, "Improving", tag_ink).key(format!("{p}-pill")))
        .child(trunc::end(text(status.clone()).key(format!("{p}-status")).font(k.ty.text_xsmall).color(k.c.text_muted), status).grow(1.0).shrink().min_w(0.0))
        .child(text(format!("{elapsed_secs}s")).key(format!("{p}-elapsed")).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint).nowrap())
        .child(esc_cap(k, format!("{p}-esc")))
        .child(cancel_btn);
    col()
        .w_full()
        .gap(8.0)
        .child(head)
        .child(crate::scope::btw_bar(s, k).key(format!("{p}-scope")))
        .child(receipts_row(k, p, receipts, *tool_count, slip.apply == ImproveApply::NoClobber))
}

fn findings_section(k: &Kit, p: &str, findings: &[String]) -> El {
    let mut list = col().key(format!("{p}-findings")).w_full().gap(5.0);
    for (i, item) in findings.iter().enumerate() {
        list = list.child(
            row()
                .key(format!("{p}-finding:{i}"))
                .w_full()
                .gap(8.0)
                .items_start()
                .child(text(format!("{}", i + 1)).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_accent).nowrap())
                .child(text(item.clone()).font(k.ty.caption()).color(k.c.text_muted).wrap().grow(1.0).shrink().min_w(0.0)),
        );
    }
    list
}

fn diff_section(k: &Kit, p: &str, original: &str, improved: &str) -> El {
    let before = if original.trim().is_empty() { "(empty draft · deepened active task)".to_owned() } else { format!("- {}", original.trim()) };
    let after = format!("+ {}", improved.trim());
    let del_box = row()
        .key(format!("{p}-diff-before"))
        .w_full()
        .px(8.0)
        .py(5.0)
        .radius(k.radius.sm)
        .fill(k.c.danger.icon.alpha(0.11))
        .child(text(before).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted).wrap().grow(1.0).shrink().min_w(0.0));
    let add_box = row()
        .key(format!("{p}-diff-after"))
        .w_full()
        .px(8.0)
        .py(5.0)
        .radius(k.radius.sm)
        .fill(k.c.success.icon.alpha(0.11))
        .child(text(after).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_base).wrap().grow(1.0).shrink().min_w(0.0));
    col()
        .key(format!("{p}-diff"))
        .w_full()
        .max_h(160.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(theme::SCROLL_FADE)
        .gap(4.0)
        .child(del_box)
        .child(add_box)
}

fn ready_apply_controls(k: &Kit, target: Target, apply: ImproveApply) -> El {
    let p = key_prefix(target);
    let dismiss = Button::new("Dismiss").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Dismiss Depth Slip and keep composer draft (Esc)").on_press(dismiss_to_composer(target)).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("{p}-dismiss"));
    if apply == ImproveApply::NoClobber {
        let replace = Button::new("Replace draft").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Replace your composer draft with the improved prompt").on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.apply_improve_replace(target); tx.focus(target.input(), false); }).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("{p}-replace"));
        let append = Button::new("Append").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Append the improved prompt below your current draft").on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.apply_improve_append(target); tx.focus(target.input(), false); }).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("{p}-append"));
        row().gap(4.0).center_y().child(replace).child(append).child(dismiss)
    } else {
        let undo = Button::new("Undo rewrite").variant(ButtonVariant::Outline).control_size(ControlSize::Regular).help("Restore your exact original draft verbatim").on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.undo_improve(target); tx.focus(target.input(), false); }).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("{p}-undo"));
        row().gap(4.0).center_y().child(undo).child(dismiss)
    }
}

fn ready_actions(k: &Kit, target: Target, slip: &ImproveSlip, findings_len: usize) -> El {
    let p = key_prefix(target);
    let findings_toggle = (findings_len > 0).then(|| {
        let lbl = if slip.disclosure.findings {
            format!("Hide {}", loom_core::words::plural(findings_len, "finding"))
        } else {
            format!("Show {}", loom_core::words::plural(findings_len, "finding"))
        };
        Button::new(lbl).variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Toggle the 4 Depth findings").on_press(move |s: &mut UiState| s.toggle_improve_findings(target)).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("{p}-toggle-findings"))
    });
    let diff_lbl = if slip.disclosure.diff { "Hide diff" } else { "Before / After" };
    let diff_toggle = Button::new(diff_lbl).variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).help("Compare your original draft against the improved prompt").on_press(move |s: &mut UiState| s.toggle_improve_diff(target)).build(k).press_scale(theme::motion::PRESS_SCALE).key(format!("{p}-toggle-diff"));
    row()
        .key(format!("{p}-actions"))
        .w_full()
        .gap(6.0)
        .center_y()
        .children(findings_toggle)
        .child(diff_toggle)
        .child(spacer())
        .child(ready_apply_controls(k, target, slip.apply))
}

fn ready_slip(k: &Kit, target: Target, slip: &ImproveSlip, improved: &str, findings: &[String], elapsed_secs: u64, tool_count: usize) -> El {
    let p = key_prefix(target);
    let tag_ink = k.c.success.icon;
    let status = if slip.apply == ImproveApply::NoClobber {
        "Ready · your draft changed while researching"
    } else {
        "In composer · review and press Enter to send"
    };
    let meta = if tool_count > 0 {
        format!("{elapsed_secs}s · {}", loom_core::words::plural(tool_count, "tool"))
    } else {
        format!("{elapsed_secs}s")
    };
    let head = row()
        .key(format!("{p}-header"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(theme::pill(k, "Improved", tag_ink).key(format!("{p}-pill")))
        .child(trunc::end(text(status).key(format!("{p}-status")).font(k.ty.text_xsmall).color(k.c.text_muted), status).grow(1.0).shrink().min_w(0.0))
        .child(text(meta).key(format!("{p}-meta")).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint).nowrap())
        .child(esc_cap(k, format!("{p}-esc")));
    let mut body = col().w_full().gap(8.0).child(head);
    if slip.disclosure.findings && !findings.is_empty() {
        body = body.child(slip_divider(k, format!("{p}-findings-div"))).child(findings_section(k, p, findings));
    }
    if slip.disclosure.diff {
        body = body.child(slip_divider(k, format!("{p}-diff-div"))).child(diff_section(k, p, &slip.original, improved));
    }
    body.child(slip_divider(k, format!("{p}-actions-div"))).child(ready_actions(k, target, slip, findings.len()))
}

fn failed_slip(k: &Kit, target: Target, error: &str) -> El {
    let p = key_prefix(target);
    let tag_ink = k.c.danger.icon;
    let status = format!("{error} · Your original draft is untouched.");
    let head = row()
        .key(format!("{p}-header"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(theme::pill(k, "Failed", tag_ink).key(format!("{p}-pill")))
        .child(trunc::end(text(status.clone()).key(format!("{p}-error")).font(k.ty.text_xsmall).color(k.c.danger.icon), status).grow(1.0).shrink().min_w(0.0))
        .child(esc_cap(k, format!("{p}-esc")));
    let retry = Button::new("Retry")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .help("Retry prompt improvement with the same draft")
        .on_press(move |s: &mut UiState| s.retry_improve(target))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("{p}-retry"));
    let dismiss = Button::new("Dismiss")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Dismiss error (Esc)")
        .on_press(dismiss_to_composer(target))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("{p}-dismiss"));
    let note = "Read-only helper stopped cleanly. No files changed.";
    let actions = row()
        .key(format!("{p}-actions"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(trunc::end(text(note).font(k.ty.text_xsmall).color(k.c.text_faint), note).grow(1.0).shrink().min_w(0.0))
        .child(retry)
        .child(dismiss);
    col().w_full().gap(8.0).child(head).child(actions)
}

/// Non-blocking recessed Depth Slip (`theme::log_well` + 1 pt dashed `border_strong`, matching `btw_card`)
/// docked above `composer-header` / `thread-composer-header`.
pub fn depth_slip(s: &UiState, k: &Kit, target: Target, slip: &ImproveSlip) -> El {
    let p = key_prefix(target);
    let label = match &slip.phase {
        ImprovePhase::Running { .. } => "Improving prompt",
        ImprovePhase::Ready { .. } => "Improved prompt ready",
        ImprovePhase::Failed { .. } => "Prompt improvement failed",
        ImprovePhase::Cleared => "Prompt improvement",
    };
    let content = match &slip.phase {
        ImprovePhase::Running { .. } => running_slip(s, k, target, slip),
        ImprovePhase::Ready { improved, findings, elapsed_secs, tool_count } => {
            ready_slip(k, target, slip, improved, findings, *elapsed_secs, *tool_count)
        }
        ImprovePhase::Failed { error } => failed_slip(k, target, error),
        ImprovePhase::Cleared => col(),
    };
    col()
        .key(format!("{p}-slip"))
        .w_full()
        .radius(k.radius.lg)
        .clip_rounded(k.radius.lg)
        .fill(theme::log_well(k))
        .border(1.0, k.c.border_strong)
        .border_dash(4.0, 3.0)
        .px(theme::CARD_PAD)
        .py(10.0)
        .role("region")
        .label(label)
        .child(content)
}
