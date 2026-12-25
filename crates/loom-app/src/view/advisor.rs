//! Calm, collapsible Advisor receipt shared by the Thread and Review surfaces.
//!
//! Renders one quiet line at rest (clean reviews collapse to a green checkmark; reviews with
//! findings show their count and how many escalated into Safeguards). Clicking toggles the
//! full finding list in place without adding agent-to-agent transcript noise. On Review, findings
//! can be stepped through directly in the diff with per-finding `Fix this` dispatch.

use crate::state::UiState;
use crate::theme;
use crate::trunc;
use loom_core::advisor::{AdvisorRecord, Finding, ReviewStatus, Severity, Verdict};
use loom_core::model::StateKind;
use rune::{El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

/// Shared per-finding `Fix this` (or quiet `Sent`) action button for Review receipt rows and the
/// inline diff walkthrough card. Always uses `Outline` (or disabled `Ghost` once sent) — never
/// `Contrast`, honoring DESIGN.md's One Filled Button Rule.
pub fn fix_button(
    s: &UiState,
    k: &Kit,
    tid: &str,
    idx: usize,
    f: &Finding,
    key_prefix: &str,
    label_ctx: &str,
) -> El {
    let sent = s.review.as_ref().is_some_and(|r| r.tid == tid && r.sent_findings.contains(&idx));
    let key = format!("{key_prefix}:{idx}");
    if sent {
        return Button::new("Sent")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(true)
            .help("Already sent to this thread")
            .build(k)
            .label(format!("Finding {} sent ({label_ctx}): {}", idx + 1, f.title))
            .key(key);
    }
    let t = s.thread(tid);
    let is_merged = t.is_some_and(super::review::merged);
    let kind = t.map_or(StateKind::Idle, |tm| tm.state.kind());
    let disabled = is_merged || matches!(kind, StateKind::Working | StateKind::Landing);
    let help = if is_merged {
        "This thread is already merged"
    } else if kind == StateKind::Landing {
        "Wait for merge to finish"
    } else if kind == StateKind::Working {
        "Wait for this thread to finish its current turn"
    } else {
        "Send a scoped prompt to this thread to fix only this finding"
    };
    let (sl, th) = (s.current.clone().unwrap_or_default(), tid.to_owned());
    Button::new("Fix this")
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .disabled(disabled)
        .help(help)
        .on_press(move |s: &mut UiState| s.send_advisor_fix(&sl, &th, idx))
        .build(k)
        .label(format!("Fix finding {} ({label_ctx}): {}", idx + 1, f.title))
        .press_scale(theme::motion::PRESS_SCALE)
        .key(key)
}

fn receipt_lead_mark(s: &UiState, k: &Kit, rec: &AdvisorRecord, prefix: &str) -> El {
    match rec.status {
        ReviewStatus::Running => crate::dither::live(s, k.c.text_muted, k.c.text_accent)
            .key(format!("{prefix}-advisor-busy")),
        ReviewStatus::Failed => rune::icon(&theme::WARN, 14.0).color(k.c.text_muted).a11y_hidden(),
        ReviewStatus::Done => match rec.verdict {
            Verdict::Clean if rec.findings.is_empty() => {
                rune::icon(&theme::STEP_DONE, 14.0).color(k.c.success.icon).a11y_hidden()
            }
            Verdict::Clean | Verdict::Findings if rec.has_escalated() => {
                rune::icon(&theme::WARN, 14.0).color(k.c.warning.icon).a11y_hidden()
            }
            Verdict::Clean | Verdict::Findings => rune::icon(&rune_kit::glyphs::EYE, 14.0).color(k.c.text_muted).a11y_hidden(),
        },
    }
}

fn receipt_meta(rec: &AdvisorRecord) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !rec.model.is_empty() {
        parts.push(loom_engine::model_display(&rec.provider, &rec.model));
    }
    if let Some(c) = rec.cost_usd {
        parts.push(format!("${c:.2}"));
    }
    parts.join(" · ")
}

fn review_walk_controls(k: &Kit, total: usize, active_step: Option<usize>) -> El {
    if let Some(idx) = active_step {
        row()
            .gap(4.0)
            .center_y()
            .pr(theme::CARD_PAD)
            .child(
                text(format!("{} / {total}", idx + 1))
                    .font(k.ty.text_xsmall)
                    .color(k.c.text_faint)
                    .nowrap()
                    .key("review-advisor-progress"),
            )
            .child(
                Button::new("Prev")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .disabled(total <= 1)
                    .help("Previous Advisor finding")
                    .on_press(|s: &mut UiState, tx: &mut Tx| s.step_advisor_delta(-1, tx))
                    .build(k)
                    .label("Previous advisor finding")
                    .press_scale(theme::motion::PRESS_SCALE)
                    .key("review-advisor-prev"),
            )
            .child(Button::new("Next").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).disabled(total <= 1).help("Next Advisor finding").on_press(|s: &mut UiState, tx: &mut Tx| s.step_advisor_delta(1, tx)).build(k).label("Next advisor finding").press_scale(theme::motion::PRESS_SCALE).key("review-advisor-next"))
            .child(Button::new("Exit").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).help("Exit Advisor walkthrough").on_press(|s: &mut UiState| s.close_advisor_walkthrough()).build(k).label("Exit advisor walkthrough").press_scale(theme::motion::PRESS_SCALE).key("review-advisor-exit"))
    } else {
        row().pr(theme::CARD_PAD).center_y().child(
            Button::new("Walk through")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Small)
                .help("Expand and step through Advisor findings")
                .on_press(|s: &mut UiState, tx: &mut Tx| s.step_advisor_finding(0, tx))
                .build(k)
                .label("Walk through advisor findings")
                .press_scale(theme::motion::PRESS_SCALE)
                .key("review-advisor-walk"),
        )
    }
}

