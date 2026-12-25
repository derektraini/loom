//! Review: what a thread changed against its pinned base, rendered inside the centre pane of the
//! 3-pane `SplitView` (sidebar · centre · Needs-you queue) under the single-line toolbar
//! breadcrumb `<project> › <thread title> › Review`.
//!
//! The 40 pt Review strip mirrors `thread::strip` (1 pt bottom hairline, state pill, `branch → base`
//! chip, smart-collapse Safeguards chip, tabular green/red diff counts, clickable PR chip, at most
//! two inline actions, and a `⋯` overflow menu). Unsettled safeguards auto-expand inline as a v2
//! `lifted_card` above the diff; once all safeguards are verified (or empty), they collapse into
//! the strip's Safeguards chip + Floating popover.

use crate::state::{NitEdit, Screen, UiState};
use crate::theme;
use crate::trunc;
use loom_core::comments::{CommentOp, DiffComment};
use loom_core::hub::{Command, MergeTarget};
use loom_core::model::{DisplayState, PrLandingMode, StateKind, ThreadMeta, ThreadState};
use loom_core::pr::{Mergeable, PrProgress, PrState, PullRequest};
use rune::{Color, El, TextStyle, Tx, col, row, text};
use rune_kit::diff::{Annotation, DiffRowKind, DiffRowMeta, DiffView, FileDiff, FileStatus, LineRef, Side};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Menu, MenuItem, Placement, TextArea, TextInput, TextRole};

/// `Open PR` / `Push to PR` strip button on Review; takes `Contrast` only when Pull requests is
/// enabled and no PR exists yet (Option B), while `Merge locally` yields to `Outline`.
#[expect(clippy::too_many_arguments, reason = "builds one strip button from independent review state inputs")]
fn review_pr_button(s: &UiState, k: &Kit, slug: &str, tid: &str, label: &str, help: &str, enabled_primary: Option<bool>, pr_busy: bool) -> El {
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    let btn = Button::new(label)
        .variant(if enabled_primary == Some(true) { ButtonVariant::Contrast } else { ButtonVariant::Outline })
        .control_size(ControlSize::Regular)
        .disabled(enabled_primary.is_none())
        .help(help)
        .on_press(move |s: &mut UiState| s.press_open_pr(&sl, &th))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("review-open-pr");
    if pr_busy {
        row()
            .gap(6.0)
            .center_y()
            .key("review-open-pr-group")
            .child(crate::dither::live(s, k.c.text_muted, k.c.text_accent).key("review-pr-busy"))
            .child(btn)
    } else {
        btn
    }
}

/// Two-step `Sign & push PR` strip button on Review: takes `Contrast` when safeguards are clear
/// and the branch needs signing/pushing to open or update a Ready-for-review PR.
#[expect(clippy::too_many_arguments, reason = "builds one strip button from independent review state inputs")]
fn review_sign_push_button(s: &UiState, k: &Kit, slug: &str, tid: &str, label: &str, help: &str, enabled_primary: Option<bool>, pr_busy: bool) -> El {
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    let btn = Button::new(label)
        .variant(if enabled_primary == Some(true) { ButtonVariant::Contrast } else { ButtonVariant::Outline })
        .control_size(ControlSize::Regular)
        .disabled(enabled_primary.is_none())
        .help(help)
        .on_press(move |s: &mut UiState| s.press_sign_and_push_pr(&sl, &th))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("review-sign-push-pr");
    if pr_busy {
        row()
            .gap(6.0)
            .center_y()
            .key("review-sign-push-pr-group")
            .child(crate::dither::live(s, k.c.text_muted, k.c.text_accent).key("review-pr-busy"))
            .child(btn)
    } else {
        btn
    }
}

/// Local-ahead `Push <base>` banner shown above the Review diff when local `<base>` has commits
/// not yet on `origin/<base>` (for example right after an explicit local merge).
fn base_ahead_banner(s: &UiState, k: &Kit, slug: &str, t: Option<&ThreadMeta>, is_merged: bool) -> Option<El> {
    let v = s.view()?;
    let repo_name = t.and_then(|t| t.repo());
    let a = v.base_ahead.iter().find(|a| repo_name.is_none_or(|rn| a.repo == rn))?;
    let pushing = v.push_base == crate::state::PushBaseState::InFlight;
    let err = v.push_base_error.as_ref().filter(|(rn, _)| rn == &a.repo).map(|(_, m)| m.as_str());
    let (ink, msg, btn_label) = if let Some(err_msg) = err {
        (k.c.danger.icon, err_msg.to_owned(), if pushing { "Pushing…".to_owned() } else { "Retry push".to_owned() })
    } else if a.behind > 0 {
        (
            k.c.warning.icon,
            format!(
                "Local {} diverged from origin/{} ({} local, {} remote). Loom never force-pushes {}; run `git pull --rebase origin {}` in the repo, then push.",
                a.base,
                a.base,
                loom_core::words::number(a.ahead),
                loom_core::words::number(a.behind),
                a.base,
                a.base,
            ),
            if pushing { "Pushing…".to_owned() } else { format!("Push {}", a.base) },
        )
    } else {
        (
            k.c.warning.icon,
            format!("Local {} is {} ahead of origin/{}.", a.base, loom_core::words::plural(a.ahead, "commit"), a.base),
            if pushing { "Pushing…".to_owned() } else { format!("Push {}", a.base) },
        )
    };
    let (sl_p, rn_p) = (slug.to_owned(), a.repo.clone());
    let push_btn = Button::new(btn_label)
        .variant(if is_merged && err.is_none() && a.behind == 0 { ButtonVariant::Contrast } else { ButtonVariant::Outline })
        .control_size(ControlSize::Regular)
        .disabled(pushing)
        .help(format!("Push local {} to origin/{} (fast-forward only, never force-pushes)", a.base, a.base))
        .on_press(move |s: &mut UiState| s.press_push_base(&sl_p, Some(rn_p.clone())))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("review-push-base");
    Some(theme::banner(k, ink, msg, Some(push_btn)).key("review-base-ahead"))
}

/// Uniform horizontal inset for every Review block above the diff and inline annotations.
pub const INSET: f32 = theme::SHEET_PAD;

/// Done is not merged: a thread is merged only once it is done and its branch reached its base
/// (here, outside Loom, or by a pull request merged on GitHub, squashed or not). Review and the
/// thread strip both ask this, so they never disagree.
pub fn merged(t: &ThreadMeta) -> bool {
    matches!(&t.state, ThreadState::Resolved { why, .. } if t.git.landed || why == "Merged" || t.pr.as_ref().is_some_and(|p| p.state == PrState::Merged))
}

/// True when a thread carries at least one Safeguard and every one is verified or confirmed at
/// `head` (triggers the static Woven Mail micro-mesh inside the 28 × 28 pt Ready Green shield tile).
pub fn all_safeguards_verified(list: &[loom_core::checks::Check], head: Option<&str>) -> bool {
    !list.is_empty() && loom_core::checks::unsettled(list, head).is_empty()
}

/// Review inside the main window's centre pane: a 40 pt strip (preserved across loading for zero
/// CLS) above the banners/cards (uniform 16 pt inset, capped at `theme::WIDE`) and the diff.
struct ReviewCtx<'a> {
    slug: String,
    r: &'a crate::state::Review,
    t: Option<&'a ThreadMeta>,
    state: StateKind,
    base: String,
    head: Option<&'a str>,
    pr: Option<PullRequest>,
    remote: Option<PullRequest>,
    merged_there: Option<PullRequest>,
    conflict_kind: loom_core::readiness::Conflict,
    unsettled: Vec<loom_core::checks::Check>,
    checks_wait: Option<String>,
    hold: Option<loom_core::readiness::Hold>,
    progress: Option<PrProgress>,
    bits: u16,
}

impl ReviewCtx<'_> {
    const LANDING: u16 = 1 << 0;
    const IS_MERGED: u16 = 1 << 1;
    const MARKED_DONE: u16 = 1 << 2;
    const CONFLICT: u16 = 1 << 3;
    const PRS_ON: u16 = 1 << 4;
    const TWO_STEP: u16 = 1 << 5;
    const PR_HEAD_STALE: u16 = 1 << 6;
    const AP_READY: u16 = 1 << 7;
    const PR_LIVE: u16 = 1 << 8;
    const PR_MERGED: u16 = 1 << 9;
    const DRAFT: u16 = 1 << 10;
    const DIRTY: u16 = 1 << 11;
    const PR_BUSY: u16 = 1 << 12;

    fn has(&self, m: u16) -> bool { self.bits & m != 0 }
    fn pr_shown(&self) -> bool { self.has(Self::PRS_ON) && !self.has(Self::IS_MERGED) && !self.has(Self::PR_MERGED) }
    fn can_open_pr(&self) -> bool { !self.r.empty && !self.has(Self::LANDING) && self.t.is_some_and(|t| t.git.ahead > 0 && !t.git.dirty) }
    fn two_step_needs_sign_push(&self) -> bool {
        self.has(Self::TWO_STEP) && !self.has(Self::IS_MERGED) && self.merged_there.is_none()
            && (self.remote.as_ref().is_none_or(|p| p.state == PrState::Draft) || self.has(Self::PR_HEAD_STALE))
    }
    fn can_merge(&self) -> bool {
        let ready = match (&self.remote, &self.merged_there) {
            (Some(_), _) => !self.has(Self::DIRTY) && !self.has(Self::DRAFT),
            (None, Some(_)) => self.has(Self::PRS_ON) && !self.has(Self::DIRTY),
            (None, None) => self.r.blocker.is_none(),
        };
        ready && self.checks_wait.is_none() && self.hold.is_none() && !self.r.empty && !self.has(Self::LANDING) && !self.has(Self::IS_MERGED)
    }
}

fn build_review_ctx<'a>(s: &'a UiState, r: &'a crate::state::Review) -> ReviewCtx<'a> {
    let slug = s.current.clone().unwrap_or_default();
    let t = s.thread(&r.tid);
    let state = t.map_or(StateKind::Idle, |t| t.state.kind());
    let base = t.and_then(|t| t.base().map(str::to_owned)).unwrap_or_else(|| "base".into());
    let landing = state == StateKind::Landing || s.merge_pending(&slug, &r.tid);
    let pr = t.and_then(|t| t.pr.clone());
    let merged_there = pr.clone().filter(|p| p.state == PrState::Merged);
    let is_merged = t.is_some_and(merged);
    let conflict_kind = t.map_or(loom_core::readiness::Conflict::None, loom_core::readiness::Conflict::of);
    let shown = super::board::checks_shown(s, &r.tid);
    let head = t.and_then(|t| t.git.head.as_deref());
    let unsettled: Vec<loom_core::checks::Check> = loom_core::checks::unsettled(&shown, head).into_iter().cloned().collect();
    let checks_wait = loom_core::checks::refusal(&shown, head);
    let eff = s.project().map(|p| s.effective(p));
    let prs_on = eff.as_ref().is_some_and(|e| e.pull_requests);
    let two_step = prs_on && eff.as_ref().is_some_and(|e| e.pr_landing_mode == PrLandingMode::SignAndPushPr);
    let pr_live = pr.as_ref().is_some_and(PullRequest::is_live);
    let remote = pr.clone().filter(|_| prs_on && pr_live);
    let progress = s.pr_progress(&r.tid).cloned();
    let mut bits = 0u16;
    for (flag, mask) in [
        (landing, ReviewCtx::LANDING),
        (is_merged, ReviewCtx::IS_MERGED),
        (state == StateKind::Resolved && !is_merged, ReviewCtx::MARKED_DONE),
        (conflict_kind != loom_core::readiness::Conflict::None, ReviewCtx::CONFLICT),
        (prs_on, ReviewCtx::PRS_ON),
        (two_step, ReviewCtx::TWO_STEP),
        (pr.as_ref().is_some_and(|p| p.state == PrState::Open && p.head.as_deref().is_some_and(|ph| head.is_some_and(|lh| lh != ph))), ReviewCtx::PR_HEAD_STALE),
        (eff.as_ref().is_some_and(|e| t.is_some_and(|tm| super::model_deck::autopilot_ready_to_sign(e.autopilot, tm))), ReviewCtx::AP_READY),
        (pr_live, ReviewCtx::PR_LIVE),
        (pr.as_ref().is_some_and(|p| p.state == PrState::Merged), ReviewCtx::PR_MERGED),
        (remote.as_ref().is_some_and(|p| p.state == PrState::Draft), ReviewCtx::DRAFT),
        (t.is_some_and(|t| t.git.dirty), ReviewCtx::DIRTY),
        (!landing && progress.as_ref().is_some_and(PrProgress::in_flight), ReviewCtx::PR_BUSY),
    ] {
        if flag { bits |= mask; }
    }
    let hold = t.and_then(|t| super::board::holds(s, t).into_iter().next()).filter(|_| !is_merged && !landing);
    ReviewCtx { slug, r, t, state, base, head, pr, remote, merged_there, conflict_kind, unsettled, checks_wait, hold, progress, bits }
}

fn review_state_info(k: &Kit, ctx: &ReviewCtx<'_>) -> (&'static str, Color, Option<&'static str>, Color) {
    let two_step = ctx.has(ReviewCtx::TWO_STEP);
    let (state_label, state_ink, state_help) = if ctx.has(ReviewCtx::IS_MERGED) {
        ("Merged", k.c.success.icon, None)
    } else if ctx.has(ReviewCtx::MARKED_DONE) {
        ("Done · unmerged", k.c.warning.icon, Some("Marked done, not merged"))
    } else if two_step && !ctx.unsettled.is_empty() {
        ("Needs verification", k.c.warning.icon, Some("Verify open safeguards before signing and pushing PR"))
    } else if two_step && ctx.has(ReviewCtx::PR_HEAD_STALE) {
        ("Unpushed commits", k.c.warning.icon, Some("Local branch is ahead of the open PR. Sign & push PR to update it."))
    } else if two_step && let Some(p) = ctx.pr.as_ref().filter(|p| p.state == PrState::Open) {
        if !p.failing_checks.is_empty() { ("PR open · CI failed", k.c.danger.icon, Some("CI checks are failing on the pull request")) }
        else if p.mergeable == Some(Mergeable::Conflicting) { ("PR open · Conflicts", k.c.danger.icon, Some("Pull request conflicts with its base branch")) }
        else if p.review.as_deref() == Some("Changes requested") { ("PR open · Changes req.", k.c.warning.icon, Some("Reviewer requested changes on the pull request")) }
        else if p.is_ready_to_merge() { ("PR ready to merge", k.c.success.icon, Some("Checks and review passed. Ready to merge PR.")) }
        else { ("PR open", theme::state_color(k, DisplayState::Working), Some("Pull request is open and awaiting checks or review")) }
    } else if ctx.has(ReviewCtx::AP_READY) {
        let help = if ctx.t.is_some_and(|t| t.autopilot_state.base_stale) {
            if two_step { "Auto-pilot finished · base moved (rebases before PR push)" } else { "Auto-pilot finished · base moved (rebases at Land)" }
        } else if two_step {
            "Auto-pilot finished · ready to Sign & push PR"
        } else {
            "Auto-pilot finished · ready for your Sign & Merge"
        };
        ("Ready to sign", theme::state_color(k, DisplayState::ReadyForReview), Some(help))
    } else {
        let d = ctx.t.map_or(DisplayState::Done, |t| t.display_state());
        (d.label(), theme::state_color(k, d), None)
    };
    let strip_ink = if ctx.has(ReviewCtx::CONFLICT) { k.c.danger.icon } else if !ctx.unsettled.is_empty() && !ctx.has(ReviewCtx::IS_MERGED) { k.c.warning.icon } else { state_ink };
    (state_label, state_ink, state_help, strip_ink)
}

