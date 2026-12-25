//! Visual-first post-update What's New modal sheet (Overview/Checkpoints sheet family).
//! Fixed 680 x 544 pt geometry with a fixed 300 pt visual stage and 4 declarative Rune mini-scenes.

use crate::{scope, state::UiState, theme};
use rune::{Color, El, Transition, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SegmentedControl};

pub const SHEET_W: f32 = 680.0;
pub const SHEET_H: f32 = 544.0;
pub const STAGE_H: f32 = 300.0;

#[derive(Clone, Copy, Debug)]
pub struct Highlight { pub short: &'static str, pub title: &'static str, pub caption: &'static str }

#[derive(Clone, Copy, Debug)]
pub struct Release { pub key: &'static str, pub badge: &'static str, pub highlights: &'static [Highlight] }

pub const RELEASES: &[Release] = &[Release {
    key: "0.14",
    badge: "v0.14",
    highlights: &[
        Highlight { short: "Cross-project", title: "Cross-project Coordinator messaging, replies & actions", caption: "Ask sibling projects read-only questions with Card B approval, reply directly in place, click remote thread pills, and confirm cross-project thread actions." },
        Highlight { short: "HTML & Viewer", title: "Native HTML review bar, inline cards & side-by-side viewer", caption: "Preview HTML mockups and images inline in Coordinator chat, inspect them beside a live chat drawer, and pin turn-versioned review comments." },
        Highlight { short: "Schedules & AI", title: "Sleep-safe schedules, AI permissions & Scoped Advisor", caption: "Run recurring per-project jobs across Mac sleep, enable 3-layer fail-closed AI permissions, and verify Pass 2+ Advisor fixes with Blocker-only safeguards." },
        Highlight { short: "Diagnostics", title: "What was missing?, Lasting Principles & transcript polish", caption: "Diagnose failed threads in one click, pin constitutional repo docs, and scan cleaner transcripts with auto-collapsed bubbles, memory diffs, and live PR chips." },
    ],
}];

pub const CURRENT_RELEASE: &Release = &RELEASES[RELEASES.len() - 1];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchContext { Live { welcomed: bool }, Headless }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchAction { Show(&'static str), StampSilent(&'static str), Silent }

pub fn minor_key(version: &str) -> Option<String> {
    let mut parts = version.split('-').next()?.split('.');
    let (major, minor) = (parts.next()?, parts.next()?);
    (!major.is_empty() && !minor.is_empty() && major.chars().all(|c| c.is_ascii_digit()) && minor.chars().all(|c| c.is_ascii_digit())).then(|| format!("{major}.{minor}"))
}

pub fn should_show_on_launch(ctx: LaunchContext, last_seen: Option<&str>, app_version: &str) -> LaunchAction {
    let LaunchContext::Live { welcomed } = ctx else { return LaunchAction::Silent };
    let Some(rel) = minor_key(app_version).and_then(|k| RELEASES.iter().rev().find(|r| r.key == k)) else { return LaunchAction::Silent };
    if !welcomed { return if last_seen == Some(rel.key) { LaunchAction::Silent } else { LaunchAction::StampSilent(rel.key) }; }
    if last_seen == Some(rel.key) { LaunchAction::Silent } else { LaunchAction::Show(rel.key) }
}

pub fn slide_count() -> usize { CURRENT_RELEASE.highlights.len() }
pub fn step(s: &mut UiState, delta: isize) { if slide_count() > 0 { s.whats_new.slide = (s.whats_new.slide as isize + delta).clamp(0, (slide_count() - 1) as isize) as usize; } }
pub fn next_or_done(s: &mut UiState) { if s.whats_new.slide + 1 >= slide_count() { s.close_whats_new(); } else { s.whats_new.slide += 1; } }
pub fn has_live_strand(s: &UiState) -> bool { s.whats_new.open && s.whats_new.slide == 2 && s.whats_new.autopilot_stage == 0 }

pub fn sheet(s: &UiState, k: &Kit, layer: &mut Vec<El>) {
    if !s.whats_new.open { return; }
    let rel = CURRENT_RELEASE;
    let total = rel.highlights.len();
    let idx = s.whats_new.slide.min(total.saturating_sub(1));
    let current = rel.highlights[idx];
    let version_pill = row().key("whats-new-version").px(8.0).py(2.0).radius(999.0).fill(theme::selected_fill(k)).child(theme::tech(k, rel.badge).color(k.c.text_accent).nowrap());
    let counter = theme::tech(k, format!("{} / {}", idx + 1, total)).key("whats-new-counter").color(k.c.text_faint).nowrap();
    let close = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close What's New").row().on_press(|s: &mut UiState| s.close_whats_new()).build().key("close");
    let head = row().key("whats-new-header").w_full().h(58.0).px(18.0).gap(10.0).center_y()
        .child(text("What's new in Loom").key("whats-new-title").font(theme::serif_style(k, 20.0, 24.0, -0.35)).color(k.c.text_base).nowrap())
        .child(version_pill).child(el().grow(1.0)).child(counter).child(close);
    let stage_inner = match idx { 0 => slide_terminal(s, k), 1 => slide_triage(s, k), 2 => slide_autopilot(s, k), _ => slide_safeguards(s, k) };
    let stage = col().key("whats-new-stage").w_full().h(STAGE_H).radius(12.0).fill(theme::rail(k)).border(1.0, k.c.border_weak).clip_rounded(12.0).padding(16.0).justify_center().child(stage_inner);
    let caption = col().key("whats-new-caption").w_full().h(88.0).px(20.0).pt(14.0).pb(6.0).gap(4.0).justify_center()
        .child(text(current.title).key("whats-new-highlight-title").font(k.ty.ui_medium).color(k.c.text_base))
        .child(text(current.caption).key("whats-new-highlight-caption").font(k.ty.caption()).color(k.c.text_muted).wrap());
    let hint = row().key("whats-new-hint").w_full().h(34.0).px(20.0).pb(8.0).center_y().justify_between()
        .child(text("← / → or 1–4 to switch · Esc to dismiss").font(k.ty.small).color(k.c.text_faint))
        .child(text("Re-open anytime in Help › What's New in Loom…").font(k.ty.small).color(k.c.text_faint));
    let mut tabs = row().key("whats-new-tabs").gap(6.0).center_y().role("tablist").label("Release highlights");
    for (i, h) in rel.highlights.iter().enumerate() {
        let active = i == idx;
        tabs = tabs.child(row().key(format!("whats-new-tab:{i}")).h(26.0).px(8.0).gap(6.0).center_y().radius(6.0)
            .fill(if active { theme::selected_fill(k) } else { Color::TRANSPARENT }).hover_fill(if active { theme::selected_fill(k) } else { k.c.hover })
            .role("tab").checked(active).focusable(true).label(format!("Highlight {}: {}", i + 1, h.short))
            .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.whats_new.slide = i; })
            .child(theme::dot(if active { k.c.text_accent } else { k.c.text_faint }))
            .child(text(h.short).font(k.ty.ui_medium).color(if active { k.c.text_accent } else { k.c.text_muted }).nowrap()));
    }
    let back = (idx > 0).then(|| Button::new("Back").variant(ButtonVariant::Ghost).control_size(ControlSize::Regular).on_press(|s: &mut UiState, tx: &mut Tx| { tx.instant(); step(s, -1); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("whats-new-prev"));
    let next = Button::new(if idx + 1 >= total { "Done" } else { "Next" }).variant(ButtonVariant::Contrast).control_size(ControlSize::Regular).on_press(|s: &mut UiState, tx: &mut Tx| { tx.instant(); next_or_done(s); }).build(k).press_scale(theme::motion::PRESS_SCALE).key("whats-new-next");
    let footer = row().key("whats-new-footer").w_full().h(63.0).px(18.0).gap(12.0).center_y().justify_between().child(tabs).child(row().gap(8.0).center_y().children(back).child(next));
    let panel = k.elevate(
        col().key("whats-new-dialog").w_full().max_w(SHEET_W).h(SHEET_H).shrink().min_h(0.0).radius(theme::PANE_RADIUS).fill(k.c.bg_base).border(1.0, k.c.border_strong).clip_rounded(theme::PANE_RADIUS)
            .role("dialog").label("What's new in Loom").modal_tx(true, |s: &mut UiState, _| s.close_whats_new())
            .child(head).child(col().w_full().px(18.0).child(stage)).child(caption).child(hint).child(rune::hairline(k.c.border_weak)).child(footer),
        &k.elevation.overlay,
    );
    let scrim = el().key("whats-new-scrim").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(k.c.scrim).a11y_hidden();
    layer.push(el().key("whats-new-layer").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).child(scrim).child(col().w_full().h_full().padding(16.0).center().child(panel))
        .transition(Transition::opacity()).transition_motion(theme::motion::ease_out(theme::motion::POPOVER), theme::motion::ease_out(theme::motion::POPOVER * theme::motion::EXIT_RATIO)));
}

fn callout(k: &Kit, label: &str) -> El { row().px(8.0).py(2.0).radius(999.0).fill(theme::selected_fill(k)).child(text(label).font(k.ty.small).color(k.c.text_accent).nowrap()) }
fn demo_card(k: &Kit, child: El) -> El { k.elevate(col().w_full().radius(12.0).fill(k.c.layer_01).clip_rounded(12.0).child(child), &k.elevation.raised) }

fn slide_terminal(s: &UiState, k: &Kit) -> El {
    let seg_k = theme::segmented_kit(k);
    let mode = SegmentedControl::new(&["Read-only", "Reply & Actions"], Some(usize::from(s.whats_new.term_demo.min(1)))).label("Cross-project messaging demo").fit().on_pick(|s: &mut UiState, i, tx| { tx.instant(); s.whats_new.term_demo = i as u8; }).build(&seg_k).key("whats-new-term-mode");
    let head = row().w_full().center_y().justify_between().child(callout(k, "Interactive · Preview Cross-project Messaging")).child(mode);
    let bar = row().w_full().h(30.0).px(12.0).center_y().justify_between()
        .child(row().gap(6.0).center_y().child(theme::dot(if s.whats_new.term_demo == 0 { k.c.text_accent } else { k.c.warning.icon })).child(text(if s.whats_new.term_demo == 0 { "Card B · Bounded depth-1 read-only sibling lookup" } else { "Reply & Actions · Direct follow-ups and gated spawns" }).font(k.ty.small).color(k.c.text_base)))
        .child(theme::tech(k, if s.whats_new.term_demo == 0 { "Allowed · Ask · Off" } else { "1-click pills" }).color(k.c.text_faint));
    let item = |tag: &str, title: &str, sub: &str, ink: Color| row().w_full().px(12.0).py(9.0).gap(10.0).center_y()
        .child(theme::dot(ink))
        .child(col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(crate::trunc::end(text(title).font(k.ty.ui_medium).color(k.c.text_base), title.to_owned())).child(crate::trunc::end(text(sub).font(k.ty.caption()).color(k.c.text_muted), sub.to_owned())))
        .child(theme::tech(k, tag).color(k.c.text_faint).nowrap());
    let body = if s.whats_new.term_demo == 0 {
        col().w_full().h(156.0).justify_center()
            .child(item("Card B", "Gated sibling lookups & trusted project pairs", "Works even when the target Coordinator is busy or Paused", k.c.text_accent))
            .child(rune::hairline(k.c.border_weak))
            .child(item("24 pt", "Quiet receipts & per-project Workflow policy", "Folds cleanly with 0 px shift and 1-click trust revoke", k.c.success.icon))
    } else {
        col().w_full().h(156.0).justify_center()
            .child(item("Reply", "Direct follow-ups & clickable remote thread pills", "Quote any receipt to reply in place or jump to remote threads", k.c.text_accent))
            .child(rune::hairline(k.c.border_weak))
            .child(item("Gated", "Human-confirmed cross-project thread actions", "Start or open a thread in a sibling project only after approval", k.c.warning.icon))
    };
    let mini_term = demo_card(k, col().key("whats-new-mini-term").w_full().child(bar).child(rune::hairline(k.c.border_weak)).child(body));
    col().key("whats-new-slide-0").w_full().gap(12.0).child(head).child(mini_term)
}

fn slide_triage(s: &UiState, k: &Kit) -> El {
    let seg_k = theme::segmented_kit(k);
    let toggle = SegmentedControl::new(&["Artifact Viewer", "HTML Review Bar"], Some(usize::from(s.whats_new.plan_demo == crate::state::PlanDemoTab::LooseThreads))).label("Artifact Viewer and HTML Review Bar demo").fit().on_pick(|s: &mut UiState, i, tx| { tx.instant(); s.whats_new.plan_demo = if i == 0 { crate::state::PlanDemoTab::Todo } else { crate::state::PlanDemoTab::LooseThreads }; }).build(&seg_k).key("whats-new-triage-ba");
    let head = row().w_full().center_y().justify_between().child(callout(k, "Interactive · Preview Viewer or Review Bar")).child(toggle);
    let body = if s.whats_new.plan_demo == crate::state::PlanDemoTab::Todo {
        let drawer_open = s.whats_new.triage_done.is_some();
        let drawer_btn = Button::new(if drawer_open { "Hide chat" } else { "Show chat" }).variant(if drawer_open { ButtonVariant::Ghost } else { ButtonVariant::Outline }).control_size(ControlSize::Small).on_press(|s: &mut UiState, tx: &mut Tx| { tx.instant(); s.whats_new.triage_done = if s.whats_new.triage_done.is_some() { None } else { Some("Drawer") }; }).build(k).label("Toggle side-by-side chat drawer preview").key("whats-new-plan-check");
        let slip = demo_card(k, row().w_full().px(12.0).py(10.0).gap(10.0).center_y().justify_between().child(col().grow(1.0).gap(2.0).child(text("Inline Coordinator Preview Cards").font(k.ty.ui_medium).color(k.c.text_base)).child(text("HTML mockups and images surface directly on thread outcomes").font(k.ty.caption()).color(k.c.text_muted))).child(theme::tech(k, "Up to 4 · Viewer").color(k.c.text_accent)));
        let draft = demo_card(k, row().w_full().h(78.0).px(12.0).gap(10.0).center_y().child(theme::state_tile(k, &theme::LIGHTBULB_LIT, if drawer_open { k.c.success.icon } else { k.c.text_accent })).child(col().grow(1.0).gap(2.0).child(text(if drawer_open { "360 pt chat drawer open beside artifact stage" } else { "Inspect images & HTML beside a live chat drawer" }).font(k.ty.ui_medium).color(k.c.text_base)).child(text("Share live drafts, + Cite file, switch threads, or open Review Bar").font(k.ty.caption()).color(k.c.text_muted))).child(drawer_btn));
        col().w_full().gap(10.0).child(slip).child(draft)
    } else {
        let acted = s.whats_new.triage_done == Some("Started");
        let action = if acted {
            let undo = Button::new("Reset").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(|s: &mut UiState, tx: &mut Tx| { tx.instant(); s.whats_new.triage_done = None; }).build(k).label("Reset review bar demo").key("whats-new-triage-reset");
            demo_card(k, row().w_full().h(96.0).px(14.0).gap(10.0).center_y().justify_between().child(row().gap(8.0).center_y().child(icon(&theme::CHECK, 14.0).color(k.c.success.icon).a11y_hidden()).child(text("Pinned comments queued straight to the owning thread").font(k.ty.caption()).color(k.c.text_base))).child(undo))
        } else {
            let open = Button::new("Send pins").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).on_press(|s: &mut UiState, tx: &mut Tx| { tx.instant(); s.whats_new.triage_done = Some("Started"); }).build(k).label("Send pinned review comments").key("whats-new-triage-allow");
            let retry = Button::new("Compare v1/v2").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(|s: &mut UiState, tx: &mut Tx| { tx.instant(); s.whats_new.triage_done = Some("Hint"); }).build(k).label("Compare HTML prototype versions").key("whats-new-triage-deny");
            demo_card(k, col().w_full().px(12.0).py(10.0).gap(8.0).child(row().gap(10.0).center_y().child(theme::state_tile(k, &theme::CHECK, k.c.success.icon)).child(col().grow(1.0).gap(2.0).child(text("Native HTML Review Bar · 127.0.0.1:0").font(k.ty.ui_medium).color(k.c.text_base)).child(text("Switch Interact ↔ Annotate, click to pin, and compare versions").font(k.ty.caption()).color(k.c.text_muted)))).child(row().gap(8.0).child(open).child(retry)))
        };
        let note = demo_card(k, row().w_full().px(12.0).py(10.0).gap(10.0).center_y().justify_between().child(text("Immutable turn-versioned outbox snapshots (up to 20 versions)").font(k.ty.caption()).color(k.c.text_muted)).child(theme::tech(k, "v1 · v2").color(k.c.text_accent)));
        col().w_full().gap(10.0).child(note).child(action)
    };
    col().key("whats-new-slide-1").w_full().gap(10.0).child(head).child(body)
}