fn receipt_toggle(s: &UiState, k: &Kit, rec: &AdvisorRecord, prefix: &str, open_key: &str, summary: String, in_review: bool) -> El {
    let open = s.advisor_open.contains(open_key);
    let expandable = rec.status != ReviewStatus::Running;
    let summary_ink = match rec.status {
        ReviewStatus::Done if rec.has_escalated() => k.c.text_base,
        ReviewStatus::Running | ReviewStatus::Done | ReviewStatus::Failed => k.c.text_muted,
    };
    let meta = receipt_meta(rec);
    let mut toggle_row = row()
        .min_h(28.0)
        .pl(theme::CARD_PAD)
        .pr(if in_review { 4.0 } else { theme::CARD_PAD })
        .py(6.0)
        .gap(8.0)
        .center_y()
        .child(receipt_lead_mark(s, k, rec, prefix))
        .child(
            trunc::end(text(summary.clone()).font(k.ty.caption()).color(summary_ink).nowrap(), summary.clone())
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if !meta.is_empty() {
        toggle_row = toggle_row.child(text(meta).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap());
    }
    if expandable {
        let chev = if open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON };
        toggle_row = toggle_row.child(rune::icon(chev, 12.0).color(k.c.text_faint).a11y_hidden());
        let (toggle_key, el_key) = (open_key.to_owned(), format!("{prefix}-advisor-toggle"));
        k.interactive(toggle_row.key(el_key.clone()).role("button").label(summary).help(if open { "Hide advisor findings" } else { "Show advisor findings" }).focusable(true))
            .on_press(move |s: &mut UiState, tx: &mut Tx| {
                tx.keep_on_screen(el_key.clone());
                if !s.advisor_open.remove(&toggle_key) { s.advisor_open.insert(toggle_key.clone()); }
            })
    } else {
        toggle_row.key(format!("{prefix}-advisor-toggle")).role("status").label(summary)
    }
}

/// One calm collapsible receipt line for a thread's latest pre-land Advisor review.
/// Returns `None` when the thread has no Advisor review yet.
pub fn receipt_line(s: &UiState, k: &Kit, tid: &str, head: Option<&str>, prefix: &str) -> Option<El> {
    let rec = s.advisor(tid)?;
    let open_key = format!("{prefix}:{tid}");
    let open = s.advisor_open.contains(&open_key);
    let summary = rec.receipt_line(head);
    let expandable = rec.status != ReviewStatus::Running;
    let in_review = prefix == "review" && rec.status == ReviewStatus::Done && !rec.findings.is_empty();
    let active_step = in_review.then(|| s.review.as_ref().filter(|r| r.tid == tid).and_then(|r| r.advisor_step)).flatten();
    let toggle = receipt_toggle(s, k, rec, prefix, &open_key, summary, in_review);
    let header = if in_review {
        row()
            .w_full()
            .center_y()
            .gap(4.0)
            .child(toggle.grow(1.0).shrink().min_w(0.0))
            .child(review_walk_controls(k, rec.findings.len(), active_step))
    } else {
        toggle.w_full()
    };
    let mut card = theme::lifted_card(k).key(format!("{prefix}-advisor-receipt")).w_full().child(header);
    if expandable && open {
        card = card.child(details(s, k, tid, rec, prefix, in_review, active_step));
    } else if in_review && let Some(idx) = active_step && s.finding_place(idx).is_none() && let Some(f) = rec.findings.get(idx) {
        card = card.child(col().key(format!("{prefix}-advisor-details")).w_full().px(theme::CARD_PAD).pt(8.0).pb(10.0).border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).child(finding_row(s, k, tid, f, idx, prefix, Some(true))));
    }
    Some(card)
}