fn review_stack_chip(s: &UiState, k: &Kit, t: Option<&ThreadMeta>) -> (Option<(El, f32)>, Option<loom_core::readiness::StackVerdict>) {
    let stack_info = t.and_then(|t| s.view().and_then(|v| loom_core::readiness::stack_info(t, &v.threads)));
    let stack_verdict = stack_info.as_ref().and_then(|pos| s.view().map(|v| loom_core::readiness::stack_verdict(pos, &v.threads, &|id| super::board::checks_shown(s, id))));
    let chip = stack_info.as_ref().map(|pos| {
        let v_tone = stack_verdict.as_ref().map_or(loom_core::readiness::Tone::Blocks, |v| v.tone);
        let ink = match v_tone {
            loom_core::readiness::Tone::Blocks | loom_core::readiness::Tone::Warn => k.c.warning.icon,
            loom_core::readiness::Tone::Plain => k.c.success.icon,
        };
        let label = format!("{}/{}", pos.index, pos.total);
        let tip = stack_verdict.as_ref().and_then(|v| v.blocker.clone()).unwrap_or_else(|| format!("Stack {label}"));
        let el = theme::inked_badge(k, Some(&theme::CHAIN), theme::tech(k, label.clone()).color(ink).nowrap(), ink).key("review-stack").label(format!("Stack {label}")).help(tip);
        let w = rune::text::measure(&label, &[], theme::mono(k.ty.text_xsmall), None).0 + 28.0;
        (el, w)
    });
    (chip, stack_verdict)
}

fn review_merge_help_and_label(ctx: &ReviewCtx<'_>) -> (String, String) {
    let (base, landing, is_merged, prs_on, two_step, draft, dirty, ap_ready) = (
        ctx.base.as_str(), ctx.has(ReviewCtx::LANDING), ctx.has(ReviewCtx::IS_MERGED),
        ctx.has(ReviewCtx::PRS_ON), ctx.has(ReviewCtx::TWO_STEP), ctx.has(ReviewCtx::DRAFT),
        ctx.has(ReviewCtx::DIRTY), ctx.has(ReviewCtx::AP_READY),
    );
    let merge_help = match (&ctx.checks_wait, &ctx.remote, &ctx.merged_there) {
        _ if landing => match &ctx.progress {
            Some(PrProgress::Signing { .. }) => "Signing unsigned commits on this Mac. Approve the Touch ID or signing prompt if shown.".to_owned(),
            Some(PrProgress::Pushing) => "Pushing signed commits to the pull request…".to_owned(),
            Some(PrProgress::CheckingMergeable) => "Waiting for GitHub to verify the pull request merges cleanly…".to_owned(),
            Some(PrProgress::Merging) => "Merging the pull request on GitHub…".to_owned(),
            _ => "Merging. The result shows here.".to_owned(),
        },
        _ if is_merged => match &ctx.merged_there { Some(p) => format!("Pull request #{} is merged on GitHub.", p.number), None => format!("This branch is in {base}.") },
        _ if let Some(hold) = ctx.hold.as_ref() => match hold {
            loom_core::readiness::Hold::After { title, .. } => format!("Land {title} first"),
            loom_core::readiness::Hold::Waiting { title, .. } => format!("Waiting on {title} to answer"),
            h @ (loom_core::readiness::Hold::AfterGone { .. } | loom_core::readiness::Hold::Loop { .. }) => h.words(),
        },
        (Some(why), _, _) => why.clone(),
        (_, Some(p), _) if draft => format!("Pull request #{} is a draft. Mark it ready for review on GitHub, then merge.", p.number),
        (_, _, Some(p)) if !prs_on => format!("Pull request #{} is already merged on GitHub. Turn on Pull requests in Settings to mark this thread merged.", p.number),
        (_, Some(_), _) | (_, _, Some(_)) if dirty => "The thread has uncommitted changes. Ask it to commit first.".to_owned(),
        (_, Some(p), _) if two_step && !p.failing_checks.is_empty() => format!("CI failing on PR #{}: {}. Fix before merging.", p.number, p.failing_checks.join(", ")),
        (_, Some(p), _) if two_step && !p.pending_checks.is_empty() => format!("{} still running ({}). Merge may wait or fail if required.", loom_core::words::plural(p.pending_checks.len(), "check"), p.pending_checks.join(", ")),
        (_, Some(p), _) if two_step && p.review.as_deref() == Some("Changes requested") => format!("Reviewer requested changes on pull request #{}", p.number),
        (_, Some(p), _) if two_step && p.review.as_deref() == Some("Review required") => format!("Pull request #{} still requires a review before merging", p.number),
        (_, Some(p), _) if two_step && p.unresolved_threads > 0 => format!("Pull request #{} has {}", p.number, loom_core::words::plural(p.unresolved_threads, "unresolved review thread")),
        (_, Some(p), _) => format!("Merge pull request #{} on GitHub with gh, then fast-forward your local {base} when it is clean", p.number),
        (_, _, Some(p)) => format!("Pull request #{} is already merged on GitHub. Mark this thread merged and fast-forward your local {base} when it is clean. Nothing is merged again.", p.number),
        _ => format!("Merge this branch into {base} locally. Nothing is pushed."),
    };
    let merge_help = if ctx.has(ReviewCtx::MARKED_DONE) && ctx.can_merge() { format!("This thread is marked done, but its branch is not in {base}. {merge_help}") } else { merge_help };
    let merge_label = match (&ctx.remote, &ctx.merged_there) {
        _ if landing => match &ctx.progress {
            Some(PrProgress::Signing { count }) if *count > 0 => format!("Signing {}…", loom_core::words::plural(*count, "commit")),
            Some(PrProgress::Signing { .. }) => "Signing…".to_owned(),
            Some(PrProgress::Pushing) => "Pushing…".to_owned(),
            Some(PrProgress::CheckingMergeable) => "Checking PR…".to_owned(),
            _ => "Merging…".to_owned(),
        },
        _ if is_merged => "Merged".to_owned(),
        (Some(p), _) if two_step => format!("Merge PR #{}", p.number),
        (Some(p), _) if ap_ready => format!("Sign & Merge PR #{}", p.number),
        (Some(p), _) => format!("Merge PR #{}", p.number),
        (None, Some(_)) => "Mark merged".to_owned(),
        (None, None) if ap_ready => "Sign & Merge locally".to_owned(),
        (None, None) => "Merge locally".to_owned(),
    };
    (merge_help, merge_label)
}

fn review_pr_action_copy(ctx: &ReviewCtx<'_>) -> (&'static str, &'static str, String, String) {
    let (landing, pr_live, pr_busy) = (ctx.has(ReviewCtx::LANDING), ctx.has(ReviewCtx::PR_LIVE), ctx.has(ReviewCtx::PR_BUSY));
    let pr_action_label = if !landing {
        match ctx.progress { Some(PrProgress::Pushing) => "Pushing…", Some(PrProgress::Opening) => "Opening PR…", _ if pr_live => "Push to PR", _ => "Open PR" }
    } else if pr_live { "Push to PR" } else { "Open PR" };
    let pr_action_help = if pr_busy { "Working on it. The result shows here." } else if pr_live { "Push this thread's new commits to its pull request" } else { "Push this thread's branch to origin and open a pull request on GitHub" };
    let sign_push_label = if !landing {
        match &ctx.progress {
            Some(PrProgress::Signing { count }) if *count > 0 => format!("Signing {}…", loom_core::words::plural(*count, "commit")),
            Some(PrProgress::Signing { .. }) => "Signing…".to_owned(),
            Some(PrProgress::Pushing) => "Pushing…".to_owned(),
            Some(PrProgress::Opening) => "Opening PR…".to_owned(),
            _ => "Sign & push PR".to_owned(),
        }
    } else { "Sign & push PR".to_owned() };
    let sign_push_help = if pr_busy { "Signing commits and pushing PR. The result shows here.".to_owned() }
        else if let Some(why) = &ctx.checks_wait { why.clone() }
        else if ctx.has(ReviewCtx::DIRTY) { "The thread has uncommitted changes. Ask it to commit first.".to_owned() }
        else if ctx.has(ReviewCtx::DRAFT) { "Sign commits, push with lease, and mark this Draft PR ready for review without merging".to_owned() }
        else if ctx.has(ReviewCtx::PR_HEAD_STALE) { "Sign new commits and lease-push to update the open pull request without merging".to_owned() }
        else { "Sign commits, push with lease, and open a Ready-for-review pull request without merging".to_owned() };
    (pr_action_label, pr_action_help, sign_push_label, sign_push_help)
}

fn review_merge_button(k: &Kit, ctx: &ReviewCtx<'_>, has_ask_verify: bool) -> (El, f32) {
    let (landing, is_merged, two_step, pr_live) = (ctx.has(ReviewCtx::LANDING), ctx.has(ReviewCtx::IS_MERGED), ctx.has(ReviewCtx::TWO_STEP), ctx.has(ReviewCtx::PR_LIVE));
    let (merge_help, merge_label) = review_merge_help_and_label(ctx);
    let (pr_shown, can_merge, two_step_needs_sp) = (ctx.pr_shown(), ctx.can_merge(), ctx.two_step_needs_sign_push());
    let two_step_pr_ready = ctx.remote.as_ref().is_some_and(|p| p.is_ready_to_merge()) && !ctx.has(ReviewCtx::PR_HEAD_STALE);
    let open_pr_primary = !two_step && pr_shown && !pr_live && !has_ask_verify && !landing;
    let merge_contrast = if two_step {
        if ctx.merged_there.is_some() { !has_ask_verify && !is_merged } else { !has_ask_verify && !two_step_needs_sp && two_step_pr_ready && can_merge }
    } else { !has_ask_verify && !open_pr_primary };
    let merge_target = if ctx.remote.is_some() || ctx.merged_there.is_some() { MergeTarget::GitHubPr } else { MergeTarget::LocalOnly };
    let (sl_m, th_m) = (ctx.slug.clone(), ctx.r.tid.clone());
    let merge_w = rune::text::measure(&merge_label, &[], k.ty.ui_medium, None).0 + 24.0;
    let merge = Button::new(merge_label)
        .variant(if merge_contrast { ButtonVariant::Contrast } else { ButtonVariant::Outline })
        .control_size(ControlSize::Regular)
        .disabled(!can_merge)
        .help(merge_help)
        .on_press(move |s: &mut UiState| s.press_merge(&sl_m, &th_m, merge_target))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("review-merge");
    (merge, merge_w)
}

#[expect(clippy::too_many_arguments, reason = "strip builder coordinates independent layout width, stack chip, and state pill inputs")]
fn review_strip_trail(s: &UiState, k: &Kit, ctx: &ReviewCtx<'_>, strip_w: f32, state_w: f32, sg_w: f32, stack_chip: Option<(El, f32)>, layer: &mut Vec<El>) -> (El, f32) {
    let (landing, is_merged, two_step, pr_live, pr_busy) = (ctx.has(ReviewCtx::LANDING), ctx.has(ReviewCtx::IS_MERGED), ctx.has(ReviewCtx::TWO_STEP), ctx.has(ReviewCtx::PR_LIVE), ctx.has(ReviewCtx::PR_BUSY));
    let ask_verify = (!ctx.unsettled.is_empty() && !is_merged && !landing).then(|| super::checks::ask_verify_button(k, &ctx.slug, &ctx.r.tid, &ctx.unsettled, ctx.head));
    let (merge, merge_w) = review_merge_button(k, ctx, ask_verify.is_some());
    let (pr_action_label, pr_action_help, sign_push_label, sign_push_help) = review_pr_action_copy(ctx);
    let (pr_shown, can_open_pr, two_step_needs_sp) = (ctx.pr_shown(), ctx.can_open_pr(), ctx.two_step_needs_sign_push());
    let open_pr_primary = !two_step && pr_shown && !pr_live && ask_verify.is_none() && !landing;
    let open_pr_in_menu = pr_shown && (ask_verify.is_some() || landing);
    let (actions_w, actions_n) = if ask_verify.is_some() {
        let ask_w = rune::text::measure("Ask to verify", &[], k.ty.ui_medium, None).0 + 24.0;
        if two_step { (ask_w, 1usize) } else { (ask_w + merge_w, 2usize) }
    } else if two_step && two_step_needs_sp && !landing { (rune::text::measure(&sign_push_label, &[], k.ty.ui_medium, None).0 + 24.0, 1usize) }
    else if pr_shown && !two_step && !open_pr_in_menu { (rune::text::measure(pr_action_label, &[], k.ty.ui_medium, None).0 + 24.0 + merge_w, 2usize) }
    else { (merge_w, 1usize) };
    let (mut trail, mut trail_w, mut trail_n) = (row().gap(4.0).center_y(), 0.0_f32, 0usize);
    if let Some((chip, chip_w)) = stack_chip { trail_w += chip_w; trail_n += 1; trail = trail.child(chip); }
    if let Some(p) = &ctx.pr {
        let full_lbl = pr_chip_label(p, PrChipState { stale_head: ctx.has(ReviewCtx::PR_HEAD_STALE), compact: false });
        let full_pr_w = rune::text::measure(&full_lbl, &[], k.ty.text_xsmall_medium, None).0 + 30.0;
        let est_trail = trail_w + full_pr_w + actions_w + 32.0 + ((trail_n + actions_n + 1) as f32) * 4.0;
        let min_lead = if trail_n > 0 { state_w + sg_w + 12.0 } else { state_w.min(54.0) + sg_w + 12.0 };
        let chip_state = PrChipState { stale_head: ctx.has(ReviewCtx::PR_HEAD_STALE), compact: strip_w - est_trail - 6.0 < min_lead };
        let chosen_lbl = if chip_state.compact { pr_chip_label(p, chip_state) } else { full_lbl };
        trail_w += rune::text::measure(&chosen_lbl, &[], k.ty.text_xsmall_medium, None).0 + 30.0;
        trail_n += 1;
        trail = trail.child(pr_chip(k, p, chip_state, &ctx.slug, &ctx.r.tid));
    }
    let menu_open_pr = open_pr_in_menu.then(|| {
        let lbl = if two_step && ask_verify.is_some() { if ctx.has(ReviewCtx::DRAFT) { "Push draft PR" } else { "Open draft PR" } } else { pr_action_label };
        let hlp = if two_step && ask_verify.is_some() { "Push unsigned commits to a Draft PR for early visibility while safeguards are open" } else { pr_action_help };
        (lbl, hlp, can_open_pr && !pr_busy)
    });
    if let Some(ask_btn) = ask_verify {
        trail = if two_step { trail.child(ask_btn) } else { trail.child(ask_btn).child(merge) };
    } else if two_step && two_step_needs_sp && !landing {
        let can_sp = can_open_pr && !pr_busy && ctx.checks_wait.is_none();
        trail = trail.child(review_sign_push_button(s, k, &ctx.slug, &ctx.r.tid, &sign_push_label, &sign_push_help, can_sp.then_some(true), pr_busy));
    } else if pr_shown && !two_step && !open_pr_in_menu {
        let pr_btn = review_pr_button(s, k, &ctx.slug, &ctx.r.tid, pr_action_label, pr_action_help, (can_open_pr && !pr_busy).then_some(open_pr_primary), pr_busy);
        trail = if open_pr_primary { trail.child(merge).child(pr_btn) } else { trail.child(pr_btn).child(merge) };
    } else {
        trail = trail.child(merge);
    }
    let overflow = review_menu(
        s, k, &ctx.slug, &ctx.r.tid, ctx.t, ctx.r,
        MenuFlags { phase: if is_merged { MenuLandPhase::Merged } else if landing { MenuLandPhase::Landing } else { MenuLandPhase::Open }, conflict: ctx.has(ReviewCtx::CONFLICT), has_unsettled: !ctx.unsettled.is_empty() },
        ctx.pr.as_ref(), &ctx.merged_there, menu_open_pr, layer,
    );
    (trail.child(overflow), trail_w + actions_w + 32.0 + ((trail_n + actions_n) as f32) * 4.0)
}