fn slide_autopilot(s: &UiState, k: &Kit) -> El {
    let head = row().w_full().center_y().justify_between().child(callout(k, "Interactive · Inspect Automation & Safety")).child(theme::tech(k, "Sleep-safe · Fail-closed").color(k.c.text_faint));
    let stages = [(0u8, "Schedules", "Sleep-safe jobs", k.c.text_accent), (1, "AI Permissions", "3-layer floor", k.c.warning.icon), (2, "Scoped Advisor", "Blocker-only", k.c.success.icon)];
    let mut pipeline = row().w_full().gap(8.0).center_y();
    for (idx, (id, title, sub, dot_ink)) in stages.into_iter().enumerate() {
        let active = s.whats_new.autopilot_stage == id;
        if idx > 0 { pipeline = pipeline.child(icon(&theme::ARROW, 12.0).color(k.c.text_faint).a11y_hidden()); }
        pipeline = pipeline.child(row().key(format!("whats-new-ap-stage:{id}")).grow(1.0).px(10.0).py(9.0).gap(8.0).center_y().radius(10.0)
            .fill(if active { theme::selected_fill(k) } else { k.c.layer_01 }).border(1.0, if active { dot_ink } else { k.c.border_weak })
            .role("button").focusable(true).label(format!("Inspect pipeline stage {title}: {sub}")).on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); s.whats_new.autopilot_stage = id; })
            .child(theme::dot(dot_ink)).child(col().gap(1.0).child(text(title).font(k.ty.ui_medium).color(k.c.text_base).nowrap()).child(text(sub).font(k.ty.small).color(k.c.text_muted).nowrap())));
    }
    let (ap_title, ap_sub, tone, ink) = match s.whats_new.autopilot_stage {
        0 => ("Local Per-Project Schedules · Overview › Scheduled", "IOKit WillSleep/DidWake park & resume, $1.50/run & $15/mo caps, quiet hours, and clean Away digests.", scope::Tone::Working, k.c.text_accent),
        1 => ("Phase 1 AI-Reviewed Permissions · Opt-in & fail-closed", "Hard Rust Layer 0 floor, deterministic presets & rule overrides, plus a 4 s tool-free cross-model reviewer.", scope::Tone::Waiting, k.c.warning.icon),
        _ => ("Scoped Advisor Pass 2+ & Review escape hatch", "Re-verifies incremental fix diffs, promotes only Blocker safeguards, and adds 1-click Confirm/Dismiss in Review.", scope::Tone::Ready, k.c.success.icon),
    };
    let clock = (s.whats_new.autopilot_stage == 0).then(|| scope::clock(s)).flatten();
    let strand = scope::bar(tone, clock, scope::seed("whats-new-autopilot"), scope::Inks::new(k, ink), 34.0).key("whats-new-strand").label(if clock.is_some() { "Auto-pilot live Strand" } else { "Auto-pilot still Strand" });
    let preview = demo_card(k, col().w_full().child(col().w_full().px(14.0).py(12.0).gap(3.0).child(text(ap_title).font(k.ty.ui_medium).color(ink)).child(text(ap_sub).font(k.ty.caption()).color(k.c.text_muted))).child(rune::hairline(k.c.border_weak)).child(col().w_full().fill(theme::rail(k)).child(strand)));
    col().key("whats-new-slide-2").w_full().gap(12.0).child(head).child(pipeline).child(preview)
}