fn details(
    s: &UiState,
    k: &Kit,
    tid: &str,
    rec: &AdvisorRecord,
    prefix: &str,
    in_review: bool,
    active_step: Option<usize>,
) -> El {
    let mut box_el = col()
        .key(format!("{prefix}-advisor-details"))
        .w_full()
        .px(theme::CARD_PAD)
        .pt(8.0)
        .pb(10.0)
        .gap(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak);

    if rec.status == ReviewStatus::Failed {
        let why = rec.error.as_deref().unwrap_or("The review ended without a result.");
        return box_el.child(text(why.to_owned()).font(k.ty.caption()).color(k.c.text_muted).wrap());
    }

    if !rec.rules.is_empty() {
        let checked = format!("Checked against {}", rec.rules.join(", "));
        box_el = box_el.child(text(checked).key(format!("{prefix}-advisor-rules")).font(k.ty.caption()).color(k.c.text_muted).wrap());
    }

    if rec.findings.is_empty() {
        let short_head: String = rec.head.chars().take(7).collect();
        let model = loom_engine::model_display(&rec.provider, &rec.model);
        let note = if short_head.is_empty() {
            format!("Reviewed with {model} ({}). No defects or unproved safeguards found.", rec.effort)
        } else {
            format!("Reviewed commit {short_head} with {model} ({}). No defects or unproved safeguards found.", rec.effort)
        };
        return box_el.child(text(note).font(k.ty.caption()).color(k.c.text_muted).wrap());
    }

    for (i, f) in rec.findings.iter().enumerate() {
        box_el = box_el.child(finding_row(s, k, tid, f, i, prefix, in_review.then_some(active_step == Some(i))));
    }
    box_el
}

fn append_finding_location(s: &UiState, k: &Kit, mut meta: El, f: &Finding, index: usize, in_review: bool) -> El {
    let loc_el = theme::tech(k, f.location.clone()).color(k.c.text_muted);
    let loc = if f.location.contains(char::is_whitespace) {
        trunc::end(loc_el, f.location.clone())
    } else {
        trunc::middle(loc_el, f.location.clone())
    };
    if !in_review {
        return meta.child(loc.shrink().min_w(0.0));
    }
    let place = s.finding_place(index);
    let tip = match place {
        Some((_, _, false)) => format!("Jump to {} in the diff", f.location),
        Some((_, _, true)) => format!("Jump near {} in the diff", f.location),
        None => format!("{} is not in the current diff", f.location),
    };
    let chip = k
        .interactive(
            row()
                .key(format!("review-advisor-loc:{index}"))
                .px(5.0)
                .radius(k.radius.sm)
                .fill(k.c.layer_02)
                .center_y()
                .shrink()
                .min_w(0.0)
                .role("button")
                .label(format!("Jump to finding {} at {}", index + 1, f.location))
                .help(tip)
                .focusable(true)
                .child(loc.shrink().min_w(0.0)),
        )
        .on_press(move |s: &mut UiState, tx: &mut Tx| s.step_advisor_finding(index, tx));
    meta = meta.child(chip);
    if place.is_none() {
        meta = meta.child(
            theme::pill(k, "Not in diff", k.c.text_muted)
                .key(format!("review-advisor-nodiff:{index}")),
        );
    }
    meta
}

fn finding_row(
    s: &UiState,
    k: &Kit,
    tid: &str,
    f: &Finding,
    index: usize,
    prefix: &str,
    review_active: Option<bool>,
) -> El {
    let in_review = review_active.is_some();
    let is_active = review_active == Some(true);
    let sev_ink = match f.severity {
        Severity::Blocker => k.c.danger.icon,
        Severity::Major => k.c.warning.icon,
        Severity::Minor => k.c.text_muted,
    };
    let mut meta = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(theme::pill(k, f.severity.label(), sev_ink))
        .child(text(f.category.label()).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap());
    if !f.location.is_empty() {
        meta = append_finding_location(s, k, meta, f, index, in_review);
    } else if in_review {
        meta = meta.child(theme::pill(k, "Not in diff", k.c.text_muted).key(format!("review-advisor-nodiff:{index}")));
    }
    if f.check_id.is_some() { meta = meta.child(theme::pill(k, "Escalated", k.c.warning.icon)); }
    if in_review { meta = meta.child(rune::spacer()).child(fix_button(s, k, tid, index, f, "review-advisor-fix", "receipt")); }
    let mut item = col().key(format!("{prefix}-advisor-finding:{index}")).w_full().gap(3.0).child(meta).child(text(f.title.clone()).font(k.ty.ui_medium).color(k.c.text_base).wrap());
    if !f.detail.is_empty() { item = item.child(text(f.detail.clone()).font(k.ty.caption()).color(k.c.text_muted).wrap()); }
    if is_active && in_review && s.finding_place(index).is_none() {
        item = item.child(text("Target file is outside this diff. Review details here or use Fix this.").font(k.ty.text_xsmall).color(k.c.text_faint).wrap().key(format!("review-advisor-nodiff-note:{index}")));
    }
    if is_active { item = item.fill(theme::selected_fill(k)).radius(k.radius.md).px(8.0).py(6.0); }
    item
}