fn review_comments_and_adrift(s: &UiState, k: &Kit, ctx: &ReviewCtx<'_>, above: &mut Vec<El>) {
    let comments = s.review_comments();
    if !comments.is_empty() {
        let unsent = loom_core::comments::unsent(comments).len();
        let (sl, th) = (ctx.slug.clone(), ctx.r.tid.clone());
        let send = Button::new(if unsent > 0 { format!("Send comments ({unsent})") } else { "Send comments".to_owned() })
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Regular)
            .disabled(unsent == 0)
            .help("Post the open comments to this thread as one message of review feedback")
            .on_press(move |s: &mut UiState| s.send(Command::Comment { slug: sl.clone(), tid: th.clone(), op: CommentOp::Send }))
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key("review-send-comments");
        let sent = comments.iter().filter(|c| c.sent.is_some()).count();
        let mut count = loom_core::comments::count_text(comments);
        if sent > 0 { count.push_str(&format!(" · {} sent", loom_core::words::number(sent))); }
        let comment_bar = row()
            .key("review-comments")
            .w_full()
            .gap(10.0)
            .center_y()
            .child(text(count).key("review-comments-count").font(k.ty.small).color(if comments.iter().any(|c| c.is_open()) { k.c.text_base } else { k.c.text_muted }).nowrap())
            .child(trunc::end(theme::faint(k, "Hover a line to comment · Sent only when you send them"), "Hover a line to comment · Sent only when you send them").grow(1.0).shrink())
            .child(send);
        above.push(theme::motion::appear(slot(comment_bar), theme::motion::CARD));
    }
    let adrift: Vec<&DiffComment> = comments.iter().filter(|c| s.comment_place(c).placement().is_none()).collect();
    if !adrift.is_empty() {
        let mut list = col().key("review-adrift").w_full().max_w(theme::WIDE).gap(6.0).child(theme::faint(k, "On lines that are no longer in the diff:"));
        for c in adrift {
            list = list.child(comment_card(s, k, &ctx.slug, &ctx.r.tid, c, true, None));
        }
        above.push(col().w_full().px(INSET).pb(10.0).child(list));
    }
}