fn slide_safeguards(s: &UiState, k: &Kit) -> El {
    let seg_k = theme::segmented_kit(k);
    let toggle = SegmentedControl::new(&["Diagnostics", "Transcript Polish"], Some(usize::from(s.whats_new.safeguard_done))).label("Diagnostics and Transcript Polish demo").fit().on_pick(|s: &mut UiState, i, tx| { tx.instant(); s.whats_new.safeguard_done = i == 1; }).build(&seg_k).key("whats-new-sg-toggle");
    let head = row().w_full().center_y().justify_between().child(callout(k, "Interactive · Preview Diagnostics or Polish")).child(toggle);
    let polish_mode = s.whats_new.safeguard_done;
    let body = if polish_mode {
        let back = Button::new("Back").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(|s: &mut UiState, tx: &mut Tx| { tx.instant(); s.whats_new.safeguard_done = false; }).build(k).label("Switch back to Diagnostics preview").key("whats-new-sg-cta");
        let card = demo_card(k, row().w_full().px(12.0).py(12.0).gap(10.0).center_y().child(theme::state_tile(k, &theme::BRANCH, k.c.text_accent)).child(col().grow(1.0).gap(2.0).child(text("Cleaner Coordinator & Thread Transcripts").font(k.ty.ui_medium).color(k.c.text_base)).child(text("Auto-collapsed long bubbles, inline memory diffs, live PR chips, and folded settled outcomes.").font(k.ty.caption()).color(k.c.text_muted))).child(back));
        let note = col().w_full().h(64.0).px(16.0).radius(12.0).border(1.0, k.c.border_base).center().child(text("Coordinator usage popover with per-thread token share, PR review comments in Review, and usage-limit park.").font(k.ty.caption()).color(k.c.text_muted).wrap());
        col().w_full().gap(12.0).child(card).child(note)
    } else {
        let pill = row().px(8.0).py(2.0).radius(999.0).fill(theme::rail(k)).child(theme::tech(k, "< 5 ms · Undo").color(k.c.text_muted).nowrap());
        let guide = demo_card(k, row().w_full().h(46.0).px(12.0).gap(8.0).center_y().justify_between().child(row().gap(8.0).center_y().child(theme::dot(k.c.text_accent)).child(text("What was missing? · 1-click Apply & Resume").font(k.ty.ui_medium).color(k.c.text_base).nowrap())).child(pill));
        let detail = demo_card(k, row().w_full().h(76.0).px(12.0).gap(12.0).center_y().child(theme::state_tile(k, &theme::SHIELD, k.c.text_accent)).child(col().grow(1.0).gap(2.0).child(text("Lasting Principles shelf & live repo links").font(k.ty.ui_medium).color(k.c.text_base)).child(text("Pin constitutional docs in Settings › General with bounded brief digests.").font(k.ty.caption()).color(k.c.text_muted))).child(Button::new("See Polish").variant(ButtonVariant::Outline).control_size(ControlSize::Small).on_press(|s: &mut UiState, tx: &mut Tx| { tx.instant(); s.whats_new.safeguard_done = true; }).build(k).label("Preview Transcript Polish updates").key("whats-new-sg-verify")));
        col().w_full().gap(12.0).child(guide).child(detail)
    };
    col().key("whats-new-slide-3").w_full().gap(12.0).child(head).child(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minor_key_parses_semver_and_strips_patch_and_prerelease() {
        assert_eq!(minor_key("0.9.0").as_deref(), Some("0.9"));
        assert_eq!(minor_key("0.10.1").as_deref(), Some("0.10"));
        assert_eq!(minor_key("0.13.2-rc.1").as_deref(), Some("0.13"));
        assert_eq!(minor_key("bad"), None);
    }

    #[test]
    fn fresh_install_is_suppressed_and_stamped_silently() {
        assert_eq!(should_show_on_launch(LaunchContext::Live { welcomed: false }, None, "0.14.0"), LaunchAction::StampSilent("0.14"));
        assert_eq!(should_show_on_launch(LaunchContext::Live { welcomed: false }, Some("0.14"), "0.14.0"), LaunchAction::Silent);
    }

    #[test]
    fn returning_user_sees_unseen_minor_release_once() {
        assert_eq!(should_show_on_launch(LaunchContext::Live { welcomed: true }, Some("0.13"), "0.14.0"), LaunchAction::Show("0.14"));
        assert_eq!(should_show_on_launch(LaunchContext::Live { welcomed: true }, None, "0.14.0"), LaunchAction::Show("0.14"));
        assert_eq!(should_show_on_launch(LaunchContext::Live { welcomed: true }, Some("0.14"), "0.14.0"), LaunchAction::Silent);
    }

    #[test]
    fn patch_bump_stays_silent_when_minor_already_seen() {
        assert_eq!(should_show_on_launch(LaunchContext::Live { welcomed: true }, Some("0.14"), "0.14.1"), LaunchAction::Silent);
        assert_eq!(should_show_on_launch(LaunchContext::Live { welcomed: true }, Some("0.14"), "0.14.9"), LaunchAction::Silent);
    }

    #[test]
    fn multi_version_skip_shows_only_latest_curated_release() {
        assert_eq!(should_show_on_launch(LaunchContext::Live { welcomed: true }, Some("0.5"), "0.14.0"), LaunchAction::Show("0.14"));
        assert_eq!(CURRENT_RELEASE.key, "0.14");
    }

    #[test]
    fn headless_fixture_and_uncurated_versions_stay_silent() {
        assert_eq!(should_show_on_launch(LaunchContext::Headless, Some("0.13"), "0.14.0"), LaunchAction::Silent);
        assert_eq!(should_show_on_launch(LaunchContext::Live { welcomed: true }, Some("0.13"), "0.99.0"), LaunchAction::Silent);
    }

    fn boot_whats_new_scene(dark: bool) -> rune::Runtime<UiState> {
        let f = crate::scenes::SCENES.iter().find(|(n, _)| *n == "whats-new").expect("whats-new scene").1;
        let mut rt = rune::App::new(crate::spec())
            .init(move || {
                let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
                f(&mut s);
                s
            })
            .headless_runtime(crate::SIZE, rune::Env::new(dark, 2.0));
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        rt
    }

    fn key_rect(rt: &rune::Runtime<UiState>, key: &str) -> [f32; 4] {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing key {key}")).rect
    }

    #[test]
    fn zero_cls_fixed_geometry_across_all_slides_and_themes() {
        for dark in [true, false] {
            let mut rt = boot_whats_new_scene(dark);
            let base_dialog = key_rect(&rt, "whats-new-dialog");
            let base_stage = key_rect(&rt, "whats-new-stage");
            let base_footer = key_rect(&rt, "whats-new-footer");

            assert!((base_dialog[2] - SHEET_W).abs() < 0.5, "dialog width {} != {SHEET_W}", base_dialog[2]);
            assert!((base_dialog[3] - SHEET_H).abs() < 0.5, "dialog height {} != {SHEET_H}", base_dialog[3]);
            assert!((base_stage[3] - STAGE_H).abs() < 0.5, "stage height {} != {STAGE_H}", base_stage[3]);

            for slide in 0..slide_count() {
                rt.update(move |s, tx| {
                    tx.instant();
                    s.whats_new.slide = slide;
                });
                rt.frame(1.0 / 60.0);
                assert_eq!(key_rect(&rt, "whats-new-dialog"), base_dialog, "dialog shifted on slide {slide} (dark={dark})");
                assert_eq!(key_rect(&rt, "whats-new-stage"), base_stage, "stage shifted on slide {slide} (dark={dark})");
                assert_eq!(key_rect(&rt, "whats-new-footer"), base_footer, "footer shifted on slide {slide} (dark={dark})");
            }
        }
    }

    #[test]
    fn keyboard_stepping_and_escape_dismissal_stamp_last_seen() {
        let mut rt = boot_whats_new_scene(true);
        assert_eq!(rt.state.whats_new.slide, 0);

        rt.key(rune::KeyEvent { key: rune::Key::Right, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.whats_new.slide, 1);

        rt.key(rune::KeyEvent { key: rune::Key::Left, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.whats_new.slide, 0);

        rt.key(rune::KeyEvent { key: rune::Key::Text("4".into()), mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.whats_new.slide, 3);

        rt.key(rune::KeyEvent { key: rune::Key::Enter, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.whats_new.open);
        assert_eq!(rt.state.last_seen_whats_new.as_deref(), Some(CURRENT_RELEASE.key));

        rt.update(|s, _| s.open_whats_new());
        rt.frame(1.0 / 60.0);
        assert!(rt.state.whats_new.open);
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.whats_new.open);
    }

    #[test]
    fn reduce_motion_freezes_autopilot_strand_to_still_frame() {
        let mut rt = boot_whats_new_scene(true);
        rt.update(|s, tx| {
            tx.instant();
            s.motion.force_reduced = true;
            s.whats_new.slide = 2;
            s.whats_new.autopilot_stage = 0;
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.reduced_motion.get());
        assert_eq!(scope::clock(&rt.state), None, "Reduce Motion must freeze Strand clock to None");
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("whats-new-strand")));
    }

    #[test]
    fn quiet_reopen_paths_exist_in_menu_and_palette() {
        let menu = crate::menu_items();
        assert!(menu.iter().any(|i| i.item_id() == "help-whats-new"), "Help > What's New in Loom… must be in menu_items()");
        let s = UiState::blank();
        let items = crate::view::palette::all(&s);
        assert!(items.iter().any(|i| i.action == crate::view::palette::Action::OpenWhatsNew));
    }

    #[test]
    fn whats_new_opened_from_palette_over_overview_owns_keys_and_escape() {
        let mut rt = boot_whats_new_scene(true);
        rt.update(|s, _| {
            s.whats_new.open = false;
            s.overview_open = true;
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(crate::layers::top_layer(&rt.state), Some(crate::layers::Layer::Overview));

        // Open Cmd+K palette over Overview, filter to What's New, and press Enter.
        rt.key(rune::KeyEvent { key: rune::Key::Command('k'), mods: rune::Mods { cmd: true, ..rune::Mods::default() } });
        rt.frame(1.0 / 60.0);
        assert_eq!(crate::layers::top_layer(&rt.state), Some(crate::layers::Layer::Palette));
        rt.update(|s, _| {
            s.palette_query = rune::TextEdit::new("What's new");
            s.palette_sel = 0;
        });
        rt.frame(1.0 / 60.0);
        rt.key(rune::KeyEvent { key: rune::Key::Enter, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);

        assert!(rt.state.whats_new.open, "palette action must open What's New");
        assert!(rt.state.overview_open, "Overview stays underneath");
        assert_eq!(crate::layers::top_layer(&rt.state), Some(crate::layers::Layer::WhatsNew));

        // Arrow keys act on What's New, not swallowed by Overview.
        rt.key(rune::KeyEvent { key: rune::Key::Right, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.whats_new.slide, 1);
        rt.key(rune::KeyEvent { key: rune::Key::Left, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.whats_new.slide, 0);

        // First Esc dismisses What's New (front-most); second Esc dismisses Overview underneath.
        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.whats_new.open);
        assert!(rt.state.overview_open);
        assert_eq!(crate::layers::top_layer(&rt.state), Some(crate::layers::Layer::Overview));

        rt.key(rune::KeyEvent { key: rune::Key::Escape, mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.overview_open);
        assert_eq!(crate::layers::top_layer(&rt.state), None);
    }

    #[test]
    fn keyboard_stepping_keeps_zero_cls_with_no_transition_in_flight() {
        let mut rt = boot_whats_new_scene(true);
        // Freeze the Slide 3 Auto-pilot Strand so any remaining frame wake would be a layout/transition animation.
        rt.update(|s, tx| {
            tx.instant();
            s.motion.force_reduced = true;
        });
        rt.frame(0.0);
        rt.settle_all();
        assert!(!rt.frame(1.0 / 60.0), "scene must be settled before stepping");

        let base_dialog = key_rect(&rt, "whats-new-dialog");
        let base_stage = key_rect(&rt, "whats-new-stage");
        let base_footer = key_rect(&rt, "whats-new-footer");

        let steps = [
            (rune::Key::Right, 1usize),
            (rune::Key::Right, 2),
            (rune::Key::Right, 3),
            (rune::Key::Left, 2),
            (rune::Key::Text("1".into()), 0),
            (rune::Key::Text("4".into()), 3),
            (rune::Key::Text("2".into()), 1),
            (rune::Key::Enter, 2),
        ];
        for (key, expected_slide) in steps {
            rt.key(rune::KeyEvent { key: key.clone(), mods: rune::Mods::default() });
            // One frame commits the instant transaction; a follow-up frame must report no transition in flight.
            rt.frame(1.0 / 60.0);
            assert!(!rt.frame(1.0 / 60.0), "no transition should be in flight after key {key:?}");
            assert_eq!(rt.state.whats_new.slide, expected_slide);
            assert_eq!(key_rect(&rt, "whats-new-dialog"), base_dialog, "dialog shifted on key {key:?}");
            assert_eq!(key_rect(&rt, "whats-new-stage"), base_stage, "stage shifted on key {key:?}");
            assert_eq!(key_rect(&rt, "whats-new-footer"), base_footer, "footer shifted on key {key:?}");
        }
    }
}