/// The open review comments of a live PR, each with a tick box, and one button that sends the
/// ticked ones to the thread.
fn pr_comments_card(s: &UiState, k: &Kit, ctx: &ReviewCtx<'_>) -> Option<El> {
    let p = ctx.remote.as_ref().filter(|p| p.state == PrState::Open && !p.comments.is_empty())?;
    let key_of = |n: &loom_core::pr::ReviewNote| format!("{}:{}:{}:{:?}:{}", ctx.r.tid, n.author, n.path, n.line, n.body);
    let chosen: Vec<loom_core::pr::ReviewNote> = p.comments.iter().filter(|n| !s.pr_comments_skipped.contains(&key_of(n))).cloned().collect();
    let (sl, th, number, count) = (ctx.slug.clone(), ctx.r.tid.clone(), p.number, chosen.len());
    let send = Button::new(format!("Ask thread to address {count}"))
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .disabled(count == 0)
        .help("Send the ticked comments to this thread as one message")
        .on_press(move |s: &mut UiState| {
            let text = loom_core::pr::review_notes_message(number, &chosen.iter().collect::<Vec<_>>());
            s.send(Command::Send { slug: sl.clone(), target: loom_core::hub::Target::Thread(th.clone()), text, mode: loom_core::hub::SendMode::Queue });
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key("review-pr-comments-send");
    let head = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(text(format!("Open comments on PR #{number}")).font(k.ty.ui_medium).color(k.c.text_base).grow(1.0).shrink())
        .child(send);
    let mut card = theme::lifted_card(k).key("review-pr-comments").max_w(theme::WIDE).px(theme::CARD_PAD).py(10.0).gap(8.0).child(head);
    for (i, n) in p.comments.iter().enumerate() {
        let key = key_of(n);
        let on = !s.pr_comments_skipped.contains(&key);
        let line = n.line.map_or_else(String::new, |l| format!(":{l}"));
        card = card.child(
            rune_kit::Checkbox::new(on)
                .label(format!("{}{line} · {}", n.path, n.author))
                .on_toggle(move |s: &mut UiState| {
                    if !s.pr_comments_skipped.remove(&key) {
                        s.pr_comments_skipped.insert(key.clone());
                    }
                })
                .build(k)
                .key(format!("review-pr-comment:{i}")),
        )
        .child(row().w_full().pl(28.0).child(text(n.body.clone()).key(format!("review-pr-comment-body:{i}")).font(k.ty.caption()).color(k.c.text_muted).wrap_anywhere().w_full().min_w(0.0)));
    }
    if p.unresolved_threads > p.comments.len() {
        card = card.child(theme::faint(k, format!("{} more on GitHub.", p.unresolved_threads - p.comments.len())));
    }
    Some(card)
}

/// A PR whose base moved under it (its parent landed): say so, and offer the push that rebases.
fn base_stale_banner(k: &Kit, ctx: &ReviewCtx<'_>) -> Option<El> {
    let p = ctx.remote.as_ref().filter(|p| p.state == PrState::Open && ctx.t.is_some_and(|t| t.autopilot_state.base_stale))?;
    let sign_push_help = review_pr_action_copy(ctx).3;
    let two_step = ctx.has(ReviewCtx::TWO_STEP);
        let base = p.base_ref.clone().unwrap_or_else(|| "its base".to_owned());
        let (sl, th) = (ctx.slug.clone(), ctx.r.tid.clone());
        let rebase = two_step.then(|| {
            Button::new("Sign & push PR")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .disabled(!ctx.can_open_pr() || ctx.has(ReviewCtx::PR_BUSY) || ctx.checks_wait.is_some())
                .help(sign_push_help.to_owned())
                .on_press(move |s: &mut UiState| s.press_sign_and_push_pr(&sl, &th))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("review-pr-rebase-push")
        });
        Some(slot(theme::banner(k, k.c.warning.icon, format!("PR #{} is behind {base}. Its commits need a rebase before they land.", p.number), rebase).key("review-pr-base-stale")))
}

fn review_pr_banners(k: &Kit, ctx: &ReviewCtx<'_>, above: &mut Vec<El>) {
    let (_, pr_action_help, _, sign_push_help) = review_pr_action_copy(ctx);
    let two_step = ctx.has(ReviewCtx::TWO_STEP);
    if let Some(PrProgress::Failed(why)) = &ctx.progress && ctx.pr_shown() {
        let (msg, retry_label) = match &ctx.pr {
            Some(p) if p.is_live() => (format!("Push to PR #{} failed: {why}", p.number), "Retry push"),
            _ => (format!("Pull request not opened: {why}"), "Retry"),
        };
        let (sl, th) = (ctx.slug.clone(), ctx.r.tid.clone());
        let retry_sign = two_step && ctx.checks_wait.is_none();
        let retry = Button::new(retry_label)
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Regular)
            .disabled(!ctx.can_open_pr() || ctx.has(ReviewCtx::PR_BUSY))
            .help(if retry_sign { sign_push_help.clone() } else { pr_action_help.to_owned() })
            .on_press(move |s: &mut UiState| if retry_sign { s.press_sign_and_push_pr(&sl, &th) } else { s.press_open_pr(&sl, &th) })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key("review-pr-retry");
        above.push(slot(theme::banner(k, k.c.danger.icon, msg, Some(retry)).key("review-pr-failed")));
    }
    above.extend(base_stale_banner(k, ctx));
    if two_step && !ctx.has(ReviewCtx::IS_MERGED) && !ctx.has(ReviewCtx::LANDING) && !ctx.has(ReviewCtx::PR_HEAD_STALE)
        && let Some(p) = ctx.remote.as_ref().filter(|p| p.state == PrState::Open)
    {
        if !p.failing_checks.is_empty() {
            let jobs = p.failing_checks.join(", ");
            let (sl_f, th_f, pr_num, jobs_msg) = (ctx.slug.clone(), ctx.r.tid.clone(), p.number, jobs.clone());
            let ask_fix = Button::new("Ask thread to fix")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .help("Send a message asking this thread to fix the failing CI checks")
                .on_press(move |s: &mut UiState| {
                    s.send(Command::Send { slug: sl_f.clone(), target: loom_core::hub::Target::Thread(th_f.clone()), text: format!("CI is failing on PR #{pr_num}: {jobs_msg}. Investigate and fix the failing checks."), mode: loom_core::hub::SendMode::Queue });
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("review-pr-ask-fix");
            above.push(slot(theme::banner(k, k.c.danger.icon, format!("CI failing on PR #{}: {jobs}. New commits will require re-verification and Sign & push PR.", p.number), Some(ask_fix)).key("review-pr-ci-failing")));
        } else if p.review.as_deref() == Some("Changes requested") {
            let threads_note = if p.unresolved_threads > 0 { format!(" ({})", loom_core::words::plural(p.unresolved_threads, "unresolved review thread")) } else { String::new() };
            above.push(slot(theme::banner(k, k.c.warning.icon, format!("Changes requested on PR #{}{threads_note}. Address feedback in the thread, then run Sign & push PR.", p.number), None).key("review-pr-changes-req")));
        } else if !p.pending_checks.is_empty() {
            above.push(slot(theme::banner(k, theme::state_color(k, DisplayState::Working), format!("PR #{} open · {} of {} CI checks passed ({} running: {}). Commits are already signed.", p.number, p.passed_checks, p.ci_total(), p.pending_checks.len(), p.pending_checks.join(", ")), None).key("review-pr-ci-pending")));
        }
    }
}

fn review_above_sections(s: &UiState, k: &Kit, ctx: &ReviewCtx<'_>, stack_verdict: Option<&loom_core::readiness::StackVerdict>, layer: &mut Vec<El>) -> Vec<El> {
    let mut above = Vec::new();
    let is_merged = ctx.has(ReviewCtx::IS_MERGED);
    if let Some(h) = &ctx.hold { above.push(slot(after_banner(s, k, &ctx.r.tid, h, stack_verdict))); }
    if let Some(sg) = super::checks::review_section(s, k, &ctx.r.tid, !is_merged, layer) { above.push(sg); }
    if let Some(rec) = super::advisor::receipt_line(s, k, &ctx.r.tid, ctx.head, "review") { above.push(slot(rec)); }
    if let Some(mt) = modified_tests_section(k, &ctx.r.modified_tests, ctx.r.sections.modified_tests_open) { above.push(slot(mt)); }
    if let Some(sil) = ctx.t.and_then(|t| silenced_section(k, &t.silenced_tests)) { above.push(sil); }
    if let Some(ver) = verification_section(s, k, ctx.r) { above.push(slot(ver)); }
    review_comments_and_adrift(s, k, ctx, &mut above);
    review_pr_banners(k, ctx, &mut above);
    if let Some(card) = pr_comments_card(s, k, ctx) { above.push(slot(card)); }
    if let Some(banner) = base_ahead_banner(s, k, &ctx.slug, ctx.t, is_merged) { above.push(slot(banner)); }
    if let Some(why) = &ctx.r.blocker && !is_merged && ctx.remote.is_none() && ctx.merged_there.is_none() {
        above.push(slot(theme::banner(k, k.c.warning.icon, format!("In-app merge is unavailable: {why} You can still copy the merge command."), None).key("review-blocker")));
    }
    if ctx.has(ReviewCtx::CONFLICT) && let Some(t) = ctx.t {
        let msg = match ctx.conflict_kind {
            loom_core::readiness::Conflict::GitHub(n) => format!("Pull request #{n} conflicts with {}. Ask the thread to rebase onto origin/{}.", ctx.base, ctx.base),
            loom_core::readiness::Conflict::None | loom_core::readiness::Conflict::LocalMerge => format!("{}. The merge was aborted and {} is unchanged.", t.reason(), ctx.base),
        };
        above.push(slot(theme::banner(k, k.c.danger.icon, msg, None).key("review-conflict")));
    }
    above
}

fn review_diff_view(s: &UiState, k: &Kit, ctx: &ReviewCtx<'_>, centre_w: f32) -> El {
    if ctx.r.empty {
        return col()
            .key("review-empty")
            .w_full()
            .grow(1.0)
            .center()
            .gap(6.0)
            .child(crate::dither::loom_illustration(96.0, 60.0, k.c.text_faint))
            .child(text("No changes").font(k.ty.ui_medium).color(k.c.text_base))
            .child(theme::muted(k, "This thread has not changed any files relative to its base."));
    }
    let (kc, sl, th) = (k.clone(), ctx.slug.clone(), ctx.r.tid.clone());
    let wrapped = s.diff.wrap();
    let seed_key = (s.diff.rev(), s.diff.files().as_ptr() as usize, wrapped, centre_w.to_bits());
    let diff_overflows = s.diff_fade.sync_seed(seed_key, || diff_overflows_x(s, k, centre_w));
    let (fade_scroll, fade_row) = (s.diff_fade.right.clone(), s.diff_fade.right.clone());
    let (row_kit, header_kit) = (k.clone(), k.clone());
    let marked = ctx.r.advisor_step.and_then(|idx| s.finding_place(idx)).map(|(f, at, _)| (f, at));
    let can_nit_edit = ctx.t.is_some_and(|t| t.branch().is_some())
        && !matches!(ctx.state, StateKind::Working | StateKind::Landing | StateKind::Resolved)
        && !ctx.has(ReviewCtx::LANDING)
        && !ctx.has(ReviewCtx::IS_MERGED);
    let deco_cfg = RowDecoCfg { centre_w, diff_overflows, can_nit_edit };
    col().w_full().grow(1.0).min_h(0.0).child(
        DiffView::new(|s: &UiState| &s.diff, |s: &mut UiState| &mut s.diff)
            .key("review-diff")
            .look(diff_look(k))
            .scroll_bar(true)
            .file_header(move |s: &UiState, fi: usize, collapsed: bool| review_file_header(s, &header_kit, fi, collapsed))
            .marked_line(move |_s: &UiState, file: usize, side: Side, line: u32| marked.is_some_and(|(f, at)| f == file && at.side == side && at.line == line))
            .on_scroll_offset(move |pos| { fade_scroll.set(((if wrapped { 0.0 } else { (pos.max[0] - pos.offset[0]).max(0.0) }) / 15.0).clamp(0.0, 1.0)); })
            .decorate_row(move |s: &UiState, meta: DiffRowMeta, row_el: El| decorate_diff_row(s, &row_kit, meta, row_el, deco_cfg, &fade_row))
            .annotation(move |s: &UiState, a: &Annotation| annotation(&kc, s, &sl, &th, a))
            .build(s, k),
    )
}

/// Cap the scrollable Review header cards region above the diff so tall expanded cards always
/// scroll smoothly and never starve the virtualized diff below of viewport room.
pub fn review_above_cap(body_h: f32) -> f32 {
    let h = body_h.max(0.0);
    (h * 0.52).min((h - 220.0).max(h * 0.45)).max(120.0_f32.min(h * 0.5))
}

pub fn view(s: &UiState, k: &Kit, centre_w: f32, centre_h: f32, layer: &mut Vec<El>) -> El {
    let Some(r) = &s.review else { return col() };
    let ctx = build_review_ctx(s, r);
    let (state_label, state_ink, state_help, strip_ink) = review_state_info(k, &ctx);
    let strip_w = (centre_w - 2.0 * INSET).max(240.0);
    let state_w = rune::text::measure(state_label, &[], k.ty.text_xsmall_medium, None).0 + 16.0;
    let label_el = trunc::end(text(state_label).font(k.ty.text_xsmall_medium).color(state_ink).nowrap(), state_label.to_owned()).shrink().min_w(0.0);
    let pill = row().key("review-state").h(20.0).px(8.0).center_y().radius(10.0).fill(state_ink.alpha(0.13)).shrink().min_w(state_w.min(44.0)).child(label_el);
    let state_pill = state_help.map_or(pill.clone(), |tip| pill.help(tip));
    let review_sg_chip = super::checks::review_chip(s, k, &r.tid, !ctx.has(ReviewCtx::IS_MERGED), layer);
    let sg_w = if review_sg_chip.is_some() { 62.0 } else { 0.0 };
    let (stack_chip, stack_verdict) = review_stack_chip(s, k, ctx.t);
    if s.review_load == crate::state::ReviewLoad::Loading {
        let mut loading_trail = row().gap(4.0).center_y().children(stack_chip.map(|(c, _)| c));
        if let Some(p) = &ctx.pr {
            loading_trail = loading_trail.child(pr_chip(k, p, PrChipState { stale_head: ctx.has(ReviewCtx::PR_HEAD_STALE), compact: false }, &ctx.slug, &r.tid));
        }
        let loading_branch_w = (strip_w - state_w - sg_w - 16.0).max(78.0);
        let lead = row().grow(1.0).shrink().min_w(0.0).gap(6.0).center_y().clip_rounded(0.0).child(state_pill).children(branch_base_chip(k, ctx.t, &ctx.base, loading_branch_w)).children(review_sg_chip);
        let wait = col().key("review-loading").w_full().grow(1.0).center().gap(8.0).role("status").label("Loading the changes").child(crate::dither::live(s, k.c.text_muted, k.c.text_accent)).child(theme::muted(k, "Loading the changes…"));
        return col().key("review").w_full().h_full().min_h(0.0).child(header_strip(k, strip_ink, lead, loading_trail)).child(wait);
    }
    let files = s.diff.files();
    let (adds, dels) = files.iter().fold((0, 0), |(a, d), f| (a + f.additions(), d + f.deletions()));
    let (trail, trail_w) = review_strip_trail(s, k, &ctx, strip_w, state_w, sg_w, stack_chip, layer);
    let lead_budget = (strip_w - trail_w - 6.0).max(0.0);
    let mono = theme::mono(k.ty.text_xsmall);
    let adds_dels_w = rune::text::measure(&format!("+{adds}"), &[], mono, None).0 + rune::text::measure(&format!("−{dels}"), &[], mono, None).0 + 4.0;
    let facts_full_w = rune::text::measure(&loom_core::words::plural(files.len(), "file"), &[], mono, None).0 + 4.0 + adds_dels_w;
    let base_w = state_w + sg_w;
    let (show_facts, compact_facts) = if base_w + 4.0 + facts_full_w <= lead_budget { (true, false) } else if state_w.min(44.0) + sg_w + 4.0 + adds_dels_w <= lead_budget { (true, true) } else { (false, true) };
    let used_lead = base_w + if show_facts { 4.0 + if compact_facts { adds_dels_w } else { facts_full_w } } else { 0.0 };
    let mut lead = row().key("review-strip-lead").grow(1.0).shrink().min_w(0.0).gap(4.0).center_y().clip_rounded(0.0).child(state_pill);
    let branch_avail = lead_budget - used_lead;
    if branch_avail >= 78.0 { lead = lead.children(branch_base_chip(k, ctx.t, &ctx.base, (branch_avail - 4.0).max(78.0))); }
    lead = lead.children(review_sg_chip);
    if show_facts { lead = lead.child(diff_counts(k, files.len(), adds, dels, compact_facts)); }
    let strip = header_strip(k, strip_ink, lead, trail);
    let above = review_above_sections(s, k, &ctx, stack_verdict.as_ref(), layer);
    let mut content = col()
        .key("review-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .transition(rune::Transition::opacity())
        .transition_motion(theme::motion::ease_out(theme::motion::CARD), theme::motion::ease_out(theme::motion::CARD * theme::motion::EXIT_RATIO));
    if !above.is_empty() {
        let body_h = rune::memo::layout("review-body").map(|r| r[3]).unwrap_or_else(|| (centre_h - theme::STRIP).max(240.0));
        let above_list = col().key("review-above-list").w_full().pt(10.0).children(above);
        content = content.child(k.scroll_bar(col().key("review-above-scroll").w_full().max_h(review_above_cap(body_h)).min_h(0.0).shrink().scroll(rune::ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(above_list)));
    }
    col().key("review").w_full().h_full().min_h(0.0).child(strip).child(content.child(review_diff_view(s, k, &ctx, centre_w)))
}

/// File path display for [`review_file_header`]: middle-truncated with full path tooltip,
/// showing `old → new` for renamed and copied files.
fn file_header_path(file: &FileDiff, k: &Kit, label_font: TextStyle) -> El {
    let path_el = |p: &str, c: Color| trunc::middle(text(p.to_owned()).font(label_font).color(c), p.to_owned()).min_w(0.0).shrink();
    let moved = matches!(file.status, FileStatus::Renamed | FileStatus::Copied);
    let mut name = row().key("path").center_y().gap(6.0).min_w(0.0).shrink();
    if moved
        && let (Some(a), Some(b)) = (file.old_path.as_deref(), file.new_path.as_deref())
    {
        name = name
            .child(path_el(a, k.c.text_muted).key("old"))
            .child(text("→").font(label_font).color(k.c.text_faint).key("arrow"))
            .child(path_el(b, k.c.text_base).key("new"));
    } else {
        name = name.child(path_el(file.path(), k.c.text_base).key("new"));
    }
    name
}

/// Custom `DiffView::file_header` with a keyboard-focusable, file-scoped collapse/expand
/// disclosure (`review-file-toggle:{fi}`), preserving status badge, mode change, counts,
/// `declared_write_badge`, and `diff_tier_tag`.
fn review_file_header(s: &UiState, k: &Kit, fi: usize, collapsed: bool) -> El {
    let Some(file) = s.diff.files().get(fi) else { return row() };
    let has_declared = s.review.as_ref().is_some_and(|r| !r.declared_writes.is_empty());
    let path_str = file.path();
    let toggle_label = if collapsed { format!("Expand {path_str}") } else { format!("Collapse {path_str}") };
    let chev = if collapsed { k.glyph.triangle_right } else { k.glyph.triangle_down };
    let toggle = k
        .interactive(k.focus_ring(
            row()
                .key(format!("review-file-toggle:{fi}"))
                .size(24.0, 24.0)
                .center()
                .radius(6.0)
                .cursor(rune::Cursor::Pointer)
                .role("button")
                .label(toggle_label.clone())
                .help(toggle_label)
                .expanded(!collapsed)
                .focusable(true)
                .child(rune::icon(chev, 16.0).color(k.c.text_muted).a11y_hidden()),
            2.0,
            -2.0,
        ))
        .press_scale(theme::motion::PRESS_SCALE)
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            let next = !s.diff.collapsed(fi);
            s.diff.set_collapsed(fi, next);
            if s.diff.sticky_file() == Some(fi) {
                s.diff.scroll_to_file(fi, tx);
            }
        });
    let label_font = TextStyle { size: k.text_size(13.0), line_height: k.text_size(20.0), ..k.ty.ui_medium };
    let small_font = TextStyle { size: k.text_size(12.0), line_height: k.text_size(16.0), ..k.ty.mono };
    let (add_ink, del_ink) = (k.roles.added.unwrap_or(k.c.success.fg), k.roles.removed.unwrap_or(k.c.danger.fg));
    let status_badge = match file.status {
        FileStatus::Added => Some(("Added", add_ink)),
        FileStatus::Deleted => Some(("Deleted", del_ink)),
        FileStatus::Renamed => Some(("Renamed", k.c.text_muted)),
        FileStatus::Copied => Some(("Copied", k.c.text_muted)),
        FileStatus::Modified => None,
    };
    let mut inner = row().w_full().grow(1.0).px(10.0).gap(8.0).center_y().child(toggle).child(file_header_path(file, k, label_font));
    if let Some((word, color)) = status_badge {
        inner = inner.child(text(word).font(small_font).color(color).nowrap().key("status"));
    }
    if let (Some(a), Some(b)) = (&file.old_mode, &file.new_mode) && a != b {
        inner = inner.child(text(format!("{a} → {b}")).font(small_font).color(k.c.text_faint).nowrap().key("mode"));
    }
    inner = inner.child(row().key("space").grow(1.0).a11y_hidden());
    let (adds, dels) = (file.additions(), file.deletions());
    if adds > 0 { inner = inner.child(text(format!("+{adds}")).font(small_font).color(add_ink).nowrap().key("adds")); }
    if dels > 0 { inner = inner.child(text(format!("−{dels}")).font(small_font).color(del_ink).nowrap().key("dels")); }
    let tier = diff_tier_tag(s, k, fi);
    if has_declared || tier.is_some() {
        let mut actions = row().gap(4.0).center_y();
        if has_declared { actions = actions.child(declared_write_badge(s, k, fi)); }
        if let Some(tag) = tier { actions = actions.child(tag); }
        inner = inner.child(actions);
    }
    let top_border = if fi > 0 && s.diff.sticky_file() != Some(fi) { 1.0 } else { 0.0 };
    col().w_full().h_full().min_w(0.0).fill(k.c.layer_01).border_sides([top_border, 0.0, 1.0, 0.0], k.c.border_weak).child(inner)
}

/// Badge a diff file header in Review Changes as written by a turn's Write/Edit tool calls vs
/// changed only in git (e.g. shell command or external edit).
fn declared_write_badge(s: &UiState, k: &Kit, fi: usize) -> El {
    let Some(file) = s.diff.files().get(fi) else { return row() };
    let path = file.new_path.as_deref().or(file.old_path.as_deref()).unwrap_or_default().trim_start_matches("./");
    let declared = s.review.as_ref().is_some_and(|r| r.declared_writes.iter().any(|p| p == path));
    let badge = if declared {
        theme::pill(k, "Turn edit", k.c.text_muted)
            .key(format!("review-file-origin:{fi}"))
            .help("Written or edited by a succeeded Write/Edit tool call during a turn")
    } else {
        theme::pill(k, "Git only", k.c.warning.icon)
            .key(format!("review-file-origin:{fi}"))
            .help("Present in git diff without a declared Write/Edit tool call (shell command or external edit)")
    };
    // Wrap so DiffView's `.key("actions")` on the returned element preserves `review-file-origin:{fi}`.
    row().center_y().child(badge)
}

/// OKLab tint matching `rune_kit`'s `DiffLook::from_kit` gap background calculation.
fn oklab_tint(base: Color, hue: Color, t: f32) -> Color {
    let [a, b] = [base.to_oklab(), hue.to_oklab()];
    Color::from_oklab([0, 1, 2, 3].map(|i| if i == 3 { a[3] } else { a[i] + (b[i] - a[i]) * t }))
}

/// Monospace styles matching `rune_kit`'s `DiffView` (`look.rs`: 13 pt code, 12 pt gap header).
fn diff_fonts(k: &Kit) -> (TextStyle, TextStyle, f32) {
    let code = TextStyle { size: k.text_size(13.0), line_height: k.text_size(20.0), ..k.ty.mono };
    let small = TextStyle { size: k.text_size(12.0), line_height: k.text_size(16.0), ..k.ty.mono };
    let adv = rune::text::measure("0", &[], code, None).0;
    (code, small, adv)
}

/// Exact unified gutter width for `file` matching `rune_kit`'s `DiffView::annotation_gutter_w`
/// (`BAR (3) + 2 * ceil(digits.max(3) * adv + 16)`).
fn unified_gutter_w(file: &FileDiff, adv: f32) -> f32 {
    let max_line = file
        .hunks
        .iter()
        .flat_map(|h| h.lines.iter())
        .fold(0u32, |m, l| m.max(l.old.unwrap_or(0)).max(l.new.unwrap_or(0)));
    let digits = (max_line.max(1).ilog10() + 1).max(3);
    3.0 + 2.0 * ((digits as f32) * adv + 16.0).ceil()
}

/// True when any visible unwrapped diff line exceeds `centre_w`; cached per `(rev, ptr, wrap, w)`
/// in `UiState::diff_fade` so rebuilds never re-scan diff lines on every frame.
fn diff_overflows_x(s: &UiState, k: &Kit, centre_w: f32) -> bool {
    let (code_font, _, adv) = diff_fonts(k);
    s.diff.files().iter().enumerate().any(|(fi, f)| {
        if s.diff.collapsed(fi) {
            return false;
        }
        let avail = (centre_w - unified_gutter_w(f, adv) - 12.0).max(0.0);
        f.hunks.iter().any(|h| {
            h.lines.iter().any(|l| {
                // Fast upper-bound filter before Parley shaping; tabs expand up to 4 cols.
                ((l.text.len() as f32) * adv > avail || l.text.contains('\t'))
                    && rune::text::measure(&l.text, &[], code_font, None).0 > avail
            })
        })
    })
}

/// Exact row fill for a unified diff line (Context / Added / Removed), matching `DiffLook::from_kit`.
fn diff_line_bg(k: &Kit, old_line: Option<u32>, new_line: Option<u32>) -> Color {
    let bg = k.c.bg_base;
    let strength = if k.dark { 0.13 } else { 0.10 };
    match (old_line, new_line) {
        (None, Some(_)) => oklab_tint(bg, k.role_color(TextRole::Added), strength),
        (Some(_), None) => oklab_tint(bg, k.role_color(TextRole::Removed), strength),
        _ => bg,
    }
}

#[derive(Clone, Copy)]
struct RowDecoCfg {
    centre_w: f32,
    diff_overflows: bool,
    can_nit_edit: bool,
}

/// Resolve the line range for a keyboard/row comment button: uses the current selection when `at`
/// sits inside it, otherwise comments on that single line.
fn comment_range_for(diff: &rune_kit::diff::DiffState, fi: usize, at: LineRef) -> rune_kit::diff::LineRange {
    if let Some(sel) = diff.selection()
        && sel.file == fi
        && sel.start.side == at.side
        && sel.end.side == at.side
    {
        let (lo, hi) = (sel.start.line.min(sel.end.line), sel.start.line.max(sel.end.line));
        if (lo..=hi).contains(&at.line) {
            return sel;
        }
    }
    rune_kit::diff::LineRange::line(fi, at)
}

/// Hover/focus-revealed row actions on diff lines: keyboard-focusable file/line-scoped Comment
/// button (`diff-comment:{fi}:{line}`, or `:old:{line}` on removed lines) beside the 1-line inline
/// Edit trigger (`diff-edit:{fi}:{line}`) on eligible `Side::New` lines.
fn diff_row_actions(s: &UiState, k: &Kit, file: &FileDiff, meta: DiffRowMeta, can_nit_edit: bool) -> Option<El> {
    let fi = meta.file;
    let path = file.path();
    let (side, line, comment_key, comment_label, slot_key) = match (meta.new_line, meta.old_line) {
        (Some(n), _) => (Side::New, n, format!("diff-comment:{fi}:{n}"), format!("Comment on {path} line {n}"), format!("diff-edit-slot:{fi}:{n}")),
        (None, Some(o)) => (Side::Old, o, format!("diff-comment:{fi}:old:{o}"), format!("Comment on {path} removed line {o}"), format!("diff-comment-slot:{fi}:old:{o}")),
        (None, None) => return None,
    };
    let cside = match side {
        Side::Old => loom_core::comments::Side::Old,
        Side::New => loom_core::comments::Side::New,
    };
    let drafting_here = s.comment_draft.as_ref().is_some_and(|d| d.path == path && d.side == cside && d.line == line);
    let mut buttons: Vec<El> = Vec::with_capacity(2);
    if !drafting_here {
        let at = LineRef::new(side, line);
        buttons.push(
            theme::icon_button(k, &theme::ANNOTATE, comment_label)
                .row()
                .on_press(move |s: &mut UiState, tx: &mut Tx| {
                    let range = comment_range_for(&s.diff, fi, at);
                    s.begin_comment(range);
                    tx.focus_when_shown("comment-draft-input", false);
                })
                .build()
                .key(comment_key),
        );
    }
    if can_nit_edit
        && !file.binary
        && file.status != FileStatus::Deleted
        && let Some(new_line) = meta.new_line
        && !s.nit_edit.as_ref().is_some_and(|ne| ne.path == path && ne.line == new_line)
    {
        buttons.push(
            theme::icon_button(k, &theme::EDIT, format!("Edit line {new_line} in worktree"))
                .row()
                .on_press(move |s: &mut UiState, tx: &mut Tx| {
                    s.begin_nit_edit(fi, new_line);
                    tx.focus_when_shown("nit-edit-input", false);
                })
                .build()
                .key(format!("diff-edit:{fi}:{new_line}")),
        );
    }
    if buttons.is_empty() {
        return None;
    }
    let bg = diff_line_bg(k, meta.old_line, meta.new_line);
    let slot = row().key(slot_key).h(20.0).pl(4.0).pr(6.0).gap(2.0).center_y().radius(k.radius.sm).fill(bg.alpha(0.92)).group_opacity(0.0, 1.0).children(buttons);
    Some(if s.diff.wrap() { slot.pin(None, Some(0.0), Some(0.0), None) } else { slot.sticky_right(0.0) })
}

fn diff_end_fade(bg: Color, sticky: bool) -> El {
    let e = rune::el()
        .key("diff-edge-fade")
        .w(theme::SCROLL_FADE)
        .linear_gradient(-std::f32::consts::FRAC_PI_2, [(0.0, bg), (0.35, bg), (1.0, bg.alpha(0.0))])
        .a11y_hidden();
    if sticky { e.self_stretch().sticky_right(0.0) } else { e.pin(None, Some(0.0), Some(0.0), Some(0.0)) }
}

/// F-01: Soft trailing `theme::SCROLL_FADE` (20 pt) gradient on overflowing diff lines and `@@`
/// hunk gap headers, plus the hover/focus-revealed row Comment and inline Edit triggers.
fn decorate_diff_row(s: &UiState, k: &Kit, meta: DiffRowMeta, mut row_el: El, cfg: RowDecoCfg, fade_right: &rune::Live<f32>) -> El {
    let Some(file) = s.diff.files().get(meta.file) else { return row_el };
    let (code_font, small_font, adv) = diff_fonts(k);
    match meta.kind {
        DiffRowKind::Line => {
            if !s.diff.wrap() && cfg.diff_overflows {
                let has_ann = !s.diff.annotations().is_empty()
                    && s.diff.annotations().iter().any(|a| {
                        a.file == meta.file && ((a.at.side == Side::Old && Some(a.at.line) == meta.old_line) || (a.at.side == Side::New && Some(a.at.line) == meta.new_line))
                    });
                if !has_ann {
                    let at = match (meta.old_line, meta.new_line) {
                        (Some(o), None) => Some(LineRef::new(Side::Old, o)),
                        (_, Some(n)) => Some(LineRef::new(Side::New, n)),
                        (None, None) => None,
                    };
                    let line_w = at.and_then(|lr| s.diff.line_text(meta.file, lr)).map_or(0.0, |t| rune::text::measure(t, &[], code_font, None).0);
                    if unified_gutter_w(file, adv) + 12.0 + line_w > cfg.centre_w {
                        row_el = row_el.child(diff_end_fade(diff_line_bg(k, meta.old_line, meta.new_line), true).live_opacity(fade_right));
                    }
                }
            }
            if let Some(slot) = diff_row_actions(s, k, file, meta, cfg.can_nit_edit) {
                row_el = row_el.child(slot);
            }
            row_el
        }
        DiffRowKind::Gap(gap_idx) => {
            let Some(header) = file.hunks.get(gap_idx).map(|h| h.header()) else { return row_el };
            let hidden = s.diff.hidden(meta.file, gap_idx).unwrap_or(0);
            let count_w = if hidden > 0 {
                let lbl = if hidden == 1 { "1 unchanged line".to_owned() } else { format!("{hidden} unchanged lines") };
                24.0 + rune::text::measure(&lbl, &[], small_font, None).0
            } else {
                0.0
            };
            let header_w = rune::text::measure(&header, &[], small_font, None).0;
            if unified_gutter_w(file, adv) + 12.0 + count_w + header_w <= cfg.centre_w {
                return row_el;
            }
            let gap_bg = oklab_tint(k.c.bg_base, k.c.info.icon, if k.dark { 0.1 } else { 0.06 });
            row_el.clip_rounded(0.0).help(header).child(diff_end_fade(gap_bg, !s.diff.wrap()))
        }
        DiffRowKind::FileHeader | DiffRowKind::FileNote => row_el,
    }
}

/// Uniform horizontal wrapper for Review banners, receipts, and bars: `px(16)` inset, capped at
/// `theme::WIDE` (1,040 pt) so rows never stretch across ultra-wide monitors.
fn slot(inner: El) -> El {
    col().w_full().px(INSET).pb(10.0).child(inner.max_w(theme::WIDE))
}

/// The 40 pt Review strip under the toolbar: exact height of `thread::strip` (`theme::STRIP`).
fn header_strip(k: &Kit, _edge_ink: rune::Color, lead: El, trail: El) -> El {
    col()
        .key("review-header")
        .w_full()
        .h(theme::STRIP)
        .clip_rounded(0.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_weak)
        .child(
            row()
                .key("review-summary")
                .w_full()
                .h(24.0)
                .px(INSET)
                .gap(6.0)
                .center_y()
                .child(lead)
                .child(trail)
                .py(8.0),
        )
}

/// `branch → base` chip in Value Path ink: copies the branch name on press, uses available strip
/// width before middle-truncating, and shows the full `branch → base` in its tooltip.
fn branch_base_chip(k: &Kit, t: Option<&ThreadMeta>, base: &str, max_w: f32) -> Option<El> {
    let branch = t.and_then(|t| t.branch())?;
    let ink = theme::value_inks(k).path;
    let display = format!("{branch} → {base}");
    let words = trunc::middle(theme::tech(k, display.clone()).color(ink).key("review-branch-text"), display).shrink().min_w(0.0);
    let chip = theme::inked_badge(k, Some(&theme::BRANCH), words, ink).key("review-branch").shrink().min_w(0.0).max_w(max_w);
    let branch_owned = branch.to_owned();
    Some(
        k.interactive(
            chip.role("button")
                .label(format!("Copy branch {branch}"))
                .help(format!("Copy branch {branch} (base: {base})"))
                .focusable(true),
        )
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            tx.copy(branch_owned.clone());
            s.toast("Copied the branch name");
        }),
    )
}

/// Tabular monospace diff stats: file count + green `+adds` + red `−dels` (or `+adds −dels` when
/// compact, keeping the full file count in its tooltip).
fn diff_look(k: &Kit) -> rune_kit::diff::DiffLook {
    let look = rune_kit::diff::DiffLook::from_kit(k);
    if k.dark { return look; }
    let (bg, add, del) = (k.c.bg_base, k.role_color(rune_kit::TextRole::Added), k.role_color(rune_kit::TextRole::Removed));
    look.added(bg.mix(add, 0.13), bg.mix(add, 0.20), bg.mix(add, 0.36)).removed(bg.mix(del, 0.13), bg.mix(del, 0.20), bg.mix(del, 0.36))
}

fn diff_counts(k: &Kit, files: usize, adds: usize, dels: usize, compact: bool) -> El {
    let file_words = loom_core::words::plural(files, "file");
    let tip = format!("{} · +{adds} −{dels}", loom_core::words::phrase(files, "file", "changed"));
    let mut r = row().key("review-facts").gap(4.0).center_y().help(tip);
    if !compact {
        r = r.child(theme::tech(k, file_words).color(k.c.text_muted).nowrap());
    }
    r.child(theme::tech(k, format!("+{adds}")).color(k.c.success.icon).nowrap().key("review-adds"))
        .child(theme::tech(k, format!("−{dels}")).color(k.c.danger.icon).nowrap().key("review-dels"))
}

pub(crate) fn pr_ink_for(k: &Kit, pr: &PullRequest, stale_head: bool) -> rune::Color {
    if stale_head && pr.state == PrState::Open {
        return k.c.warning.icon;
    }
    if pr.is_live() {
        let reasons = pr.attention_reasons();
        if reasons.iter().any(|r| matches!(r, loom_core::pr::PrAttentionReason::ChecksFailing { .. } | loom_core::pr::PrAttentionReason::Conflicts)) {
            return k.c.danger.icon;
        }
        if !reasons.is_empty() {
            return k.c.warning.icon;
        }
    }
    match (pr.state, pr.review.as_deref()) {
        (PrState::Merged, _) => k.c.success.icon,
        (PrState::Closed, _) => k.c.text_muted,
        (PrState::Draft, _) => k.c.warning.icon,
        (_, Some("Changes requested")) => k.c.warning.icon,
        (PrState::Open, _) if pr.is_ready_to_merge() && (pr.ci_total() > 0 || pr.review.as_deref() == Some("Approved")) => k.c.success.icon,
        (_, Some("Approved")) => k.c.success.icon,
        _ => theme::state_color(k, DisplayState::Working),
    }
}

#[derive(Clone, Copy)]
pub struct PrChipState {
    pub stale_head: bool,
    pub compact: bool,
}

/// Live PR chip label on Review (surfaces CI / review / stale-head state inline with zero CLS).
pub fn pr_chip_label(pr: &PullRequest, state: PrChipState) -> String {
    match pr.state {
        PrState::Draft => format!("PR #{} draft", pr.number),
        PrState::Merged => format!("PR #{} merged", pr.number),
        PrState::Closed => format!("PR #{} closed", pr.number),
        PrState::Open if state.compact => format!("PR #{}", pr.number),
        PrState::Open => {
            if state.stale_head {
                format!("PR #{} · stale head", pr.number)
            } else if !pr.failing_checks.is_empty() {
                format!("PR #{} · CI failing", pr.number)
            } else if pr.mergeable == Some(Mergeable::Conflicting) {
                format!("PR #{} · Conflicts", pr.number)
            } else if pr.review.as_deref() == Some("Changes requested") {
                format!("PR #{} · Changes req.", pr.number)
            } else if !pr.pending_checks.is_empty() {
                format!("PR #{} · CI {}/{}", pr.number, pr.passed_checks, pr.ci_total())
            } else if pr.unresolved_threads > 0 {
                format!("PR #{} · {}", pr.number, loom_core::words::plural(pr.unresolved_threads, "thread"))
            } else if pr.is_ready_to_merge() {
                if pr.ci_total() > 0 && pr.review.as_deref() == Some("Approved") {
                    format!("PR #{} · CI {}/{} · Approved", pr.number, pr.passed_checks, pr.ci_total())
                } else if pr.ci_total() > 0 {
                    format!("PR #{} · CI {}/{}", pr.number, pr.passed_checks, pr.ci_total())
                } else if pr.review.as_deref() == Some("Approved") {
                    format!("PR #{} · Approved", pr.number)
                } else {
                    format!("PR #{}", pr.number)
                }
            } else if pr.ci_total() > 0 {
                format!("PR #{} · CI {}/{}", pr.number, pr.passed_checks, pr.ci_total())
            } else {
                format!("PR #{}", pr.number)
            }
        }
    }
}

/// Clickable PR chip on Review: replaces the old static pill + separate "View on GitHub" button.
/// Pressing opens the pull request in the browser (copying its link on error) and refreshes state.
fn pr_chip(k: &Kit, pr: &PullRequest, state: PrChipState, slug: &str, tid: &str) -> El {
    let ink = pr_ink_for(k, pr, state.stale_head);
    let label = pr_chip_label(pr, state);
    let summary = pr.summary();
    let url = pr.url.clone();
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    let chip = row()
        .key("review-pr")
        .h(24.0)
        .px(7.0)
        .gap(4.0)
        .center_y()
        .radius(k.radius.md)
        .fill(ink.alpha(if k.dark { 0.14 } else { 0.10 }))
        .role("button")
        .label(format!("{summary}, open on GitHub"))
        .help(format!("{summary} · Open {}", pr.url))
        .focusable(true)
        .child(text(label).font(k.ty.text_xsmall_medium).color(ink).nowrap())
        .child(rune::icon(&theme::REVEAL, 11.0).color(ink.alpha(0.85)).a11y_hidden());
    k.interactive(chip).press_scale(theme::motion::PRESS_SCALE).on_press(move |s: &mut UiState, tx: &mut Tx| {
        if tx.open_url(&url).is_err() {
            tx.copy(url.clone());
            s.toast("Could not open the browser. Loom copied the pull request link.");
        }
        s.send(Command::Pr { slug: sl.clone(), op: loom_core::hub::PrOp::Refresh { tid: th.clone() } });
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuLandPhase {
    Open,
    Landing,
    Merged,
}

struct MenuFlags {
    phase: MenuLandPhase,
    conflict: bool,
    has_unsettled: bool,
}

/// The `⋯` overflow menu for secondary Review utilities: crisp 1-line rows (~232 pt) grouped by
/// Review actions / Git & merge / View options, with explanations in `.help()` tooltips.
fn review_menu_view_prefs(s: &UiState, menu: Menu, slug: &str, tid: &str) -> Menu {
    let explain_first = s.diff_order == loom_core::review::DiffOrder::ExplainFirst;
    let wrapped = s.diff.wrap();
    let (sl_ref, th_ref) = (slug.to_owned(), tid.to_owned());
    menu.separator()
        .item(
            MenuItem::new(if explain_first { "Order: Explain first" } else { "Order: Alphabetical" })
                .key("review-order")
                .help(if explain_first { "Core files first with muted files collapsed. Switch to alphabetical order." } else { "Files sorted alphabetically and expanded. Switch to explain-first order." })
                .on_select(|s: &mut UiState| { s.open_menu = None; s.toggle_diff_order(); }),
        )
        .item(
            MenuItem::new(if wrapped { "Unwrap long lines" } else { "Wrap long lines" })
                .key("review-wrap")
                .help(if wrapped { "Show long diff lines unwrapped with horizontal scrolling" } else { "Soft-wrap long diff lines to fit the diff pane" })
                .on_select(|s: &mut UiState| { s.open_menu = None; s.diff.set_wrap(!s.diff.wrap()); }),
        )
        .item(
            MenuItem::new("Refresh diff")
                .key("review-refresh")
                .help("Reload the diff and merge status from git")
                .on_select(move |s: &mut UiState| { s.open_menu = None; s.send(Command::LoadReview { slug: sl_ref.clone(), tid: th_ref.clone() }); }),
        )
}

fn review_menu_merge_and_tools(s: &UiState, mut menu: Menu, slug: &str, tid: &str, t: Option<&ThreadMeta>, r: &crate::state::Review, merged_there: &Option<PullRequest>) -> Menu {
    let cmd = r.merge_cmd.clone();
    let run_cmd = cmd.clone();
    let run_desc = match merged_there {
        Some(p) => format!("Pull request #{} is already merged on GitHub. A local merge would merge it again.", p.number),
        None => "Stage the local git merge command in the terminal (review, then Return)".to_owned(),
    };
    menu = menu.separator().item(
        MenuItem::new("Run merge command")
            .key("review-run-merge")
            .disabled(run_cmd.is_empty() || merged_there.is_some())
            .help(run_desc)
            .on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
                s.open_menu = None;
                let cwd = crate::terminal::scope(s).map(|sc| sc.cwd);
                let spec = loom_core::runnable::runnable(&run_cmd, loom_core::runnable::Source::Fence("sh"), cwd.as_deref()).unwrap_or_else(|| loom_core::runnable::RunSpec {
                    text: run_cmd.clone(),
                    stage: true,
                    reason: "Review the merge command, then press Return.".into(),
                });
                crate::terminal::run(s, &spec, true, tx);
            }),
    );
    let copy_desc = match merged_there {
        Some(p) => format!("Pull request #{} is already merged on GitHub. A local merge would merge it again.", p.number),
        None => "Copy the local git merge command to the clipboard".to_owned(),
    };
    menu = menu.item(
        MenuItem::new("Copy merge command")
            .key("review-copy")
            .disabled(cmd.is_empty() || merged_there.is_some())
            .help(copy_desc)
            .on_select_tx(move |s: &mut UiState, tx: &mut Tx| { s.open_menu = None; tx.copy(cmd.clone()); crate::terminal::copy_command_toast(s); }),
    );
    if let Some(repo_name) = t.and_then(|t| t.repo().map(str::to_owned)) {
        let base_name = t.and_then(|t| t.base()).unwrap_or("base");
        let sl_sync = slug.to_owned();
        menu = menu.item(
            MenuItem::new("Sync base branch")
                .key("review-sync-base")
                .help(format!("Fetch origin and fast-forward clean local {base_name}"))
                .on_select(move |s: &mut UiState| { s.open_menu = None; s.send(Command::SyncBase { slug: sl_sync.clone(), repo: Some(repo_name.clone()) }); }),
        );
    }
    if let Some(cwd) = t.map(|t| t.cwd.clone()) {
        menu = menu.item(MenuItem::new("Open in editor").key("review-editor").help("Open this thread's working folder in Cursor, Zed, or VS Code").on_select(move |s: &mut UiState| { s.open_menu = None; crate::terminal::open_in_editor(s, &cwd); }));
    }
    review_menu_view_prefs(s, menu, slug, tid)
}

#[expect(clippy::too_many_arguments, reason = "menu gathers independent action states for one thread")]
fn review_menu(
    s: &UiState,
    k: &Kit,
    slug: &str,
    tid: &str,
    t: Option<&ThreadMeta>,
    r: &crate::state::Review,
    flags: MenuFlags,
    pr: Option<&PullRequest>,
    merged_there: &Option<PullRequest>,
    open_pr_item: Option<(&str, &str, bool)>,
    layer: &mut Vec<El>,
) -> El {
    let MenuFlags { phase, conflict, has_unsettled } = flags;
    let (is_merged, landing) = (phase == MenuLandPhase::Merged, phase == MenuLandPhase::Landing);
    let menu_key = format!("review-menu:{tid}");
    let open = s.open_menu.as_deref() == Some(menu_key.as_str());
    let mk = menu_key.clone();
    let trigger = theme::icon_button(k, &theme::DOTS, "Review actions")
        .row()
        .expanded(open)
        .on_press(move |s: &mut UiState| { s.open_menu = if s.open_menu.as_deref() == Some(mk.as_str()) { None } else { Some(mk.clone()) }; })
        .build()
        .key("review-menu");
    let mut menu = Menu::new(menu_key).label("Review actions").trigger(trigger).open(open).placement(Placement::BottomEnd).min_width(224.0).boundary("main-pane").on_close(|s: &mut UiState| s.open_menu = None);
    if let Some((label, desc, enabled)) = open_pr_item {
        let (sl, th) = (slug.to_owned(), tid.to_owned());
        menu = menu.item(MenuItem::new(label).key("review-open-pr").disabled(!enabled).help(desc).on_select(move |s: &mut UiState| { s.open_menu = None; s.press_open_pr(&sl, &th); }));
    }
    if !is_merged {
        let sg_key = format!("review-safeguards:{tid}");
        menu = menu.item(MenuItem::new("Add safeguard\u{2026}").key("review-add-safeguard").help("Add a safeguard this thread must prove before merge").on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
            if has_unsettled { s.open_menu = None; tx.focus("review-check-input", false); } else { s.open_menu = Some(sg_key.clone()); tx.focus_when_shown("review-check-input", false); }
        }));
    }
    if let Some(p) = pr {
        let (url, sl, th) = (p.url.clone(), slug.to_owned(), tid.to_owned());
        menu = menu.item(MenuItem::new("View on GitHub").key("review-pr-view").help(p.summary()).on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
            s.open_menu = None;
            if tx.open_url(&url).is_err() { tx.copy(url.clone()); s.toast("Could not open the browser. Loom copied the pull request link."); }
            s.send(Command::Pr { slug: sl.clone(), op: loom_core::hub::PrOp::Refresh { tid: th.clone() } });
        }));
    }
    if t.is_some_and(|t| t.branch().is_some() && t.base_oid().is_some()) && !is_merged && !landing {
        let advisor_running = s.advisor(tid).is_some_and(|a| a.status == loom_core::advisor::ReviewStatus::Running);
        let working = t.is_some_and(|t| t.state.kind() == StateKind::Working);
        let can_adv = !r.empty && !advisor_running && !working && t.is_some_and(|t| t.git.ahead > 0);
        let adv_desc = if advisor_running { "Advisor is reviewing this diff now" } else if working { "Wait for the thread to finish its turn before running a second opinion" } else if r.empty || t.is_none_or(|t| t.git.ahead == 0) { "This thread has no commits ahead of its base to review" } else { "Run an unanchored, read-only Advisor review of this diff and its safeguards" };
        let (sl, th) = (slug.to_owned(), tid.to_owned());
        menu = menu.item(MenuItem::new(if advisor_running { "Reviewing…" } else { "Second opinion" }).key("review-advisor").disabled(!can_adv).help(adv_desc).on_select(move |s: &mut UiState| { s.open_menu = None; s.send(Command::RunAdvisor { slug: sl.clone(), tid: th.clone() }); }));
    }
    let (sl_fix, th_fix) = (slug.to_owned(), tid.to_owned());
    menu = menu.item(MenuItem::new(if conflict { "Ask thread to rebase" } else { "Ask thread to fix" }).key("review-fix").help(if conflict { "Ask this thread to rebase onto its base branch" } else { "Return to this thread to request changes" }).on_select_tx(move |s: &mut UiState, tx: &mut Tx| {
        s.open_menu = None;
        tx.instant();
        if conflict { s.send(Command::AskRebase { slug: sl_fix.clone(), tid: th_fix.clone() }); }
        s.cancel_comment();
        s.screen = Screen::Main;
        s.open_thread(&th_fix);
    }));
    review_menu_merge_and_tools(s, menu, slug, tid, t, r, merged_there).build(k, layer)
}

fn modified_tests_body(k: &Kit, lines: &[String]) -> El {
    let mut list = col().key("review-modified-tests-list").w_full().gap(4.0).role("list").label("Modified existing tests");
    for (i, l) in lines.iter().enumerate() {
        list = list.child(
            row().key(format!("review-modified-tests:{i}")).w_full().min_h(20.0).center_y().role("listitem").label(l.clone())
                .child(trunc::middle(text(l.clone()).font(k.ty.mono).color(k.c.text_muted).selectable(true).selection_color(k.selection()), l.clone()).shrink()),
        );
    }
    col()
        .key("review-modified-tests-details")
        .w_full()
        .px(theme::CARD_PAD)
        .pt(8.0)
        .pb(10.0)
        .gap(6.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(text("This thread modified or deleted lines in existing test files or blocks. Check that assertions were not weakened. It does not hold the merge.").font(k.ty.caption()).color(k.c.text_muted).wrap())
        .child(col().w_full().max_h(132.0).min_h(0.0).scroll(rune::ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(list))
}

pub fn modified_tests_section(k: &Kit, lines: &[String], open: bool) -> Option<El> {
    if lines.is_empty() {
        return None;
    }
    let n = loom_core::advisor::modified_existing_test_count(lines);
    let title = format!("Modified existing tests: {}", loom_core::words::plural(n, "file"));
    let chev = if open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON };
    let head_row = row()
        .w_full()
        .min_h(28.0)
        .px(theme::CARD_PAD)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .child(rune::icon(&theme::WARN, 14.0).color(k.c.warning.icon).a11y_hidden())
        .child(trunc::end(text(title.clone()).font(k.ty.caption()).color(k.c.text_base).nowrap(), title.clone()).grow(1.0).shrink().min_w(0.0))
        .child(text("Check for weakened assertions").font(k.ty.text_xsmall).color(k.c.text_faint).nowrap())
        .child(rune::icon(chev, 12.0).color(k.c.text_faint).a11y_hidden());
    let toggle = k
        .interactive(head_row.key("review-modified-tests-toggle").role("button").label(title.clone()).help(if open { "Hide modified existing tests" } else { "Show modified existing tests" }).focusable(true))
        .on_press(|s: &mut UiState, tx: &mut Tx| { tx.keep_on_screen("review-modified-tests-toggle"); if let Some(r) = &mut s.review { r.sections.modified_tests_open = !r.sections.modified_tests_open; } });
    let mut card = theme::lifted_card(k).key("review-modified-tests").w_full().role("group").label(title).child(toggle);
    if open {
        card = card.child(modified_tests_body(k, lines));
    }
    Some(card)
}

/// What the skipped-test check found (`ThreadMeta.silenced_tests`): tests that already existed at
/// the base and that this thread skipped or marked as expected to fail, as `file: line`. It only
/// tells; it never holds the merge. Absent when there is nothing to say.
pub fn silenced_section(k: &Kit, lines: &[String]) -> Option<El> {
    if lines.is_empty() {
        return None;
    }
    let n = lines.len();
    let title = format!("{} skipped", loom_core::words::plural_with(n, "existing test", "existing tests"));
    let head = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(theme::state_tile(k, &theme::WARN, k.c.warning.icon).key("review-silenced-tile"))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(2.0)
                .child(text(title.clone()).key("review-silenced-title").font(k.ty.ui_medium).color(k.c.text_base))
                .child(text("This thread skipped tests that already existed, or marked them as expected to fail. Check that this does not hide a failure. It does not hold the merge.").font(k.ty.caption()).color(k.c.text_muted).wrap()),
        );
    let mut list = col().key("review-silenced-list").w_full().gap(4.0).role("list").label("Skipped tests");
    for (i, l) in lines.iter().enumerate() {
        list = list.child(row().key(format!("review-silenced:{i}")).w_full().min_h(20.0).center_y().role("listitem").label(l.clone()).child(trunc::middle(text(l.clone()).font(k.ty.mono).color(k.c.text_muted).selectable(true).selection_color(k.selection()), l.clone()).shrink()));
    }
    // A long list scrolls inside the card, so the diff keeps its room.
    let list = col().w_full().max_h(132.0).min_h(0.0).pl(38.0).scroll(rune::ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE).child(list);
    let card = theme::lifted_card(k).key("review-silenced").w_full().max_w(theme::WIDE).px(14.0).py(12.0).gap(8.0).role("group").label(title).child(head).child(list);
    Some(col().key("review-silenced-wrap").w_full().px(INSET).pb(10.0).child(card))
}

/// Text label for the Thread strip's PR pill (shared with strip width measurement for zero CLS).
pub fn pr_pill_label(pr: &PullRequest, local_head: Option<&str>, compact: bool) -> String {
    if compact {
        return format!("PR #{}", pr.number);
    }
    let stale = pr.state == PrState::Open && pr.head.as_deref().is_some_and(|ph| local_head.is_some_and(|lh| lh != ph));
    if stale {
        format!("PR #{} · behind local", pr.number)
    } else if pr.state == PrState::Open && !pr.failing_checks.is_empty() {
        format!("PR #{} · CI failing", pr.number)
    } else if pr.state == PrState::Open && pr.review.as_deref() == Some("Changes requested") {
        format!("PR #{} · Changes req.", pr.number)
    } else if pr.state == PrState::Open && !pr.pending_checks.is_empty() {
        format!("PR #{} · CI {}/{}", pr.number, pr.passed_checks, pr.ci_total())
    } else if pr.state == PrState::Open && pr.is_ready_to_merge() && (pr.ci_total() > 0 || pr.review.as_deref() == Some("Approved")) {
        format!("PR #{} · Ready", pr.number)
    } else {
        pr.summary()
    }
}

/// A thread's pull request as a pill: live CI/review badge (or "PR #12" when compact, keeping
/// the full summary in its tooltip), coloured by state (used on the thread strip).
pub fn pr_pill_for(k: &Kit, pr: &PullRequest, local_head: Option<&str>, compact: bool) -> El {
    let stale = pr.state == PrState::Open && pr.head.as_deref().is_some_and(|ph| local_head.is_some_and(|lh| lh != ph));
    let label = pr_pill_label(pr, local_head, compact);
    let help = if compact {
        format!("{} · {}", pr.summary(), pr.url)
    } else {
        pr.url.clone()
    };
    theme::pill(k, label, pr_ink_for(k, pr, stale)).help(help)
}

/// Quiet Faint tier tag (`Test`, `Fixture`, `Lockfile`, `Generated`) rendered at the end of a
/// muted file's diff header inside [`review_file_header`].
fn diff_tier_tag(s: &UiState, k: &Kit, fi: usize) -> Option<El> {
    let file = s.diff.files().get(fi)?;
    let bucket = loom_core::review::classify_path(file.path());
    let tag = bucket.tier_tag(file.path())?;
    Some(row().center_y().child(
        row()
            .key(format!("diff-tier:{fi}"))
            .h(18.0)
            .px(6.0)
            .center_y()
            .radius(k.radius.sm)
            .fill(k.c.layer_02)
            .child(text(tag).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap()),
    ))
}

/// What sits under a diff line: a saved comment, a comment draft, an active Advisor finding, or a 1-line inline nit editor.
fn annotation(k: &Kit, s: &UiState, slug: &str, tid: &str, a: &Annotation) -> El {
    if a.id == "draft" {
        return draft(k, s);
    }
    if let Some(idx) = a.id.strip_prefix("adv:").and_then(|n| n.parse::<usize>().ok()) {
        return advisor_inline(k, s, tid, idx, a.at.line);
    }
    if a.id == "nit-edit" {
        return nit_edit_card(k, s);
    }
    match s.review_comments().iter().find(|c| format!("c{}", c.id) == a.id) {
        Some(c) => col().w_full().px(INSET).py(6.0).child(comment_card(s, k, slug, tid, c, false, s.comment_place(c).moved_from())),
        None => col(),
    }
}

fn advisor_inline_nav(k: &Kit, total: usize) -> El {
    row()
        .gap(6.0)
        .center_y()
        .child(
            Button::new("Prev")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .disabled(total <= 1)
                .help("Previous Advisor finding")
                .on_press(|s: &mut UiState, tx: &mut Tx| s.step_advisor_delta(-1, tx))
                .build(k)
                .label("Previous finding in diff")
                .press_scale(theme::motion::PRESS_SCALE)
                .key("review-advisor-inline-prev"),
        )
        .child(
            Button::new("Next")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .disabled(total <= 1)
                .help("Next Advisor finding")
                .on_press(|s: &mut UiState, tx: &mut Tx| s.step_advisor_delta(1, tx))
                .build(k)
                .label("Next finding in diff")
                .press_scale(theme::motion::PRESS_SCALE)
                .key("review-advisor-inline-next"),
        )
        .child(
            Button::new("Close")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .help("Hide inline Advisor walkthrough card")
                .on_press(|s: &mut UiState| s.close_advisor_walkthrough())
                .build(k)
                .label("Close advisor walkthrough")
                .press_scale(theme::motion::PRESS_SCALE)
                .key("review-advisor-inline-close"),
        )
}

/// Active Advisor finding mounted inline under its resolved diff line: borderless `lifted_card`
/// with severity pill, category, step progress, optional `near line N`, `Prev`/`Next`/`Close`,
/// finding body, and `Fix this` (`Outline`, `Small` — never `Contrast`).
fn advisor_inline(k: &Kit, s: &UiState, tid: &str, idx: usize, anchored_line: u32) -> El {
    let Some(rec) = s.advisor(tid) else { return col() };
    let Some(f) = rec.findings.get(idx) else { return col() };
    let total = rec.findings.len();
    let sev_ink = match f.severity {
        loom_core::advisor::Severity::Blocker => k.c.danger.icon,
        loom_core::advisor::Severity::Major => k.c.warning.icon,
        loom_core::advisor::Severity::Minor => k.c.text_muted,
    };
    let approx = s.finding_place(idx).is_some_and(|(_, _, a)| a);
    let mut head = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(theme::pill(k, f.severity.label(), sev_ink))
        .child(text(format!("{} · Finding {} of {total}", f.category.label(), idx + 1)).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap());
    if approx {
        let near_n = loom_core::review::parse_location(&f.location).and_then(|(_, l)| l).unwrap_or(anchored_line);
        head = head.child(text(format!("near line {near_n}")).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap().key("review-advisor-near"));
    }
    head = head.child(rune::spacer()).child(advisor_inline_nav(k, total));
    let mut card = theme::lifted_card(k)
        .key("review-advisor-inline")
        .w_full()
        .max_w(theme::COLUMN)
        .px(14.0)
        .py(10.0)
        .gap(6.0)
        .role("group")
        .label(format!("Advisor finding {} of {}: {}", idx + 1, total, f.title))
        .child(head)
        .child(text(f.title.clone()).font(k.ty.ui_medium).color(k.c.text_base).wrap());
    if !f.detail.is_empty() {
        card = card.child(text(f.detail.clone()).font(k.ty.caption()).color(k.c.text_muted).wrap());
    }
    let footer = row().w_full().gap(8.0).center_y().child(super::advisor::fix_button(s, k, tid, idx, f, "review-advisor-inline-fix", "inline"));
    col().w_full().px(INSET).py(6.0).child(card.child(footer))
}

fn comment_card_actions(s: &UiState, k: &Kit, slug: &str, tid: &str, c: &DiffComment) -> (El, El, El) {
    let (id, open) = (c.id, c.is_open());
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    let toggle_verb = if open { "Resolve" } else { "Reopen" };
    let toggle = Button::new(toggle_verb)
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut UiState| s.send(Command::Comment { slug: sl.clone(), tid: th.clone(), op: CommentOp::SetState { id, resolved: open } }))
        .build(k)
        .label(format!("{toggle_verb} comment on {}", c.reference()))
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("comment:{id}:resolve"));
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    let delete = theme::icon_button(k, &theme::TRASH, "Delete comment")
        .row()
        .on_press(move |s: &mut UiState| s.send(Command::Comment { slug: sl.clone(), tid: th.clone(), op: CommentOp::Delete { id } }))
        .build()
        .key(format!("comment:{id}:delete"))
        .label(format!("Delete comment on {}", c.reference()));
    let linked = s.checks(tid).iter().any(|x| x.source.as_ref().is_some_and(|src| src.thread == tid && src.comment == id));
    let (sl, th) = (slug.to_owned(), tid.to_owned());
    let as_check = Button::new(if linked { "Safeguard added" } else { "Add as safeguard" })
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .disabled(linked)
        .help(if linked { "A safeguard links to this comment" } else { "Add a safeguard from this comment. The comment stays here." })
        .on_press(move |s: &mut UiState| s.send(Command::CheckFromComment { slug: sl.clone(), tid: th.clone(), comment: id }))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .label(if linked { format!("Safeguard added for comment on {}", c.reference()) } else { format!("Add safeguard from comment on {}", c.reference()) })
        .key(format!("comment:{id}:check"));
    (as_check, toggle, delete)
}

/// A saved comment: v2 `lifted_card` (12 pt corners, Raised shadow, zero 1 pt outer border).
fn comment_card(s: &UiState, k: &Kit, slug: &str, tid: &str, c: &DiffComment, with_reference: bool, moved_from: Option<u32>) -> El {
    let (id, open) = (c.id, c.is_open());
    let (as_check, toggle, delete) = comment_card_actions(s, k, slug, tid, c);
    let mut head = row().w_full().gap(8.0).center_y().child(theme::pill(k, if open { "Open" } else { "Resolved" }, if open { k.c.warning.icon } else { k.c.success.icon }));
    if with_reference {
        head = head.child(trunc::middle(text(c.reference()).font(k.ty.mono).color(k.c.text_muted), c.reference()).shrink());
    }
    if let Some(from_line) = moved_from {
        head = head.child(row().key(format!("comment:{id}:moved")).h(18.0).px(6.0).center_y().radius(k.radius.sm).fill(k.c.layer_02).child(text(format!("moved from line {from_line}")).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap()));
    }
    if c.sent.is_some() {
        head = head.child(theme::faint(k, "sent to the thread").nowrap());
    }
    head = head.child(rune::spacer()).child(as_check).child(toggle).child(delete);
    theme::lifted_card(k)
        .key(format!("comment:{id}"))
        .w_full()
        .max_w(theme::COLUMN)
        .px(14.0)
        .py(10.0)
        .gap(6.0)
        .role("group")
        .label(format!("Comment on {}", c.reference()))
        .child(head)
        .child(text(c.text.clone()).font(k.ty.small).color(if open { k.c.text_base } else { k.c.text_muted }).wrap().selectable(true).selection_color(k.selection()))
}

/// The comment being written, under the line it is about: v2 `lifted_card` (12 pt corners, zero
/// 1 pt outer cage).
fn draft(k: &Kit, s: &UiState) -> El {
    let can_save = !s.comment_edit.text.trim().is_empty();
    let on = s.comment_draft.as_ref().map(|d| if d.end_line > d.line { format!("lines {}-{}", d.line, d.end_line) } else { format!("line {}", d.line) }).unwrap_or_default();
    col().w_full().px(INSET).py(6.0).child(
        theme::lifted_card(k)
            .key("comment-draft")
            .w_full()
            .max_w(theme::COLUMN)
            .child(
                TextArea::new(&s.comment_edit)
                    .label(format!("Comment on {on}"))
                    .placeholder(format!("Comment on {on}…"))
                    .plain()
                    .width(None)
                    .auto_grow(2, 8)
                    .on_edit(|s: &mut UiState| &mut s.comment_edit)
                    .on_submit(|s: &mut UiState, _: &mut Tx| s.save_comment())
                    // Escape cancels the comment (the field would otherwise only lose focus).
                    .on_key(|s: &mut UiState, ev: &rune::KeyEvent, _: &mut Tx| {
                        if matches!(ev.key, rune::Key::Escape) {
                            s.cancel_comment();
                            return true;
                        }
                        false
                    })
                    .build(k)
                    .key("comment-draft-input"),
            )
            .child(
                row()
                    .w_full()
                    .px(10.0)
                    .pb(8.0)
                    .gap(6.0)
                    .flex_wrap()
                    .center_y()
                    .child(theme::faint(k, "Enter saves · Shift+Enter adds a line · Esc cancels").shrink().min_w(0.0))
                    .child(rune::spacer())
                    .child(Button::new("Cancel").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(|s: &mut UiState| s.cancel_comment()).build(k).press_scale(theme::motion::PRESS_SCALE).key("comment-draft-cancel"))
                    .child(Button::new("Add comment").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).disabled(!can_save).on_press(|s: &mut UiState| s.save_comment()).build(k).press_scale(theme::motion::PRESS_SCALE).key("comment-draft-save")),
            ),
    )
}

fn nit_edit_footer(k: &Kit, ne: &NitEdit, err: Option<&str>) -> El {
    let unchanged = ne.edit.text == ne.expected;
    let can_save = !ne.saving && !unchanged && !ne.edit.text.contains(['\r', '\n']);
    let status = match err {
        Some(msg) => text(msg.to_owned()).key("nit-edit-error").font(k.ty.caption()).color(k.c.danger.icon).wrap().grow(1.0).shrink().min_w(0.0),
        None => theme::faint(k, "Enter saves · Esc cancels").shrink().min_w(0.0),
    };
    let save_help = if ne.saving { "Saving line to worktree\u{2026}" } else if unchanged { "Edit the line to enable saving" } else { "Save this line to the worktree and record a checkpoint" };
    row()
        .w_full()
        .gap(6.0)
        .flex_wrap()
        .center_y()
        .child(status)
        .child(rune::spacer())
        .child(Button::new("Cancel").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).disabled(ne.saving).on_press(|s: &mut UiState| s.cancel_nit_edit()).build(k).press_scale(theme::motion::PRESS_SCALE).key("nit-edit-cancel"))
        .child(Button::new(if ne.saving { "Saving\u{2026}" } else { "Save line" }).variant(ButtonVariant::Neutral).control_size(ControlSize::Small).disabled(!can_save).help(save_help).on_press(|s: &mut UiState| s.save_nit_edit()).build(k).press_scale(theme::motion::PRESS_SCALE).key("nit-edit-save"))
}

/// Narrow 1-line inline nit editor mounted under a `Side::New` line: borderless `lifted_card`
/// (12 pt corners, Raised lift), Geist Mono single-line `TextInput`, Enter saves, Esc cancels.
fn nit_edit_card(k: &Kit, s: &UiState) -> El {
    let Some(ne) = &s.nit_edit else { return col() };
    let err = s.writes.error("nit-edit");
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(text(format!("Edit line {}", ne.line)).font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap())
        .child(trunc::middle(theme::tech(k, ne.path.clone()), ne.path.clone()).shrink().min_w(0.0))
        .child(rune::spacer())
        .child(theme::faint(k, "Saves to worktree & checkpoints").nowrap());
    let mono_input = TextStyle { size: k.text_size(12.0), line_height: k.text_size(18.0), ..k.ty.mono };
    let input = TextInput::new(&ne.edit)
        .label(format!("Edit line {} of {}", ne.line, ne.path))
        .placeholder("Line text\u{2026}")
        .text_style(mono_input)
        .width(None)
        .invalid(err.is_some())
        .read_only(ne.saving)
        .on_edit(|s: &mut UiState| &mut s.nit_edit.get_or_insert_with(NitEdit::empty).edit)
        .on_change(|s: &mut UiState, _: &mut Tx| s.sanitize_nit_edit())
        .on_submit(|s: &mut UiState, _: &mut Tx| s.save_nit_edit())
        .on_key(|s: &mut UiState, ev: &rune::KeyEvent, _: &mut Tx| {
            if matches!(ev.key, rune::Key::Escape) { s.cancel_nit_edit(); return true; }
            false
        })
        .build(k)
        .key("nit-edit-input");
    col().w_full().px(INSET).py(6.0).child(
        theme::lifted_card(k)
            .key("nit-edit-card")
            .w_full()
            .max_w(theme::WIDE)
            .px(theme::CARD_PAD)
            .py(10.0)
            .gap(8.0)
            .role("group")
            .label(format!("Edit line {} of {}", ne.line, ne.path))
            .child(head)
            .child(input)
            .child(nit_edit_footer(k, ne, err)),
    )
}

/// The land-order banner above the diff: what lands first (plus stack verdict when in a stack),
/// with Open and Remove link.
fn after_banner(s: &UiState, k: &Kit, tid: &str, h: &loom_core::readiness::Hold, stack_verdict: Option<&loom_core::readiness::StackVerdict>) -> El {
    use loom_core::readiness::Hold;
    let said = match h {
        Hold::Waiting { title, .. } => format!("Waiting on {title} to answer. Merging now may miss the reply."),
        Hold::After { title, .. } => match stack_verdict.and_then(|v| v.blocker.as_deref()) {
            Some(verdict) => format!("{verdict}. Merge opens when {title} lands."),
            None => format!("Land {title} first. Merge opens when it lands."),
        },
        Hold::AfterGone { title, .. } => format!("{title} closed without landing, and this branch starts from it. Ask the thread to rebase, or remove the link."),
        Hold::Loop { .. } => "The land-order links make a loop. Remove one of them to merge.".to_owned(),
    };
    let on = h.on().unwrap_or_default().to_owned();
    let mut actions = row().gap(6.0).flex_wrap().center_y();
    if let Some(p) = s.thread(&on) {
        let o = on.clone();
        actions = actions.child(
            Button::new(format!("Open {}", p.title))
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .on_press(move |s: &mut UiState, tx: &mut Tx| {
                    tx.instant();
                    s.cancel_comment();
                    s.cancel_nit_edit();
                    s.screen = Screen::Main;
                    s.open_thread(&o);
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .label(format!("Open prerequisite {}", p.title))
                .key("review-after-open"),
        );
    }
    let (th, o) = (tid.to_owned(), on);
    if matches!(h, Hold::Waiting { .. }) {
        actions = actions.child(
            Button::new("Stop waiting")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .help("Merge without the answer. Undo starts waiting again.")
                .on_press(move |s: &mut UiState| super::board::stop_waiting_on(s, &th, &o))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("review-wait-stop"),
        );
        return theme::banner(k, k.c.warning.icon, said, Some(actions)).key("review-wait");
    }
    actions = actions.child(
        Button::new("Remove link")
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Regular)
            .help("Merge without waiting for it. Undo puts the link back.")
            .on_press(move |s: &mut UiState| super::board::remove_link(s, &th, &o))
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key("review-after-remove"),
    );
    theme::banner(k, k.c.warning.icon, said, Some(actions)).key("review-after")
}

fn verification_visuals(s: &UiState, k: &Kit, turns: &[loom_core::artifacts::TurnArtifacts]) -> El {
    let mut groups = col().key("review-artifacts-turns").w_full().gap(10.0);
    for group in turns {
        let heading = if group.turn == 0 { "Unattributed".to_owned() } else { format!("Turn {}", group.turn) };
        let mut tiles = row().w_full().gap(10.0).flex_wrap().role("list").label(format!("{heading} verification artifacts"));
        for (i, art) in group.items.iter().enumerate() {
            let img = s.thumbs.get(&art.abs);
            let picture = if let Some(err) = img.error() {
                col().w_full().h_full().center().padding(4.0).child(text("?").font(k.ty.ui_medium).color(k.c.text_faint)).help(format!("{}: {}", art.name, err.0))
            } else {
                rune::el().w_full().h_full().pixels_fit(img.pixels(), rune::SurfaceFit::Fill)
            };
            let open_path = art.abs.clone();
            let thumb = theme::motion::press(
                rune::el()
                    .key(format!("review-artifact:{}:{i}", group.turn))
                    .size(96.0, 64.0)
                    .radius(k.radius.md)
                    .clip_rounded(k.radius.md)
                    .fill(k.c.layer_02)
                    .border(1.0, k.c.border_base)
                    .hover_border(k.c.border_strong)
                    .role("button")
                    .label(format!("Open artifact {}", art.name))
                    .help(art.rel.clone())
                    .focusable(true)
                    .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.instant(); super::viewer::open(s, &open_path); })
                    .child(picture),
            );
            let caption = trunc::middle(text(art.name.clone()).font(k.ty.text_xsmall).color(k.c.text_muted).nowrap(), art.rel.clone()).w(96.0);
            tiles = tiles.child(col().w(96.0).gap(4.0).role("listitem").child(thumb).child(caption));
        }
        groups = groups.child(col().w_full().gap(6.0).child(theme::tech(k, heading)).child(tiles));
    }
    groups
}

fn verification_failure_well(k: &Kit, r_tid: &str, i: usize, f: &loom_core::artifacts::TestFailure) -> El {
    let tid = r_tid.to_owned();
    let prompt = match &f.location {
        Some(loc) => format!("Fix the failing test `{}` at `{loc}`: {}", f.test_name, f.summary),
        None => format!("Fix the failing test `{}`: {}", f.test_name, f.summary),
    };
    let ask_btn = Button::new("Ask thread to fix")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Return to the thread and pre-fill the composer with this failure")
        .on_press(move |s: &mut UiState, tx: &mut Tx| {
            tx.instant();
            s.cancel_comment();
            s.screen = Screen::Main;
            s.open_thread(&tid);
            s.thread_draft = rune::TextEdit::new(prompt.clone());
            tx.focus("thread-composer-input", false);
        })
        .build(k)
        .label(format!("Ask thread to fix {}", f.test_name))
        .press_scale(theme::motion::PRESS_SCALE)
        .key(format!("review-failure:{i}:ask-fix"));
    col()
        .key(format!("review-failure:{i}:well"))
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(8.0)
        .radius(k.radius.md)
        .fill(theme::log_well(k))
        .border(1.0, k.c.border_weak)
        .child(k.scroll_bar(
            col().w_full().max_h(180.0).min_h(0.0).scroll(rune::ScrollSpec::default()).scroll_edge_fade(theme::SCROLL_FADE)
                .child(text(f.excerpt.clone()).font(k.ty.mono).color(k.c.text_base).wrap().selectable(true).selection_color(k.selection())),
        ))
        .child(row().w_full().justify_end().child(ask_btn))
}

fn verification_failures(k: &Kit, r: &crate::state::Review) -> El {
    let path_ink = theme::value_inks(k).path;
    let mono = theme::mono(k.ty.text_xsmall);
    let mut flist = col().key("review-failures-list").w_full().gap(6.0).role("list").label("Test failures");
    for (i, f) in r.verification.failures.iter().enumerate() {
        let expanded = r.expanded_failure == Some(i);
        let fchev = if expanded { &theme::CHEVRON_DOWN } else { &theme::CHEVRON };
        let mut top_row = row().w_full().gap(8.0).center_y()
            .child(rune::el().size(6.0, 6.0).radius(3.0).fill(k.c.danger.icon).a11y_hidden())
            .child(trunc::middle(text(f.test_name.clone()).font(mono).color(k.c.text_base).nowrap(), f.test_name.clone()).shrink().min_w(0.0));
        if let Some(loc) = &f.location {
            top_row = top_row.child(trunc::middle(text(loc.clone()).font(mono).color(path_ink).nowrap(), loc.clone()).shrink().min_w(0.0));
        }
        top_row = top_row.child(rune::spacer()).child(rune::icon(fchev, 12.0).color(k.c.text_faint).a11y_hidden());
        let frow = col().w_full().px(8.0).py(6.0).gap(2.0).radius(k.radius.md).child(top_row)
            .child(row().w_full().pl(14.0).child(trunc::end(text(f.summary.clone()).font(k.ty.caption()).color(k.c.text_muted).nowrap(), f.summary.clone()).grow(1.0).shrink().min_w(0.0)));
        let fkey = format!("review-failure:{i}");
        let fbtn = k
            .interactive(frow.key(fkey.clone()).role("button").label(format!("Test failure {}", f.test_name)).help(if expanded { "Hide failure excerpt" } else { "Show failure excerpt" }).focusable(true))
            .on_press(move |s: &mut UiState, tx: &mut Tx| { tx.keep_on_screen(fkey.clone()); if let Some(rev) = &mut s.review { rev.expanded_failure = if rev.expanded_failure == Some(i) { None } else { Some(i) }; } });
        let mut item_col = col().w_full().gap(6.0).role("listitem").child(fbtn);
        if expanded {
            item_col = item_col.child(verification_failure_well(k, &r.tid, i, f));
        }
        flist = flist.child(item_col);
    }
    flist
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VerificationApMode {
    Manual,
    Ready,
    Fixing { used: u8, max: u8 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VerificationGate {
    Open,
    Busy,
    Closed,
}

struct VerificationApState {
    mode: VerificationApMode,
    gate: VerificationGate,
    head: Option<String>,
}

fn verification_ap_state(s: &UiState, tid: &str) -> VerificationApState {
    let eff = s.project().map(|p| s.effective(p));
    let t = s.thread(tid);
    let project_ap = eff.as_ref().is_some_and(|e| e.autopilot);
    let max = loom_core::autopilot::clamp_max_loops(eff.as_ref().map_or(loom_core::autopilot::DEFAULT_MAX_LOOPS, |e| e.autopilot_max_loops));
    let ap_on = t.is_some_and(|tm| loom_core::autopilot::is_effective_enabled(project_ap, tm.autopilot));
    let mode = match t {
        Some(tm) if ap_on && !tm.autopilot_state.paused_by_user && tm.autopilot_state.stage == loom_core::autopilot::AutopilotStage::FixingVerification => {
            VerificationApMode::Fixing { used: tm.autopilot_state.loops, max }
        }
        Some(tm) if ap_on && !tm.autopilot_state.paused_by_user && !matches!(tm.autopilot_state.stage, loom_core::autopilot::AutopilotStage::CircuitTripped | loom_core::autopilot::AutopilotStage::PausedForHuman) => {
            VerificationApMode::Ready
        }
        _ => VerificationApMode::Manual,
    };
    let gate = match t {
        Some(tm) if merged(tm) || tm.state.kind() == StateKind::Landing => VerificationGate::Closed,
        Some(tm) if matches!(tm.state.kind(), StateKind::Working | StateKind::Queued)
            || (!tm.autopilot_state.paused_by_user && tm.autopilot_state.stage.is_active()) => VerificationGate::Busy,
        _ => VerificationGate::Open,
    };
    VerificationApState { mode, gate, head: t.and_then(|tm| tm.git.head.clone()) }
}

fn verification_fix_button(s: &UiState, k: &Kit, r: &crate::state::Review, ap: &VerificationApState) -> El {
    let unresolved = loom_core::autopilot::unresolved_verification_failures(&r.verification.failures);
    match ap.mode {
        VerificationApMode::Fixing { .. } => Button::new("Fixing with Auto-pilot\u{2026}")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Regular)
            .disabled(true)
            .help("Auto-pilot is currently fixing unresolved Verification failures")
            .build(k)
            .key("review-verification-fix-all"),
        VerificationApMode::Ready if !unresolved.is_empty() => {
            let (slug, tid) = (s.current.clone().unwrap_or_default(), r.tid.clone());
            let disabled = ap.gate != VerificationGate::Open || slug.is_empty();
            Button::new(format!("Fix {} with Auto-pilot", unresolved.len()))
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Regular)
                .disabled(disabled)
                .help("Bundle all unresolved Verification failures into one Auto-pilot fix turn before Advisor")
                .on_press(move |s: &mut UiState| s.send(Command::FixVerificationWithAutopilot { slug: slug.clone(), tid: tid.clone() }))
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("review-verification-fix-all")
        }
        VerificationApMode::Manual | VerificationApMode::Ready => {
            let prompt = loom_core::autopilot::fix_verification_prompt(&unresolved, ap.head.as_deref());
            let tid = r.tid.clone();
            Button::new(format!("Ask thread to fix all ({})", unresolved.len()))
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Regular)
                .disabled(ap.gate == VerificationGate::Closed || unresolved.is_empty())
                .help("Return to the thread and pre-fill the composer with all unresolved failures")
                .on_press(move |s: &mut UiState, tx: &mut Tx| {
                    tx.instant();
                    s.cancel_comment();
                    s.screen = Screen::Main;
                    s.open_thread(&tid);
                    s.thread_draft = rune::TextEdit::new(prompt.clone());
                    tx.focus("thread-composer-input", false);
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("review-verification-fix-all")
        }
    }
}

fn verification_actions_row(s: &UiState, k: &Kit, r: &crate::state::Review, ap: &VerificationApState) -> El {
    let work_ink = theme::state_color(k, DisplayState::Working);
    let mut actions = row().key("review-verification-actions").w_full().h(24.0).gap(8.0).center_y();
    if let VerificationApMode::Fixing { used, max } = ap.mode {
        let status_text = if used > 0 { format!("Auto-pilot fixing verification ({used}/{max})\u{2026}") } else { "Auto-pilot fixing verification\u{2026}".to_owned() };
        actions = actions.child(
            row()
                .key("review-verification-autopilot-status")
                .gap(6.0)
                .center_y()
                .shrink()
                .min_w(0.0)
                .child(rune::el().size(6.0, 6.0).radius(3.0).fill(work_ink).a11y_hidden())
                .child(trunc::end(text(status_text.clone()).font(k.ty.text_xsmall_medium).color(work_ink).nowrap(), status_text).shrink().min_w(0.0)),
        );
    }
    actions.child(rune::spacer()).child(verification_fix_button(s, k, r, ap))
}

/// Collapsible per-turn verification artifact gallery and structured test-failure drill-downs
/// above the Review diff. Hidden when zero artifacts and zero failures exist; auto-expands on
/// failures and defaults collapsed on visuals-only so diffs stay primary.
pub fn verification_section(s: &UiState, k: &Kit, r: &crate::state::Review) -> Option<El> {
    let v = &r.verification;
    if v.is_empty() {
        return None;
    }
    let ap = verification_ap_state(s, &r.tid);
    let (vis_count, fail_count) = (v.visual_count(), v.failures.len());
    let mut parts: Vec<String> = Vec::new();
    if fail_count > 0 { parts.push(loom_core::words::plural(fail_count, "failure")); }
    if vis_count > 0 { parts.push(loom_core::words::plural(vis_count, "screenshot")); }
    let title = format!("Verification · {}", parts.join(" · "));
    let open = r.sections.artifacts_open;
    let chev = if open { &theme::CHEVRON_DOWN } else { &theme::CHEVRON };
    let work_ink = theme::state_color(k, DisplayState::Working);
    let leading = if matches!(ap.mode, VerificationApMode::Fixing { .. }) {
        rune::el().size(6.0, 6.0).radius(3.0).fill(work_ink).a11y_hidden()
    } else if fail_count > 0 {
        rune::el().size(6.0, 6.0).radius(3.0).fill(k.c.danger.icon).a11y_hidden()
    } else {
        rune::icon(&theme::CHECK, 14.0).color(k.c.success.icon).a11y_hidden()
    };
    let head_base = if matches!(ap.mode, VerificationApMode::Fixing { .. }) {
        row().w_full().h(28.0).px(theme::CARD_PAD).gap(8.0).center_y()
    } else {
        row().w_full().min_h(28.0).px(theme::CARD_PAD).py(6.0).gap(8.0).center_y()
    };
    let mut head_row = head_base
        .child(leading)
        .child(trunc::end(text(title.clone()).font(k.ty.caption()).color(k.c.text_base).nowrap(), title.clone()).grow(1.0).shrink().min_w(0.0));
    if let VerificationApMode::Fixing { used, max } = ap.mode {
        let pill_label = if used > 0 { format!("Fixing · {used}/{max}") } else { "Fixing".to_owned() };
        head_row = head_row.child(theme::pill(k, pill_label, work_ink).key("review-verification-autopilot-pill"));
    }
    head_row = head_row.child(rune::icon(chev, 12.0).color(k.c.text_faint).a11y_hidden());
    let toggle = k
        .interactive(head_row.key("review-artifacts-toggle").role("button").label(title.clone()).help(if open { "Hide verification evidence" } else { "Show verification evidence" }).focusable(true))
        .on_press(|s: &mut UiState, tx: &mut Tx| { tx.keep_on_screen("review-artifacts-toggle"); if let Some(rev) = &mut s.review { rev.sections.artifacts_open = !rev.sections.artifacts_open; } });
    let mut card = theme::lifted_card(k).key("review-artifacts").w_full().role("group").label(title).child(toggle);
    if open {
        let mut body = col().key("review-artifacts-body").w_full().px(theme::CARD_PAD).pt(8.0).pb(12.0).gap(10.0).border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak);
        if !v.turns.is_empty() { body = body.child(verification_visuals(s, k, &v.turns)); }
        if !v.failures.is_empty() {
            body = body.child(verification_failures(k, r));
            if !loom_core::autopilot::unresolved_verification_failures(&v.failures).is_empty() || matches!(ap.mode, VerificationApMode::Fixing { .. }) {
                body = body.child(verification_actions_row(s, k, r, &ap));
            }
        }
        card = card.child(body);
    }
    Some(card)
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::artifacts::{TestFailure, TurnArtifacts, VerificationBundle, VisualArtifact};
    use loom_core::hub::UiEvent;
    use std::path::PathBuf;

    /// The note `git::diff` ends with when it leaves new files out: a file entry with no lines, so
    /// Review counts no change in it and offers no comment or edit.
    #[test]
    fn the_note_about_files_not_shown_has_no_lines() {
        let title = "2 new files not shown, too many or too large: a b/c, d";
        let files = rune_kit::diff::parse(&format!("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/{title} b/{title}\nnew file mode 100644\n--- /dev/null\n+++ b/{title}\n"));
        assert_eq!(files.len(), 2);
        assert_eq!((files[1].path(), files[1].additions(), files[1].hunks.len()), (title, 0, 0));
    }

    #[test]
    fn review_verification_disclosure_persists_across_refresh_and_auto_expands_on_failures() {
        let mut s = UiState::blank();
        s.current = Some("demo".into());

        // 1. Visuals only -> collapsed by default.
        let visuals_only = VerificationBundle {
            turns: vec![TurnArtifacts {
                turn: 1,
                items: vec![VisualArtifact { name: "a.png".into(), rel: "a.png".into(), abs: PathBuf::from("/tmp/a.png"), turn: 1, size: 10 }],
            }],
            failures: Vec::new(),
        };
        s.apply(UiEvent::Review {
            slug: "demo".into(),
            tid: "t-0001".into(),
            diff: String::new(),
            blocker: None,
            merge_cmd: String::new(),
            modified_tests: Vec::new(),
            declared_writes: Vec::new(),
            verification: visuals_only.clone(),
        });
        assert!(!s.review.as_ref().unwrap().sections.artifacts_open, "visuals-only defaults collapsed");

        // User opens it manually -> preserved across refresh of same thread.
        s.review.as_mut().unwrap().sections.artifacts_open = true;
        s.apply(UiEvent::Review {
            slug: "demo".into(),
            tid: "t-0001".into(),
            diff: String::new(),
            blocker: None,
            merge_cmd: String::new(),
            modified_tests: Vec::new(),
            declared_writes: Vec::new(),
            verification: visuals_only,
        });
        assert!(s.review.as_ref().unwrap().sections.artifacts_open, "manual disclosure preserved on refresh");

        // 2. Failures present on a fresh thread -> auto-expanded.
        let with_failure = VerificationBundle {
            turns: Vec::new(),
            failures: vec![TestFailure {
                turn: 1,
                suite: "cargo".into(),
                test_name: "auth::tests::fails".into(),
                location: Some("src/auth.rs:12".into()),
                summary: "boom".into(),
                excerpt: "panicked at src/auth.rs:12".into(),
                command: "cargo test".into(),
                exit_code: Some(101),
            }],
        };
        s.apply(UiEvent::Review {
            slug: "demo".into(),
            tid: "t-0002".into(),
            diff: String::new(),
            blocker: None,
            merge_cmd: String::new(),
            modified_tests: Vec::new(),
            declared_writes: Vec::new(),
            verification: with_failure,
        });
        assert!(s.review.as_ref().unwrap().sections.artifacts_open, "failures auto-expand verification section");
    }
}
