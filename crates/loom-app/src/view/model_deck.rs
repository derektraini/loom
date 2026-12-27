//! Scoped Model, Signal-Bar Effort, and Pre-land Advisor composer popovers (Option A).
//!
//! Shared across Coordinator (`view/conversation.rs`) and Thread (`view/thread.rs`) composer footers:
//! - Clickable Model trigger opening only the 2-column family-clustered Model Card Grid.
//! - Clickable Signal-Bar Effort trigger opening only the compact 5-step ascending Effort strip.
//! - 1 px hairline divider + quiet Advisor chip showing live state (`Auto`, `Always`, `Off`,
//!   `Same model`, or `Reviewing…`), opening the full Project-wide Pre-land Advisor deck (policy,
//!   Advisor model, Advisor effort, and Thread-only `Run second opinion`).
//! - All three popovers use non-blocking outside-press dismissal that ignores clicks on the three
//!   sibling footer chips, so switching between Model, Effort, and Advisor takes a single click
//!   while clicking the active chip toggles it closed and clicking elsewhere (or Escape) dismisses.

use crate::state::{SettingsTab, UiState};
use crate::theme;
use crate::trunc;
use loom_core::advisor::{AdvisorRecord, ReviewStatus};
use loom_core::autopilot::{
    AutopilotAdvisorThreshold, AutopilotStage, clamp_max_loops, is_effective_enabled,
};
use loom_core::hub::{Command, ProjectEdit};
use loom_core::model::{AdvisorReview, AgentChoice, Overridable, Project, ProjectStatus, StateKind, ThreadMeta, ThreadState};
use rune::{Align, Color, Cx, El, HasPopup, ScrollSpec, Side, Tx, col, el, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, SegmentedControl, Switch};
use std::rc::Rc;

/// Callback invoked when a model or effort option is picked in a tactile deck.
type PickFn = Rc<dyn Fn(&mut UiState, String)>;
type ActionFn = Rc<dyn Fn(&mut UiState)>;

#[derive(Clone)]
struct PendingSwitchSpec {
    next_summary: String,
    running_summary: String,
    force_label: &'static str,
    force_help: String,
    on_cancel: ActionFn,
    on_force: ActionFn,
}

/// Popover menu keys stored in `UiState::open_menu`.
pub const COORD_MODEL_MENU: &str = "composer-model-deck";
pub const COORD_EFFORT_MENU: &str = "composer-effort-deck";
pub const COORD_ADVISOR_MENU: &str = "composer-advisor-deck";
pub const COORD_AUTOPILOT_MENU: &str = "composer-autopilot-deck";
pub const COORD_USAGE_MENU: &str = "composer-usage-deck";
pub const THREAD_MODEL_MENU: &str = "thread-composer-model-deck";
pub const THREAD_EFFORT_MENU: &str = "thread-composer-effort-deck";
pub const THREAD_ADVISOR_MENU: &str = "thread-composer-advisor-deck";
pub const THREAD_CONTEXT_MENU: &str = "thread-composer-context-deck";

/// Sibling trigger keys for Coordinator and Thread composer footers.
const COORD_TRIGGERS: [&str; 5] = ["composer-model", "composer-effort", "composer-advisor", "composer-autopilot", "composer-usage"];
const THREAD_TRIGGERS: [&str; 4] = ["thread-composer-model", "thread-composer-effort", "thread-composer-advisor", "thread-context"];

/// Five canonical ascending bar heights (pt) for the Signal-Bar Effort indicator.
const BAR_HEIGHTS: [f32; 5] = [3.0, 5.0, 7.0, 9.0, 11.0];

/// Canonical ordering of thinking levels from lowest to highest.
const EFFORT_RANK: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// One model entry in the 2-column family-clustered Model Card Grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    pub disabled: bool,
    pub help: String,
}

/// One step in the tactile Signal-Bar Effort strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffortStep {
    pub id: String,
    pub short: String,
    pub spoken: String,
    pub bars: usize,
    pub supported: bool,
    pub selected: bool,
}

/// Visual state of the quiet Advisor chip in the composer footer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdvisorChipState {
    Running,
    Off,
    SameModel,
    Always,
    Auto,
}

impl AdvisorChipState {
    /// Short chip label shown beside the eye icon in the composer footer. Never says bare "Auto"
    /// so it never clashes with the neighboring Auto-pilot chip.
    pub fn chip_label(self) -> &'static str {
        match self {
            AdvisorChipState::Running => "Advisor · Reviewing…",
            AdvisorChipState::Off => "Advisor · Off",
            AdvisorChipState::SameModel => "Advisor · Same model",
            AdvisorChipState::Always => "Advisor · On",
            AdvisorChipState::Auto => "Advisor",
        }
    }

    /// Compact chip label used when a crowded thread composer squeezes Model + Advisor labels
    /// (the eye icon / pulsing dot already identifies Advisor, so dropping the "Advisor · " prefix
    /// keeps state legible while freeing ~58 pt).
    pub fn compact_label(self) -> &'static str {
        match self { AdvisorChipState::Running => "Reviewing…", AdvisorChipState::Off => "Off", AdvisorChipState::SameModel => "Same", AdvisorChipState::Always => "On", AdvisorChipState::Auto => "" }
    }

    /// Spoken status segment used in accessible labels.
    pub fn spoken_status(self) -> &'static str {
        match self {
            AdvisorChipState::Running => "Reviewing",
            AdvisorChipState::Off => "Off",
            AdvisorChipState::SameModel => "Same model",
            AdvisorChipState::Always => "On",
            AdvisorChipState::Auto => "Cross-model",
        }
    }
}

/// Visual state of the quiet Auto-pilot chip in the Coordinator composer footer (Option A).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutopilotChipState {
    Off,
    Tripped { count: usize, circuit: bool },
    ReadyToSign(usize),
    Active { shepherding: usize, threshold: AutopilotAdvisorThreshold },
}

impl AutopilotChipState {
    /// Compact chip label rendered inside the fixed 24 pt composer footer slot (0 px CLS).
    pub fn chip_label(self) -> String {
        match self {
            AutopilotChipState::Off => "Auto-pilot".to_owned(),
            AutopilotChipState::Tripped { count, .. } => format!("Auto-pilot · {count}"),
            AutopilotChipState::ReadyToSign(_) => "Ready to sign".to_owned(),
            AutopilotChipState::Active { .. } => "Auto-pilot".to_owned(),
        }
    }

    /// Ultra-compact label when a crowded Coordinator composer would otherwise truncate the model picker.
    pub fn compact_label(self) -> String {
        match self { AutopilotChipState::Off | AutopilotChipState::Active { .. } => String::new(), AutopilotChipState::Tripped { count, .. } | AutopilotChipState::ReadyToSign(count) => count.to_string() }
    }

    /// Spoken status segment used in accessible labels.
    pub fn spoken_status(self) -> String {
        match self {
            AutopilotChipState::Off => "Off".to_owned(),
            AutopilotChipState::Tripped { count, circuit: true } => {
                format!("{} tripped", loom_core::words::plural(count, "thread"))
            }
            AutopilotChipState::Tripped { count, circuit: false } => {
                if count == 1 {
                    "1 thread needs you".to_owned()
                } else {
                    format!("{} need you", loom_core::words::plural(count, "thread"))
                }
            }
            AutopilotChipState::ReadyToSign(count) => {
                format!("Ready to sign, {}", loom_core::words::plural(count, "thread"))
            }
            AutopilotChipState::Active { threshold, .. } => format!("On, {}", threshold.label()),
        }
    }
}

/// True when a thread has an active Auto-pilot escalation (`CircuitTripped` or `PausedForHuman`)
/// that requires human attention while Auto-pilot is still effectively enabled on it.
pub fn autopilot_needs_human(project_autopilot: bool, t: &ThreadMeta) -> bool {
    !t.git.landed
        && !matches!(t.state.kind(), StateKind::Resolved | StateKind::Landing)
        && is_effective_enabled(project_autopilot, t.autopilot)
        && !t.autopilot_state.paused_by_user
        && matches!(t.autopilot_state.stage, AutopilotStage::CircuitTripped | AutopilotStage::PausedForHuman)
}

/// True when Hub Auto-pilot is actively running an async stage (`VerifyingSafeguards`,
/// `RunningAdvisor`, `AddressingAdvisor`, `Rebasing`, `PushingPr`) on a non-landed thread.
pub fn autopilot_hub_active(project_autopilot: bool, t: &ThreadMeta) -> bool {
    !t.git.landed
        && !matches!(t.state.kind(), StateKind::Resolved | StateKind::Landing)
        && is_effective_enabled(project_autopilot, t.autopilot)
        && !t.autopilot_state.paused_by_user
        && t.autopilot_state.stage.is_active()
}

/// True when a thread reached Stage 7 (`ReadyToSign`) under Auto-pilot and awaits human Sign & Merge.
pub fn autopilot_ready_to_sign(project_autopilot: bool, t: &ThreadMeta) -> bool {
    !t.git.landed
        && t.state.kind() == StateKind::ReadyForReview
        && is_effective_enabled(project_autopilot, t.autopilot)
        && !t.autopilot_state.paused_by_user
        && t.autopilot_state.stage == AutopilotStage::ReadyToSign
}

/// True when Auto-pilot is actively shepherding this thread (mid-stage or active code turn).
pub fn autopilot_shepherding(project_autopilot: bool, t: &ThreadMeta) -> bool {
    autopilot_hub_active(project_autopilot, t)
        || (!t.git.landed
            && t.repo().is_some()
            && is_effective_enabled(project_autopilot, t.autopilot)
            && !t.autopilot_state.paused_by_user
            && t.autopilot_state.stage == AutopilotStage::Idle
            && matches!(t.state.kind(), StateKind::Working | StateKind::Queued))
}

/// Derive the Coordinator composer's Auto-pilot chip state across all project threads.
pub fn autopilot_chip_state(
    project_autopilot: bool,
    threshold: AutopilotAdvisorThreshold,
    threads: &[ThreadMeta],
) -> AutopilotChipState {
    let mut tripped = 0usize;
    let mut any_circuit = false;
    let mut shepherding = 0usize;
    let mut ready = 0usize;
    for t in threads {
        if autopilot_needs_human(project_autopilot, t) {
            tripped += 1;
            if t.autopilot_state.stage == AutopilotStage::CircuitTripped {
                any_circuit = true;
            }
        } else if autopilot_shepherding(project_autopilot, t) {
            shepherding += 1;
        } else if autopilot_ready_to_sign(project_autopilot, t) {
            ready += 1;
        }
    }
    if tripped > 0 {
        AutopilotChipState::Tripped { count: tripped, circuit: any_circuit }
    } else if shepherding > 0 {
        AutopilotChipState::Active { shepherding, threshold }
    } else if ready > 0 {
        AutopilotChipState::ReadyToSign(ready)
    } else if project_autopilot {
        AutopilotChipState::Active { shepherding: 0, threshold }
    } else {
        AutopilotChipState::Off
    }
}

/// On-demand "Run second opinion" eligibility in Thread, matching Review's rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunAdvisorEligibility {
    pub can_run: bool,
    pub running: bool,
    pub label: &'static str,
    pub help: &'static str,
}

/// Short display label for a thinking effort level (used on the composer trigger and effort tiles).
pub fn effort_short(level: &str) -> String {
    match level.trim().to_ascii_lowercase().as_str() {
        "off" => "Off".to_owned(),
        "minimal" => "Min".to_owned(),
        "low" => "Low".to_owned(),
        "medium" => "Med".to_owned(),
        "high" => "High".to_owned(),
        "xhigh" => "XHigh".to_owned(),
        "max" => "Max".to_owned(),
        "" => "Off".to_owned(),
        other => title_word(other),
    }
}

/// Full spoken name for a thinking effort level (used in accessible labels and tooltips).
pub fn effort_spoken(level: &str) -> String {
    match level.trim().to_ascii_lowercase().as_str() {
        "off" => "Off".to_owned(),
        "minimal" => "Minimal".to_owned(),
        "low" => "Low".to_owned(),
        "medium" => "Medium".to_owned(),
        "high" => "High".to_owned(),
        "xhigh" => "Extra high".to_owned(),
        "max" => "Max".to_owned(),
        "" => "Off".to_owned(),
        other => title_word(other),
    }
}

/// Number of lit bars (0..=5) for a thinking effort level.
pub fn effort_bar_level(level: &str) -> usize {
    match level.trim().to_ascii_lowercase().as_str() {
        "off" | "" => 0,
        "minimal" | "low" => 1,
        "medium" => 2,
        "high" => 3,
        "xhigh" => 4,
        "max" => 5,
        _ => 2,
    }
}

/// Build the tactile Effort strip steps adapted to `supported` levels (from `effort_options_for` or
/// `ThreadMeta::thinking_levels`) while keeping the active `current` level represented.
pub fn effort_steps(supported: &[String], current: &str) -> Vec<EffortStep> {
    let has = |id: &str| supported.iter().any(|l| l == id);
    let mut ids: Vec<String> = if has("xhigh") && has("max") && !has("off") {
        ["low", "medium", "high", "xhigh", "max"].into_iter().map(str::to_owned).collect()
    } else if has("xhigh") && has("max") && has("off") {
        ["off", "low", "medium", "high", "xhigh", "max"].into_iter().map(str::to_owned).collect()
    } else if has("xhigh") && !has("max") {
        ["off", "low", "medium", "high", "xhigh"].into_iter().map(str::to_owned).collect()
    } else {
        ["off", "low", "medium", "high", "max"].into_iter().map(str::to_owned).collect()
    };

    if !current.is_empty() && !ids.iter().any(|id| id == current) {
        let rank = |s: &str| EFFORT_RANK.iter().position(|r| *r == s).unwrap_or(EFFORT_RANK.len());
        let want = rank(current);
        let pos = ids.iter().position(|id| rank(id) > want).unwrap_or(ids.len());
        ids.insert(pos, current.to_owned());
    }

    ids.into_iter()
        .map(|id| {
            let is_supported = supported.is_empty() || supported.iter().any(|l| l == &id);
            let selected = id == current;
            let short = effort_short(&id);
            let spoken = effort_spoken(&id);
            let bars = effort_bar_level(&id);
            EffortStep { id, short, spoken, bars, supported: is_supported, selected }
        })
        .collect()
}

/// Family label for clustering models in the 2-column deck.
pub fn model_family(_provider: &str, model: &str) -> String {
    let lower = model.trim().to_ascii_lowercase();
    let prefix = lower.split_once('/').map(|(p, _)| p).unwrap_or("");
    let tail = lower.rsplit_once('/').map_or(lower.as_str(), |(_, t)| t);
    if prefix.contains("anthropic")
        || tail.starts_with("claude")
        || matches!(tail, "opus" | "sonnet" | "haiku" | "fable")
    {
        "Anthropic".to_owned()
    } else if prefix.contains("gemini") || prefix.contains("google") || tail.starts_with("gemini") {
        "Google".to_owned()
    } else if prefix.contains("openai") || tail.starts_with("gpt") || tail.contains("codex") || tail.starts_with("o3") || tail.starts_with("o4") {
        "OpenAI".to_owned()
    } else if prefix.contains("xai") || tail.starts_with("grok") {
        "xAI".to_owned()
    } else if !prefix.is_empty() {
        let cleaned = prefix.strip_prefix("apple-").unwrap_or(prefix);
        title_word(cleaned)
    } else {
        "Models".to_owned()
    }
}

/// Group model options by family, preserving first-seen family order and per-family model order.
pub fn group_by_family(provider: &str, items: Vec<ModelOption>) -> Vec<(String, Vec<ModelOption>)> {
    let mut groups: Vec<(String, Vec<ModelOption>)> = Vec::new();
    for item in items {
        let fam = model_family(provider, &item.id);
        if let Some((_, list)) = groups.iter_mut().find(|(name, _)| *name == fam) {
            list.push(item);
        } else {
            groups.push((fam, vec![item]));
        }
    }
    groups
}

/// Subtle tier tag and depth micro-bar ratio (`0.25..=0.96`) derived from a model id.
pub fn model_tier(model: &str) -> (Option<&'static str>, f32) {
    let c = loom_core::advisor::canonical_model(model);
    if c.contains("opus") {
        (Some("Deep"), 0.96)
    } else if c.contains("fable") {
        (Some("Review"), 0.90)
    } else if c.contains("codex") || c.contains("gpt-5") || c.starts_with("o3") || c.starts_with("o4") {
        (Some("Code"), 0.86)
    } else if c.contains("pro") {
        (Some("Pro"), 0.80)
    } else if c.contains("sonnet") {
        (Some("Balanced"), 0.74)
    } else if c.contains("argon") || c.contains("carbon") || c.contains("hydrogen") {
        (Some("Balanced"), 0.72)
    } else if c.contains("neon") {
        (Some("Fast+"), 0.68)
    } else if c.contains("flash-lite") || c.contains("mini") || c.contains("nano") {
        (Some("Lite"), 0.30)
    } else if c.contains("flash") {
        (Some("Fast"), 0.48)
    } else if c.contains("haiku") {
        (Some("Fast"), 0.36)
    } else {
        (None, 0.60)
    }
}

/// Derive the live Advisor chip state. Pass `code_thread_model = Some(model)` for a code thread
/// (so `CrossModel` same-model skips are surfaced) and `None` for Coordinator or research threads.
pub fn advisor_chip_state(
    policy: AdvisorReview,
    advisor_model: &str,
    code_thread_model: Option<&str>,
    running: bool,
) -> AdvisorChipState {
    if running {
        AdvisorChipState::Running
    } else if policy == AdvisorReview::Off {
        AdvisorChipState::Off
    } else if policy == AdvisorReview::CrossModel
        && code_thread_model.is_some_and(|tm| loom_core::advisor::same_model(tm, advisor_model))
    {
        AdvisorChipState::SameModel
    } else if policy == AdvisorReview::Always {
        AdvisorChipState::Always
    } else {
        AdvisorChipState::Auto
    }
}

/// Eligibility of "Run second opinion" inside a Thread's Advisor popover (matches Review).
pub fn run_advisor_eligibility(
    t: &ThreadMeta,
    rec: Option<&AdvisorRecord>,
    project_status: ProjectStatus,
) -> RunAdvisorEligibility {
    let running = rec.is_some_and(|a| a.status == ReviewStatus::Running);
    let paused = project_status != ProjectStatus::Active;
    let has_branch = t.branch().is_some() && t.base_oid().is_some();
    let merged = super::review::merged(t);
    let landing = t.state == ThreadState::Landing;
    let working = t.state == ThreadState::Working;
    let can_run = !running && !paused && has_branch && !merged && !landing && !working && t.git.ahead > 0;
    let label = if running { "Reviewing…" } else { "Run second opinion" };
    let help = if running {
        "Advisor is reviewing this diff now"
    } else if paused {
        "Resume the project to run a second opinion"
    } else if !has_branch {
        "Second opinion is only available for code threads with a branch"
    } else if merged {
        "This thread is already merged"
    } else if landing {
        "This thread is merging now"
    } else if working {
        "Wait for the thread to finish its turn before running a second opinion"
    } else if t.git.ahead == 0 {
        "This thread has no commits ahead of its base to review"
    } else {
        "Run an unanchored, read-only Advisor review of this diff and its safeguards"
    };
    RunAdvisorEligibility { can_run, running, label, help }
}

/// Five ascending vertical signal bars drawn with pure Rune geometry (zero text glyphs).
pub fn signal_bars(k: &Kit, lit: usize, muted: bool) -> El {
    let on_ink = if muted { k.c.text_muted } else { k.c.text_accent };
    let off_ink = k.c.text_faint.alpha(if k.dark { 0.34 } else { 0.30 });
    let mut bars = row().items_end().gap(1.5).h(11.0).a11y_hidden();
    for (i, h) in BAR_HEIGHTS.into_iter().enumerate() {
        let color = if i < lit { on_ink } else { off_ink };
        bars = bars.child(el().size(2.0, h).radius(1.0).fill(color));
    }
    bars
}

/// 1 px hairline vertical divider separating Model/Effort from the Advisor chip.
pub fn hairline_divider(k: &Kit) -> El {
    el().size(1.0, 14.0).fill(k.c.border_base).a11y_hidden()
}

fn coord_pending_switch(p: &Project, coord: &AgentChoice, coord_running: Option<&AgentChoice>) -> Option<PendingSwitchSpec> {
    let running = coord_running.filter(|r| *r != coord)?;
    let (sl_c, ch_c) = (p.slug.clone(), running.clone());
    let (sl_f, ch_f) = (p.slug.clone(), coord.clone());
    Some(PendingSwitchSpec {
        next_summary: format!("{} · {}", loom_engine::model_display(&coord.provider, &coord.model), effort_short(&coord.effort)),
        running_summary: format!("{} · {}", loom_engine::model_display(&running.provider, &running.model), effort_short(&running.effort)),
        force_label: "Force stop & re-run",
        force_help: "Cancel the current Coordinator turn and re-run it immediately on the new setting".to_owned(),
        on_cancel: Rc::new(move |s: &mut UiState| {
            s.send(Command::UpdateProject { slug: sl_c.clone(), edit: ProjectEdit::Coordinator(ch_c.clone()) });
        }),
        on_force: Rc::new(move |s: &mut UiState| {
            s.send(Command::ForceStopAndSwitchCoordinator { slug: sl_f.clone(), choice: ch_f.clone() });
        }),
    })
}

fn coord_autopilot_btn(s: &UiState, k: &Kit, eff: &loom_core::model::Settings, paused: bool, layout: ContextChipLayout) -> El {
    let autopilot_open = s.open_menu.as_deref() == Some(COORD_AUTOPILOT_MENU);
    let threads = s.view().map_or(&[][..], |v| v.threads.as_slice());
    let ap_state = autopilot_chip_state(eff.autopilot, eff.autopilot_advisor_threshold, threads);
    let ap_help = if paused {
        "Auto-pilot · Paused: resume the project to configure".to_owned()
    } else {
        match ap_state {
            AutopilotChipState::Off => "Auto-pilot is off. Click to enable automatic checks, fixes, rebases, and PR push (stops before Sign & Merge).".to_owned(),
            AutopilotChipState::Tripped { count, .. } => format!("Auto-pilot paused on {} · Click to inspect or Pause all", loom_core::words::plural(count, "thread")),
            AutopilotChipState::ReadyToSign(count) => format!("Auto-pilot finished: {} ready for your Sign & Merge", loom_core::words::plural(count, "thread")),
            AutopilotChipState::Active { shepherding, threshold } if shepherding > 0 => format!(
                "Auto-pilot active on {} (Advisor: {}, max {} loops) · Never merges",
                loom_core::words::plural(shepherding, "thread"),
                threshold.label(),
                clamp_max_loops(eff.autopilot_max_loops)
            ),
            AutopilotChipState::Active { threshold, .. } => format!(
                "Auto-pilot on (Advisor: {}, max {} loops) · Runs active code threads until Sign & Merge",
                threshold.label(),
                clamp_max_loops(eff.autopilot_max_loops)
            ),
        }
    };
    autopilot_chip(k, AutopilotChipSpec { key: "composer-autopilot", menu_key: COORD_AUTOPILOT_MENU, state: ap_state, help: ap_help, open: autopilot_open, disabled: paused, layout })
}

fn push_coord_popovers(s: &UiState, cx: &Cx<UiState>, k: &Kit, p: &Project, coord: &AgentChoice, coord_running: Option<&AgentChoice>, layer: &mut Vec<El>) {
    let coord_busy = s.view().is_some_and(|v| v.busy);
    let pending_switch = coord_pending_switch(p, coord, coord_running);
    match s.open_menu.as_deref() {
        Some(COORD_MODEL_MENU) => {
            let options = project_model_options(s, &coord.provider, &coord.model);
            let (slug, prov, cur_effort) = (p.slug.clone(), coord.provider.clone(), coord.effort.clone());
            let on_model: PickFn = Rc::new(move |s: &mut UiState, next_model: String| {
                let next_effort = super::settings::fit_effort(&super::settings::effort_options_for(s, &prov, &next_model), &cur_effort);
                s.send(Command::UpdateProject { slug: slug.clone(), edit: ProjectEdit::Coordinator(AgentChoice { provider: prov.clone(), model: next_model, effort: next_effort }) });
            });
            layer.push(model_picker_popover(
                k,
                ModelPopoverSpec {
                    anchor: "composer-model",
                    clear_gap: popover_clear_gap(cx, "composer-model", "composer-header", "composer"),
                    triggers: &COORD_TRIGGERS,
                    title: "Coordinator model",
                    dialog_label: "Coordinator model",
                    scope_badge: "This project",
                    footer_note: (coord_busy && pending_switch.is_none()).then_some("Applies on next turn"),
                    provider: &coord.provider,
                    current_model: &coord.model,
                    running_model: coord_running.map(|r| r.model.as_str()),
                    pending_switch,
                    options,
                    on_model,
                },
            ));
        }
        Some(COORD_EFFORT_MENU) => {
            let levels = super::settings::effort_options_for(s, &coord.provider, &coord.model);
            let (slug_e, prov_e, cur_model_e) = (p.slug.clone(), coord.provider.clone(), coord.model.clone());
            let on_effort: PickFn = Rc::new(move |s: &mut UiState, next_effort: String| {
                s.send(Command::UpdateProject { slug: slug_e.clone(), edit: ProjectEdit::Coordinator(AgentChoice { provider: prov_e.clone(), model: cur_model_e.clone(), effort: next_effort }) });
            });
            layer.push(effort_picker_popover(
                k,
                EffortPopoverSpec {
                    anchor: "composer-effort",
                    clear_gap: popover_clear_gap(cx, "composer-effort", "composer-header", "composer"),
                    triggers: &COORD_TRIGGERS,
                    dialog_label: "Coordinator thinking effort",
                    scope_badge: "This project",
                    a11y_subject: "Coordinator",
                    footer_note: (coord_busy && pending_switch.is_none()).then_some("Applies on next turn"),
                    current_effort: &coord.effort,
                    levels: &levels,
                    pending_switch,
                    on_effort,
                },
            ));
        }
        Some(COORD_ADVISOR_MENU) => layer.push(advisor_popover(s, k, p, None, "composer-advisor", popover_clear_gap(cx, "composer-advisor", "composer-header", "composer"), &COORD_TRIGGERS)),
        Some(COORD_AUTOPILOT_MENU) => layer.push(autopilot_popover(s, k, p, "composer-autopilot", popover_clear_gap(cx, "composer-autopilot", "composer-header", "composer"), &COORD_TRIGGERS)),
        _ => {}
    }
}

fn coord_model_and_effort_btns(s: &UiState, k: &Kit, coord: &AgentChoice, paused: bool) -> (El, El, f32, f32) {
    let model_name = loom_engine::model_display(&coord.provider, &coord.model);
    let effort_lbl = effort_short(&coord.effort);
    let effort_full = effort_spoken(&coord.effort);
    let model_open = s.open_menu.as_deref() == Some(COORD_MODEL_MENU);
    let effort_open = s.open_menu.as_deref() == Some(COORD_EFFORT_MENU);
    let coord_busy = s.view().is_some_and(|v| v.busy);
    let model_help = if paused { format!("{model_name} · Paused: resume the project to change model") } else if coord_busy { format!("{model_name} · Switch Coordinator model (applies on next turn)") } else { format!("{model_name} · Switch Coordinator model") };
    let effort_help = if paused { format!("{effort_full} effort · Paused: resume the project to change effort") } else if coord_busy { format!("{effort_full} effort · Switch Coordinator thinking effort (applies on next turn)") } else { format!("{effort_full} effort · Switch Coordinator thinking effort") };
    let model_est_w = rune::text::measure(&model_name, &[], theme::mono(k.ty.text_xsmall), None).0 + 16.0;
    let effort_est_w = rune::text::measure(&effort_lbl, &[], theme::mono(k.ty.text_xsmall), None).0 + 30.0;
    let model_btn = trigger_button(k, TriggerSpec { key: "composer-model", menu_key: COORD_MODEL_MENU, label: format!("Coordinator model: {model_name}"), help: model_help, interaction: TriggerInteraction::of_open(model_open).disabled_if(paused), shrink: true, tone: TriggerTone::Plain }, vec![trunc::end(text(model_name.clone()).font(theme::mono(k.ty.text_xsmall)).color(if paused { k.c.text_faint } else { k.c.text_muted }).nowrap(), model_name).shrink().min_w(0.0)]);
    let effort_btn = trigger_button(k, TriggerSpec { key: "composer-effort", menu_key: COORD_EFFORT_MENU, label: format!("Coordinator effort: {effort_full}"), help: effort_help, interaction: TriggerInteraction::of_open(effort_open).disabled_if(paused), shrink: false, tone: TriggerTone::Plain }, vec![signal_bars(k, effort_bar_level(&coord.effort), paused), text(effort_lbl).font(theme::mono(k.ty.text_xsmall)).color(if paused { k.c.text_faint } else { k.c.text_muted }).nowrap()]);
    (model_btn, effort_btn, model_est_w, effort_est_w)
}

/// Coordinator composer footer controls: clickable Model trigger, Signal-Bar Effort trigger,
/// hairline divider, live Advisor chip, Auto-pilot chip, and quiet Usage trigger, plus popovers.
pub fn coordinator_controls(s: &UiState, cx: &Cx<UiState>, k: &Kit, p: &Project, avail_w: f32, layer: &mut Vec<El>) -> Vec<El> {
    let paused = p.status != ProjectStatus::Active;
    let eff = s.effective(p);
    let coord = &eff.coordinator;
    let (model_btn, effort_btn, model_est_w, effort_est_w) = coord_model_and_effort_btns(s, k, coord, paused);
    let advisor_open = s.open_menu.as_deref() == Some(COORD_ADVISOR_MENU);
    let coord_running = s.view().filter(|v| v.busy).and_then(|v| v.coord_running.clone());
    let running_count = s.view().map_or(0, |v| v.advisors.values().filter(|a| a.status == ReviewStatus::Running).count());
    let chip_state = advisor_chip_state(eff.advisor_review, &eff.advisor.model, None, running_count > 0);
    let advisor_name = loom_engine::model_display(&eff.advisor.provider, &eff.advisor.model);
    let advisor_help = if paused { "Pre-land Advisor · Paused: resume the project to configure".to_owned() } else if running_count > 0 { format!("Pre-land Advisor is reviewing {} · {advisor_name}", loom_core::words::plural(running_count, "thread")) } else { format!("Pre-land Advisor: {} ({advisor_name}) · Project-wide", eff.advisor_review.label()) };
    let advisor_est_w = rune::text::measure(chip_state.chip_label(), &[], k.ty.text_xsmall_medium, None).0 + 28.0;
    let threads = s.view().map_or(&[][..], |v| v.threads.as_slice());
    let ap_est_w = rune::text::measure(&autopilot_chip_state(eff.autopilot, eff.autopilot_advisor_threshold, threads).chip_label(), &[], k.ty.text_xsmall_medium, None).0 + 28.0;
    let usage_summary = s.view().and_then(|v| project_usage_breakdown(&v.usage, &v.threads));
    let usage_open = s.open_menu.as_deref() == Some(COORD_USAGE_MENU);
    let usage_full_w = usage_summary.as_ref().map_or(0.0, |u| rune::text::measure(&theme::tokens(u.totals.tokens()), &[], theme::mono(k.ty.text_xsmall), None).0 + 24.0);
    // Collapse Advisor -> Usage -> Auto-pilot progressively so composer-model never truncates.
    let compact_advisor = model_est_w + effort_est_w + advisor_est_w + ap_est_w + 64.0 > avail_w;
    let active_adv_w = if compact_advisor { rune::text::measure(chip_state.compact_label(), &[], k.ty.text_xsmall_medium, None).0 + 36.0 } else { advisor_est_w + 12.0 };
    let compact_usage = usage_summary.is_some() && (model_est_w + effort_est_w + active_adv_w + ap_est_w + usage_full_w + 56.0 > avail_w);
    let active_usage_w = if compact_usage { 36.0 } else { usage_full_w };
    let ap_layout = if model_est_w + effort_est_w + active_adv_w + ap_est_w + active_usage_w + 56.0 > avail_w { ContextChipLayout::Compact } else { ContextChipLayout::Full };
    let advisor_btn = advisor_chip(s, k, AdvisorChipSpec { key: "composer-advisor", menu_key: COORD_ADVISOR_MENU, state: chip_state, help: advisor_help, interaction: TriggerInteraction::of_open(advisor_open).disabled_if(paused), compact: compact_advisor });
    let autopilot_btn = coord_autopilot_btn(s, k, &eff, paused, ap_layout);
    if !paused { push_coord_popovers(s, cx, k, p, coord, coord_running.as_ref(), layer); }
    let mut out = vec![model_btn, effort_btn, hairline_divider(k), advisor_btn, autopilot_btn];
    if let Some(usage) = usage_summary {
        if usage_open { layer.push(coord_usage_popover(k, &usage, "composer-usage", popover_clear_gap(cx, "composer-usage", "composer-header", "composer"), &COORD_TRIGGERS)); }
        out.push(coord_usage_chip(k, &usage, usage_open, if compact_usage { ContextChipLayout::Compact } else { ContextChipLayout::Full }));
    }
    out
}

fn thread_pending_switch(p: &Project, t: &ThreadMeta) -> Option<PendingSwitchSpec> {
    if t.state != ThreadState::Working {
        return None;
    }
    let pm = t.pending_model.as_ref().filter(|pm| pm.model != t.model || pm.effort != t.effort)?;
    let (sl_c, th_c, m_c, e_c) = (p.slug.clone(), t.id.clone(), t.model.clone(), t.effort.clone());
    let (sl_f, th_f, m_f, e_f) = (p.slug.clone(), t.id.clone(), pm.model.clone(), pm.effort.clone());
    Some(PendingSwitchSpec {
        next_summary: format!("{} · {}", loom_engine::model_display(&t.provider, &pm.model), effort_short(&pm.effort)),
        running_summary: format!("{} · {}", loom_engine::model_display(&t.provider, &t.model), effort_short(&t.effort)),
        force_label: "Force stop & resume",
        force_help: "Stop the running turn immediately and resume on the new model and effort. Keeps history and worktree.".to_owned(),
        on_cancel: Rc::new(move |s: &mut UiState| {
            s.send(Command::SetThreadModel { slug: sl_c.clone(), tid: th_c.clone(), model: m_c.clone(), effort: e_c.clone() });
        }),
        on_force: Rc::new(move |s: &mut UiState| {
            s.send(Command::ForceStopAndSwitchThreadModel { slug: sl_f.clone(), tid: th_f.clone(), model: m_f.clone(), effort: e_f.clone() });
        }),
    })
}

fn thread_model_and_effort_btns(s: &UiState, k: &Kit, t: &ThreadMeta, paused: bool) -> (El, El, f32, f32) {
    let working = t.state == ThreadState::Working;
    let runnable = loom_engine::PROVIDERS.contains(&t.provider.as_str());
    let disabled_model = paused || !runnable;
    let model_name = loom_engine::model_display(&t.provider, &t.model);
    let effort_lbl = effort_short(&t.effort);
    let effort_full = effort_spoken(&t.effort);
    let model_open = s.open_menu.as_deref() == Some(THREAD_MODEL_MENU);
    let effort_open = s.open_menu.as_deref() == Some(THREAD_EFFORT_MENU);
    let trail: Vec<String> = t.model_trail().iter().map(|m| loom_engine::model_display(&t.provider, m)).collect();
    let model_help = if paused {
        format!("{model_name} · Paused: resume the project to change model")
    } else if runnable && trail.len() > 1 {
        format!("{model_name}. Ran on {}", trail.join(", then "))
    } else if working {
        format!("{model_name} · Switch thread model (applies after this turn)")
    } else {
        format!("{model_name} · Switch thread model")
    };
    let effort_help = if paused {
        format!("{effort_full} effort · Paused: resume the project to change effort")
    } else if working {
        format!("{effort_full} effort · Switch thinking effort (applies after this turn)")
    } else {
        format!("{effort_full} effort · Switch thread thinking effort")
    };
    let model_est_w = rune::text::measure(&model_name, &[], theme::mono(k.ty.text_xsmall), None).0 + 18.0;
    let effort_est_w = rune::text::measure(&effort_lbl, &[], theme::mono(k.ty.text_xsmall), None).0 + 34.0;
    let model_btn = trigger_button(
        k,
        TriggerSpec { key: "thread-composer-model", menu_key: THREAD_MODEL_MENU, label: format!("Thread model: {model_name}"), help: model_help, interaction: TriggerInteraction::of_open(model_open).disabled_if(disabled_model), shrink: true, tone: TriggerTone::Plain },
        vec![trunc::end(text(model_name.clone()).font(theme::mono(k.ty.text_xsmall)).color(if disabled_model { k.c.text_faint } else { k.c.text_muted }).nowrap(), model_name).shrink().min_w(0.0)],
    );
    let effort_btn = trigger_button(
        k,
        TriggerSpec { key: "thread-composer-effort", menu_key: THREAD_EFFORT_MENU, label: format!("Thread effort: {effort_full}"), help: effort_help, interaction: TriggerInteraction::of_open(effort_open).disabled_if(disabled_model), shrink: false, tone: TriggerTone::Plain },
        vec![signal_bars(k, effort_bar_level(&t.effort), disabled_model), text(effort_lbl).font(theme::mono(k.ty.text_xsmall)).color(if disabled_model { k.c.text_faint } else { k.c.text_muted }).nowrap()],
    );
    (model_btn, effort_btn, model_est_w, effort_est_w)
}

fn push_thread_model_popover(s: &UiState, cx: &Cx<UiState>, k: &Kit, p: &Project, t: &ThreadMeta, want: (&str, &str), layer: &mut Vec<El>) {
    let (want_model, want_effort) = want;
    let working = t.state == ThreadState::Working;
    let pending_switch = thread_pending_switch(p, t);
    let options = thread_model_options(s, t, want_model);
    let (sl, th, prov, cur_effort) = (p.slug.clone(), t.id.clone(), t.provider.clone(), want_effort.to_owned());
    let on_model: PickFn = Rc::new(move |s: &mut UiState, next_model: String| {
        let next_effort = super::settings::fit_effort(&super::settings::effort_options_for(s, &prov, &next_model), &cur_effort);
        s.send(Command::SetThreadModel { slug: sl.clone(), tid: th.clone(), model: next_model, effort: next_effort });
    });
    layer.push(model_picker_popover(
        k,
        ModelPopoverSpec {
            anchor: "thread-composer-model",
            clear_gap: popover_clear_gap(cx, "thread-composer-model", "thread-composer-header", "thread-composer"),
            triggers: &THREAD_TRIGGERS,
            title: "Thread model",
            dialog_label: "Thread model",
            scope_badge: "This thread",
            footer_note: (working && pending_switch.is_none()).then_some("Applies after this turn"),
            provider: &t.provider,
            current_model: want_model,
            running_model: working.then_some(t.model.as_str()),
            pending_switch,
            options,
            on_model,
        },
    ));
}

fn push_thread_popovers(s: &UiState, cx: &Cx<UiState>, k: &Kit, p: &Project, t: &ThreadMeta, disabled_model: bool, layer: &mut Vec<El>) {
    let paused = p.status != ProjectStatus::Active;
    let working = t.state == ThreadState::Working;
    let (want_model, want_effort) = match &t.pending_model {
        Some(pm) => (pm.model.clone(), pm.effort.clone()),
        None => (t.model.clone(), t.effort.clone()),
    };
    match s.open_menu.as_deref() {
        Some(THREAD_MODEL_MENU) if !disabled_model => push_thread_model_popover(s, cx, k, p, t, (&want_model, &want_effort), layer),
        Some(THREAD_EFFORT_MENU) if !disabled_model => {
            let pending_switch = thread_pending_switch(p, t);
            let levels = if t.pending_model.is_none() && !t.thinking_levels.is_empty() {
                t.thinking_levels.clone()
            } else {
                super::settings::effort_options_for(s, &t.provider, &want_model)
            };
            let (sl_e, th_e, cur_model_e) = (p.slug.clone(), t.id.clone(), want_model);
            let on_effort: PickFn = Rc::new(move |s: &mut UiState, next_effort: String| {
                s.send(Command::SetThreadModel { slug: sl_e.clone(), tid: th_e.clone(), model: cur_model_e.clone(), effort: next_effort });
            });
            layer.push(effort_picker_popover(
                k,
                EffortPopoverSpec {
                    anchor: "thread-composer-effort",
                    clear_gap: popover_clear_gap(cx, "thread-composer-effort", "thread-composer-header", "thread-composer"),
                    triggers: &THREAD_TRIGGERS,
                    dialog_label: "Thread thinking effort",
                    scope_badge: "This thread",
                    a11y_subject: "thread",
                    footer_note: (pending_switch.is_none() && working).then_some("Applies after this turn"),
                    current_effort: &want_effort,
                    levels: &levels,
                    pending_switch,
                    on_effort,
                },
            ));
        }
        Some(THREAD_ADVISOR_MENU) if !paused => layer.push(advisor_popover(s, k, p, Some(t), "thread-composer-advisor", popover_clear_gap(cx, "thread-composer-advisor", "thread-composer-header", "thread-composer"), &THREAD_TRIGGERS)),
        _ => {}
    }
}

/// Thread composer footer controls: clickable Model trigger, Signal-Bar Effort trigger,
/// hairline divider, and live Advisor chip (with Same-model skip awareness), plus anchored popovers.
pub fn thread_controls(s: &UiState, cx: &Cx<UiState>, k: &Kit, p: &Project, t: &ThreadMeta, avail_w: f32, layer: &mut Vec<El>) -> Vec<El> {
    let paused = p.status != ProjectStatus::Active;
    let disabled_model = paused || !loom_engine::PROVIDERS.contains(&t.provider.as_str());
    let model_name = loom_engine::model_display(&t.provider, &t.model);
    let advisor_open = s.open_menu.as_deref() == Some(THREAD_ADVISOR_MENU);
    let context_open = s.open_menu.as_deref() == Some(THREAD_CONTEXT_MENU);
    let ctx_summary = s.view().and_then(|v| loom_core::usage::thread_context_summary(&v.usage, &t.id));
    let (model_btn, effort_btn, model_est_w, effort_est_w) = thread_model_and_effort_btns(s, k, t, paused);
    let eff = s.effective(p);
    let advisor_running = s.advisor(&t.id).is_some_and(|a| a.status == ReviewStatus::Running);
    let chip_state = advisor_chip_state(eff.advisor_review, &eff.advisor.model, t.repo().is_some().then_some(t.model.as_str()), advisor_running);
    let advisor_name = loom_engine::model_display(&eff.advisor.provider, &eff.advisor.model);
    let advisor_help = match chip_state {
        _ if paused => "Pre-land Advisor · Paused: resume the project to configure".to_owned(),
        AdvisorChipState::Running => format!("Pre-land Advisor is reviewing this diff with {advisor_name}"),
        AdvisorChipState::SameModel => format!("Pre-land Advisor skipped on this thread: both use {model_name}. Click to switch policy or model."),
        AdvisorChipState::Off => format!("Pre-land Advisor is on demand ({advisor_name}). Click to configure or run."),
        AdvisorChipState::Always => format!("Pre-land Advisor: Always ({advisor_name}) · Click to configure or run"),
        AdvisorChipState::Auto => format!("Pre-land Advisor: Auto ({advisor_name}) · Click to configure or run"),
    };
    let advisor_est_w = rune::text::measure(chip_state.chip_label(), &[], k.ty.text_xsmall_medium, None).0 + 28.0;
    let ctx_reserve = ctx_summary.as_ref().map_or(0.0, |sum| rune::text::measure(&context_compact_label(sum), &[], theme::mono(k.ty.text_xsmall), None).0 + 16.0);
    let compact_advisor = model_est_w + effort_est_w + advisor_est_w + ctx_reserve + 40.0 > avail_w;
    let advisor_btn = advisor_chip(s, k, AdvisorChipSpec { key: "thread-composer-advisor", menu_key: THREAD_ADVISOR_MENU, state: chip_state, help: advisor_help, interaction: TriggerInteraction::of_open(advisor_open).disabled_if(paused), compact: compact_advisor });
    push_thread_popovers(s, cx, k, p, t, disabled_model, layer);
    let mut out = vec![model_btn, effort_btn, hairline_divider(k), advisor_btn];
    if let Some(summary) = ctx_summary {
        let active_adv_w = if compact_advisor { rune::text::measure(chip_state.compact_label(), &[], k.ty.text_xsmall_medium, None).0 + 28.0 } else { advisor_est_w };
        let ctx_layout = if model_est_w + effort_est_w + active_adv_w + 260.0 > avail_w { ContextChipLayout::Compact } else { ContextChipLayout::Full };
        if context_open {
            let gap = popover_clear_gap(cx, "thread-context", "thread-composer-header", "thread-composer");
            layer.push(thread_context_popover(s, k, p, t, &summary, "thread-context", gap, &THREAD_TRIGGERS));
        }
        out.push(thread_context_chip(k, &summary, context_open, ctx_layout));
    }
    out
}

// ---- Trigger buttons ------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum TriggerTone {
    Plain,
    MutedOff,
    Warning,
    Danger,
    Running,
    Ready,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TriggerInteraction {
    Closed,
    Open,
    Disabled,
}

impl TriggerInteraction {
    const fn of_open(open: bool) -> Self {
        if open { Self::Open } else { Self::Closed }
    }
    const fn disabled_if(self, disabled: bool) -> Self {
        if disabled { Self::Disabled } else { self }
    }
}

struct TriggerSpec {
    key: &'static str,
    menu_key: &'static str,
    label: String,
    help: String,
    interaction: TriggerInteraction,
    shrink: bool,
    tone: TriggerTone,
}

fn trigger_button(k: &Kit, spec: TriggerSpec, children: Vec<El>) -> El {
    let open = spec.interaction == TriggerInteraction::Open;
    let disabled = spec.interaction == TriggerInteraction::Disabled;
    let (fill, border, chev_ink) = match spec.tone {
        TriggerTone::Running => (
            k.c.text_accent.alpha(if k.dark { 0.14 } else { 0.10 }),
            k.c.text_accent.alpha(if k.dark { 0.34 } else { 0.28 }),
            k.c.text_accent,
        ),
        TriggerTone::Warning => (
            k.c.warning.icon.alpha(if k.dark { 0.14 } else { 0.10 }),
            k.c.warning.icon.alpha(if k.dark { 0.34 } else { 0.28 }),
            k.c.warning.icon,
        ),
        TriggerTone::Danger => (
            k.c.danger.icon.alpha(if k.dark { 0.14 } else { 0.10 }),
            k.c.danger.icon.alpha(if k.dark { 0.34 } else { 0.28 }),
            k.c.danger.icon,
        ),
        TriggerTone::Ready => (
            k.c.success.icon.alpha(if k.dark { 0.14 } else { 0.10 }),
            k.c.success.icon.alpha(if k.dark { 0.34 } else { 0.28 }),
            k.c.success.icon,
        ),
        TriggerTone::Plain | TriggerTone::MutedOff if open => (k.c.layer_02, k.c.border_base, k.c.text_muted),
        TriggerTone::Plain | TriggerTone::MutedOff => (Color::TRANSPARENT, Color::TRANSPARENT, k.c.text_faint),
    };
    let mut inner = row()
        .key(spec.key)
        .h(theme::rhythm_from_kit(k).composer_btn_h)
        .px(theme::TRIGGER_PAD_X)
        .gap(4.0)
        .center_y()
        .radius(6.0)
        .fill(fill)
        .border(1.0, border)
        .role("button")
        .label(spec.label)
        .help(spec.help);
    if !disabled {
        inner = inner.has_popup(HasPopup::Dialog).expanded(open);
    }
    if spec.shrink {
        inner = inner.shrink().min_w(0.0);
    }
    for c in children {
        inner = inner.child(c);
    }
    inner = inner.child(rune::icon(&theme::CHEVRON_DOWN, 10.0).color(chev_ink).a11y_hidden());
    if disabled {
        return inner.disabled(true).opacity(0.5);
    }
    let mk = spec.menu_key;
    k.interactive(inner.focusable(true))
        .on_press(move |s: &mut UiState| {
            s.open_menu = if s.open_menu.as_deref() == Some(mk) { None } else { Some(mk.to_owned()) };
        })
        .press_scale(theme::motion::PRESS_SCALE)
}

struct AdvisorChipSpec {
    key: &'static str,
    menu_key: &'static str,
    state: AdvisorChipState,
    help: String,
    interaction: TriggerInteraction,
    compact: bool,
}

fn advisor_chip(s: &UiState, k: &Kit, spec: AdvisorChipSpec) -> El {
    let tone = match spec.state {
        AdvisorChipState::Running => TriggerTone::Running,
        AdvisorChipState::SameModel | AdvisorChipState::Off => TriggerTone::MutedOff,
        AdvisorChipState::Always | AdvisorChipState::Auto => TriggerTone::Plain,
    };
    let ink = match spec.state {
        AdvisorChipState::Running => k.c.text_accent,
        AdvisorChipState::SameModel => k.c.text_muted,
        AdvisorChipState::Off => k.c.text_faint,
        AdvisorChipState::Always | AdvisorChipState::Auto => k.c.text_muted,
    };
    let lead = if spec.state == AdvisorChipState::Running {
        // Subtle accent pulse on the scope clock (static under Reduce Motion). It paints from
        // `scope_live`, so the pulse needs no view build.
        let pulse = |t: f32| 0.45 + 0.55 * (0.5 + 0.5 * (t * 4.5).sin());
        match crate::scope::clock(s) {
            Some(t) => {
                let (live, ink) = (s.scope_live.clone(), k.c.text_accent);
                crate::scope::live_canvas(&live, move |size, now| {
                    let r = size[0].min(size[1]) / 2.0;
                    rune::Shape::new().rounded_rect([0.0, 0.0, size[0], size[1]], r, ink.alpha(pulse(now.unwrap_or(t))))
                })
                .size(7.0, 7.0)
                .a11y_hidden()
            }
            None => el().size(7.0, 7.0).radius(3.5).fill(k.c.text_accent).a11y_hidden(),
        }
    } else {
        rune::icon(&rune_kit::glyphs::EYE, 12.0).color(ink).a11y_hidden()
    };
    let words = if spec.compact { spec.state.compact_label() } else { spec.state.chip_label() };
    let shrink = !words.is_empty() && matches!(spec.state, AdvisorChipState::Running | AdvisorChipState::SameModel);
    let label_el = text(words).font(k.ty.text_xsmall_medium).color(ink).nowrap();
    let children = if words.is_empty() { vec![lead] } else if shrink { vec![lead, trunc::end(label_el, spec.state.chip_label().to_owned()).shrink().min_w(0.0)] } else { vec![lead, label_el] };
    trigger_button(
        k,
        TriggerSpec {
            key: spec.key,
            menu_key: spec.menu_key,
            label: format!("Pre-land Advisor: {}", spec.state.spoken_status()),
            help: spec.help,
            interaction: spec.interaction,
            shrink,
            tone,
        },
        children,
    )
}

struct AutopilotChipSpec {
    key: &'static str,
    menu_key: &'static str,
    state: AutopilotChipState,
    help: String,
    open: bool,
    disabled: bool,
    layout: ContextChipLayout,
}

fn autopilot_chip(k: &Kit, spec: AutopilotChipSpec) -> El {
    let (tone, ink) = match spec.state {
        AutopilotChipState::Off => (TriggerTone::MutedOff, k.c.text_faint),
        AutopilotChipState::Tripped { .. } => (TriggerTone::Warning, k.c.warning.icon),
        AutopilotChipState::ReadyToSign(_) => (TriggerTone::Ready, k.c.success.icon),
        AutopilotChipState::Active { .. } => (TriggerTone::Running, k.c.text_accent),
    };
    let dot = el().size(7.0, 7.0).radius(3.5).fill(ink).a11y_hidden();
    let words = if spec.layout == ContextChipLayout::Compact { spec.state.compact_label() } else { spec.state.chip_label() };
    let children = if words.is_empty() { vec![dot] } else { vec![dot, text(words).font(k.ty.text_xsmall_medium).color(ink).nowrap()] };
    trigger_button(
        k,
        TriggerSpec {
            key: spec.key,
            menu_key: spec.menu_key,
            label: format!("Auto-pilot: {}", spec.state.spoken_status()),
            help: spec.help,
            interaction: TriggerInteraction::of_open(spec.open).disabled_if(spec.disabled),
            shrink: false,
            tone,
        },
        children,
    )
}

// ---- Model options builders -----------------------------------------------------------------------

fn project_model_options(s: &UiState, provider: &str, current: &str) -> Vec<ModelOption> {
    let mut models = s.picker_models_for(provider, &[current]);
    if !current.is_empty() && !models.iter().any(|m| m == current) {
        models.insert(0, current.to_owned());
    }
    let labels = loom_engine::model_labels(provider, &models);
    models
        .into_iter()
        .zip(labels)
        .map(|(id, label)| ModelOption { help: format!("Use {label}"), id, label, disabled: false })
        .collect()
}

fn thread_model_options(s: &UiState, t: &ThreadMeta, want_model: &str) -> Vec<ModelOption> {
    let working = t.state == ThreadState::Working;
    let mut models = s.picker_models_for(&t.provider, &[t.model.as_str(), want_model]);
    if !t.model.is_empty() && !models.iter().any(|m| m == &t.model) {
        models.insert(0, t.model.clone());
    }
    let labels = loom_engine::model_labels(&t.provider, &models);
    models
        .into_iter()
        .zip(labels)
        .map(|(id, label)| {
            let help = if working {
                format!("{label}: applies after this turn")
            } else {
                format!("Switch to {label}")
            };
            ModelOption { id, label, disabled: false, help }
        })
        .collect()
}

// ---- Shared non-blocking popover dismiss helper ---------------------------------------------------

/// Vertical gap from a composer footer `trigger` up past the active text input & header pill (F08).
fn popover_clear_gap(cx: &Cx<UiState>, trigger: &str, header: &str, composer: &str) -> f32 {
    let Some(trig) = cx.window_layout(trigger) else { return 64.0 };
    let top_y = cx.window_layout(header).or_else(|| cx.window_layout(composer)).map_or(trig[1], |r| r[1]);
    (trig[1] - top_y).max(0.0) + 8.0
}

fn with_popover_dismiss(panel: El, anchor: &'static str, gap: f32, triggers: &'static [&'static str]) -> El {
    with_popover_dismiss_align(panel, anchor, gap, triggers, Align::Start)
}

fn with_popover_dismiss_align(panel: El, anchor: &'static str, gap: f32, triggers: &'static [&'static str], align: Align) -> El {
    panel
        .on_escape(|s: &mut UiState, _| s.open_menu = None)
        .on_any_press(move |_s: &mut UiState, _btn, p, tx| {
            if p.x < 0.0 || p.y < 0.0 || p.x > p.w || p.y > p.h {
                tx.elements_at(p.window_x, p.window_y, move |s: &mut UiState, stack, _| {
                    if !stack.iter().any(|picked| picked.key().is_some_and(|k| triggers.contains(&k))) { s.open_menu = None; }
                });
            }
        })
        .focus_return(anchor)
        .anchored_fit(anchor, Side::Top, align, gap)
        .origin(if align == Align::End { 1.0 } else { 0.0 }, 1.0)
}

// ---- Scoped Model Picker Popover ------------------------------------------------------------------

struct ModelPopoverSpec<'a> {
    anchor: &'static str,
    clear_gap: f32,
    triggers: &'static [&'static str],
    title: &'static str,
    dialog_label: &'static str,
    scope_badge: &'static str,
    footer_note: Option<&'static str>,
    provider: &'a str,
    current_model: &'a str,
    running_model: Option<&'a str>,
    pending_switch: Option<PendingSwitchSpec>,
    options: Vec<ModelOption>,
    on_model: PickFn,
}

fn model_picker_popover(k: &Kit, spec: ModelPopoverSpec<'_>) -> El {
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text(spec.title).font(k.ty.ui_medium).color(k.c.text_base).nowrap())
        .child(scope_badge(k, spec.scope_badge))
        .child(spacer())
        .child(
            theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close model picker")
                .on_press(|s: &mut UiState| s.open_menu = None)
                .build()
                .key("model-deck-close"),
        );

    let grid = render_model_grid(
        k,
        ModelGridSpec {
            prefix: "model-deck",
            a11y_subject: "model",
            provider: spec.provider,
            current_model: spec.current_model,
            running_model: spec.running_model,
            options: spec.options,
            compact: false,
            on_model: spec.on_model,
        },
    );

    let mut foot = row().w_full().pt(8.0).gap(8.0).center_y().border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak);
    if let Some(note) = spec.footer_note {
        foot = foot.child(text(note).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap());
    }
    foot = foot.child(spacer()).child(manage_models_button(k, "model-deck-manage"));

    let mut panel = col()
        .key("model-deck-popover")
        .w(420.0)
        .padding(12.0)
        .gap(10.0)
        .radius(k.radius.lg)
        .fill(k.c.surface_raised)
        .clip_rounded(k.radius.lg)
        .role("dialog")
        .label(spec.dialog_label)
        .child(super::popover_hit_shield())
        .child(head)
        .child(grid);
    if let Some(ps) = &spec.pending_switch {
        panel = panel.child(render_pending_switch(k, ps, "model-deck"));
    }
    panel = panel.child(foot);

    let panel = with_popover_dismiss(panel, spec.anchor, spec.clear_gap, spec.triggers);
    theme::motion::appear(k.elevate(panel, &k.elevation.floating), theme::motion::POPOVER)
}

// ---- Scoped Signal-Bar Effort Picker Popover ------------------------------------------------------

struct EffortPopoverSpec<'a> {
    anchor: &'static str,
    clear_gap: f32,
    triggers: &'static [&'static str],
    dialog_label: &'static str,
    scope_badge: &'static str,
    a11y_subject: &'static str,
    footer_note: Option<&'static str>,
    current_effort: &'a str,
    levels: &'a [String],
    pending_switch: Option<PendingSwitchSpec>,
    on_effort: PickFn,
}

fn effort_picker_popover(k: &Kit, spec: EffortPopoverSpec<'_>) -> El {
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text("Thinking effort").font(k.ty.ui_medium).color(k.c.text_base).nowrap())
        .child(scope_badge(k, spec.scope_badge))
        .child(spacer())
        .child(
            theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close effort picker")
                .on_press(|s: &mut UiState| s.open_menu = None)
                .build()
                .key("effort-deck-close"),
        );

    let strip = render_effort_tiles(k, "effort-deck", spec.a11y_subject, spec.levels, spec.current_effort, &spec.on_effort);
    let no_think = spec.levels.len() == 1 && spec.levels[0] == "off";
    let note = if no_think { Some("This model does not support thinking effort") } else { spec.footer_note };
    let w = if spec.pending_switch.is_some() { 356.0 } else { 320.0 };

    let mut panel = col()
        .key("effort-deck-popover")
        .w(w)
        .padding(12.0)
        .gap(10.0)
        .radius(k.radius.lg)
        .fill(k.c.surface_raised)
        .clip_rounded(k.radius.lg)
        .role("dialog")
        .label(spec.dialog_label)
        .child(super::popover_hit_shield())
        .child(head)
        .child(strip);
    if let Some(ps) = &spec.pending_switch {
        panel = panel.child(render_pending_switch(k, ps, "effort-deck"));
    }
    if let Some(note_text) = note {
        panel = panel.child(text(note_text).font(k.ty.text_xsmall).color(k.c.text_faint).nowrap());
    }
    let panel = with_popover_dismiss(panel, spec.anchor, spec.clear_gap, spec.triggers);
    theme::motion::appear(k.elevate(panel, &k.elevation.floating), theme::motion::POPOVER)
}

fn render_pending_switch(k: &Kit, spec: &PendingSwitchSpec, prefix: &'static str) -> El {
    let (cancel_key, after_key, force_key) = match prefix {
        "effort-deck" => ("effort-deck-cancel-switch", "effort-deck-after-turn", "effort-deck-force-switch"),
        _ => ("model-deck-cancel-switch", "model-deck-after-turn", "model-deck-force-switch"),
    };
    let on_cancel = spec.on_cancel.clone();
    let on_force = spec.on_force.clone();
    let cancel_btn = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help(format!("Keep {}", spec.running_summary))
        .on_press(move |s: &mut UiState| on_cancel(s))
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(cancel_key);
    let after_btn = Button::new("Apply after turn")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .help("Close this picker and let the running turn finish first")
        .on_press(|s: &mut UiState| s.open_menu = None)
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(after_key);
    let force_btn = Button::new(spec.force_label)
        .variant(ButtonVariant::Outline)
        .control_size(ControlSize::Regular)
        .help(spec.force_help.clone())
        .on_press(move |s: &mut UiState| {
            s.open_menu = None;
            on_force(s);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(force_key);
    col()
        .key(format!("{prefix}-pending-switch"))
        .w_full()
        .padding(10.0)
        .gap(6.0)
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_weak)
        .child(
            text(format!("Next turn: {}", spec.next_summary))
                .font(k.ty.text_xsmall_medium)
                .color(k.c.text_base)
                .wrap()
                .w_full(),
        )
        .child(
            text(format!("Running turn stays on {}. Force stop to switch immediately with history intact.", spec.running_summary))
                .font(k.ty.caption())
                .color(k.c.text_muted)
                .wrap()
                .w_full(),
        )
        .child(row().w_full().gap(6.0).flex_wrap().center_y().justify_end().child(cancel_btn).child(after_btn).child(force_btn))
}

// ---- Shared Model Grid & Signal-Bar Effort Primitives ---------------------------------------------

struct ModelGridSpec<'a> {
    prefix: &'static str,
    a11y_subject: &'static str,
    provider: &'a str,
    current_model: &'a str,
    running_model: Option<&'a str>,
    options: Vec<ModelOption>,
    compact: bool,
    on_model: PickFn,
}

/// 2-column family-clustered Model Card Grid.
fn render_model_grid(k: &Kit, mut spec: ModelGridSpec<'_>) -> El {
    let options = std::mem::take(&mut spec.options);
    let groups = group_by_family(spec.provider, options);
    let mut grid = col().w_full().gap(8.0);
    if groups.is_empty() {
        grid = grid.child(text("No models reported by provider yet.").font(k.ty.caption()).color(k.c.text_muted));
    } else {
        grid = grid.role("listbox").label(format!("{} models", spec.a11y_subject));
        for (fam, items) in groups {
            let mut section = col().w_full().gap(5.0);
            section = section.child(text(fam).font(k.ty.text_xsmall_medium).color(k.c.text_faint).nowrap());
            for pair in items.chunks(2) {
                let mut r = row().w_full().gap(6.0);
                for item in pair {
                    r = r.child(model_tile(k, &spec, item));
                }
                if pair.len() == 1 {
                    r = r.child(el().grow(1.0).min_w(0.0));
                }
                section = section.child(r);
            }
            grid = grid.child(section);
        }
    }
    let max_grid_h = if spec.compact { 220.0 } else { 280.0 };
    k.scroll_bar(
        col()
            .w_full()
            .max_h(max_grid_h)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(theme::SCROLL_FADE)
            .child(grid),
    )
}

fn model_tile(k: &Kit, spec: &ModelGridSpec<'_>, item: &ModelOption) -> El {
    let selected = item.id == spec.current_model;
    let running_alt = spec.running_model.is_some_and(|rm| rm == item.id && rm != spec.current_model);
    let (tier_tag, depth) = model_tier(&item.id);
    let tag = if running_alt { Some("Running") } else { tier_tag };
    let fill = if selected { k.c.text_accent.alpha(if k.dark { 0.14 } else { 0.09 }) } else { k.c.layer_01 };
    let border = if selected { k.c.text_accent.alpha(if k.dark { 0.75 } else { 0.65 }) } else { k.c.border_weak };

    let mut top = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            trunc::end(
                text(item.label.clone()).font(k.ty.text_xsmall_medium).color(k.c.text_base).nowrap(),
                item.label.clone(),
            )
            .grow(1.0)
            .shrink()
            .min_w(0.0),
        );
    if let Some(t) = tag {
        let tag_font = rune::TextStyle { size: 10.5, line_height: 14.0, ..theme::mono(k.ty.text_xsmall) };
        let tag_ink = if selected { k.c.text_accent } else if running_alt { k.c.text_muted } else { k.c.text_faint };
        top = top.child(text(t).font(tag_font).color(tag_ink).nowrap());
    }

    let help = if running_alt { format!("{} · currently running this turn", item.help) } else { item.help.clone() };
    let mut tile = col()
        .key(format!("{}-item:{}", spec.prefix, item.id)).grow(1.0).min_w(0.0).px(9.0).py(if spec.compact { 6.0 } else { 7.0 }).gap(5.0)
        .radius(k.radius.md).fill(fill).border(1.0, border)
        .role("option").checked(selected).label(format!("Select {} {}", spec.a11y_subject, item.label)).help(help)
        .child(top);

    if !spec.compact {
        let bar_fill = if selected { k.c.text_accent } else { k.c.text_faint.alpha(0.45) };
        let meter = row()
            .w_full()
            .h(3.0)
            .radius(1.5)
            .fill(k.c.layer_03)
            .clip_rounded(1.5)
            .a11y_hidden()
            .child(el().h_full().grow(depth).fill(bar_fill))
            .child(el().h_full().grow((1.0 - depth).max(0.01)));
        tile = tile.child(meter);
    }

    if item.disabled {
        return tile.disabled(true).opacity(0.42);
    }
    let cb = spec.on_model.clone();
    let id = item.id.clone();
    k.interactive(tile.focusable(true))
        .on_press(move |s: &mut UiState| cb(s, id.clone()))
        .press_scale(theme::motion::PRESS_SCALE)
}

fn render_effort_tiles(
    k: &Kit,
    prefix: &'static str,
    a11y_subject: &'static str,
    levels: &[String],
    current_effort: &str,
    on_effort: &PickFn,
) -> El {
    let steps = effort_steps(levels, current_effort);
    let mut strip = row().w_full().gap(4.0);
    if !steps.is_empty() {
        strip = strip.role("listbox").label(format!("{} thinking effort", a11y_subject));
    }
    for st in steps {
        let fill = if st.selected { k.c.text_accent.alpha(if k.dark { 0.14 } else { 0.09 }) } else { k.c.layer_01 };
        let border = if st.selected { k.c.text_accent.alpha(if k.dark { 0.75 } else { 0.65 }) } else { k.c.border_weak };
        let text_ink = if st.selected { k.c.text_accent } else { k.c.text_muted };
        let help = if st.supported {
            format!("Set {} thinking effort to {}", a11y_subject, st.spoken)
        } else {
            format!("{} effort is not supported by this model", st.spoken)
        };
        let step_el = col()
            .key(format!("{prefix}-effort:{}", st.id))
            .grow(1.0)
            .min_w(0.0)
            .py(6.0)
            .px(3.0)
            .gap(4.0)
            .center()
            .radius(k.radius.md)
            .fill(fill)
            .border(1.0, border)
            .role("option")
            .checked(st.selected)
            .label(format!("Set {} effort to {}", a11y_subject, st.spoken))
            .help(help)
            .child(signal_bars(k, st.bars, !st.selected))
            .child(text(st.short).font(k.ty.text_xsmall_medium).color(text_ink).nowrap());
        let step_el = if st.supported {
            let cb = on_effort.clone();
            let id = st.id.clone();
            k.interactive(step_el.focusable(true))
                .on_press(move |s: &mut UiState| cb(s, id.clone()))
                .press_scale(theme::motion::PRESS_SCALE)
        } else {
            step_el.disabled(true).opacity(0.35)
        };
        strip = strip.child(step_el);
    }
    strip
}

/// Signal-Bar Effort strip with top separator and heading (used inside the combined Advisor deck).
fn render_effort_section(
    k: &Kit,
    prefix: &'static str,
    a11y_subject: &'static str,
    levels: &[String],
    current_effort: &str,
    on_effort: &PickFn,
) -> El {
    let no_think = levels.len() == 1 && levels[0] == "off";
    let right_note = if no_think { "Does not think".to_owned() } else { effort_spoken(current_effort) };
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text("Thinking effort").font(k.ty.text_xsmall_medium).color(k.c.text_faint).nowrap())
        .child(spacer())
        .child(text(right_note).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted).nowrap());

    col()
        .w_full()
        .pt(10.0)
        .gap(6.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(head)
        .child(render_effort_tiles(k, prefix, a11y_subject, levels, current_effort, on_effort))
}

// ---- Advisor Popover ------------------------------------------------------------------------------

fn advisor_popover_deck(s: &UiState, k: &Kit, slug: &str, adv: &AgentChoice) -> El {
    let options = project_model_options(s, &adv.provider, &adv.model);
    let levels = super::settings::effort_options_for(s, &adv.provider, &adv.model);
    let (slug_m, prov_m, cur_eff_m) = (slug.to_owned(), adv.provider.clone(), adv.effort.clone());
    let on_model: PickFn = Rc::new(move |s: &mut UiState, next_model: String| {
        let next_effort = super::settings::fit_effort(&super::settings::effort_options_for(s, &prov_m, &next_model), &cur_eff_m);
        s.send(Command::UpdateProject { slug: slug_m.clone(), edit: ProjectEdit::Advisor(AgentChoice { provider: prov_m.clone(), model: next_model, effort: next_effort }) });
    });
    let (slug_e, prov_e, cur_model_e) = (slug.to_owned(), adv.provider.clone(), adv.model.clone());
    let on_effort: PickFn = Rc::new(move |s: &mut UiState, next_effort: String| {
        s.send(Command::UpdateProject { slug: slug_e.clone(), edit: ProjectEdit::Advisor(AgentChoice { provider: prov_e.clone(), model: cur_model_e.clone(), effort: next_effort }) });
    });
    let model_grid = render_model_grid(
        k,
        ModelGridSpec { prefix: "advisor-deck", a11y_subject: "Advisor", provider: &adv.provider, current_model: &adv.model, running_model: None, options, compact: true, on_model },
    );
    let effort_section = render_effort_section(k, "advisor-deck", "Advisor", &levels, &adv.effort, &on_effort);
    col().w_full().gap(10.0).child(model_grid).child(effort_section)
}

fn advisor_popover_foot(k: &Kit, p: &Project, thread: Option<&ThreadMeta>, rec: Option<&loom_core::advisor::AdvisorRecord>) -> El {
    match thread {
        Some(t) => {
            let elig = run_advisor_eligibility(t, rec, p.status);
            let (sl, th) = (p.slug.clone(), t.id.clone());
            let run_btn = Button::new(elig.label)
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .disabled(!elig.can_run)
                .help(elig.help)
                .on_press(move |s: &mut UiState| {
                    s.open_menu = None;
                    s.send(Command::RunAdvisor { slug: sl.clone(), tid: th.clone() });
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("advisor-popover-run");
            row()
                .w_full()
                .pt(10.0)
                .gap(8.0)
                .center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
                .child(text("Unanchored diff + safeguards check").font(k.ty.text_xsmall).color(k.c.text_faint).grow(1.0).shrink().min_w(0.0))
                .child(run_btn)
        }
        None => {
            let open_settings = Button::new("Advisor settings")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .help("Open Project Settings › Workflow · ⌘;")
                .on_press(|s: &mut UiState| {
                    s.open_menu = None;
                    s.open_project_settings();
                    s.settings_tab = SettingsTab::Workflow;
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .label("Open Advisor settings")
                .key("advisor-popover-settings");
            row()
                .w_full()
                .pt(10.0)
                .gap(8.0)
                .center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
                .child(text("Applies to all code threads in this project").font(k.ty.text_xsmall).color(k.c.text_faint).grow(1.0).shrink().min_w(0.0))
                .child(open_settings)
        }
    }
}

fn advisor_policy_and_explain(k: &Kit, slug: &str, policy: AdvisorReview, explain_text: String, warn_explain: bool) -> (El, El) {
    let policy_labels: Vec<&str> = AdvisorReview::ALL.iter().map(|v| v.label()).collect();
    let policy_selected = AdvisorReview::ALL.iter().position(|v| *v == policy).unwrap_or(0);
    let slug_p = slug.to_owned();
    let seg_k = theme::segmented_kit(k);
    let policy_seg = SegmentedControl::new(&policy_labels, Some(policy_selected))
        .label("Pre-land review policy")
        .fit()
        .scrolls(false)
        .on_pick(move |s: &mut UiState, idx, _| {
            if let Some(&mode) = AdvisorReview::ALL.get(idx) {
                s.send(Command::UpdateProject { slug: slug_p.clone(), edit: ProjectEdit::AdvisorReview(mode) });
            }
        })
        .build(&seg_k)
        .key("advisor-popover-policy");
    let explain = row()
        .key("advisor-popover-explain")
        .w_full()
        .px(10.0)
        .py(8.0)
        .radius(k.radius.md)
        .fill(if warn_explain { k.c.warning.icon.alpha(if k.dark { 0.13 } else { 0.10 }) } else { k.c.layer_01 })
        .border(1.0, if warn_explain { k.c.warning.icon.alpha(if k.dark { 0.34 } else { 0.28 }) } else { k.c.border_weak })
        .child(text(explain_text).font(k.ty.caption()).color(if warn_explain { k.c.text_base } else { k.c.text_muted }).wrap().w_full());
    (row().w_full().child(policy_seg), explain)
}

fn advisor_popover(s: &UiState, k: &Kit, p: &Project, thread: Option<&ThreadMeta>, anchor: &'static str, clear_gap: f32, triggers: &'static [&'static str]) -> El {
    let eff = s.effective(p);
    let policy = eff.advisor_review;
    let adv = &eff.advisor;
    let adv_name = loom_engine::model_display(&adv.provider, &adv.model);
    let adv_effort_spoken = effort_spoken(&adv.effort);
    let rec = thread.and_then(|t| s.advisor(&t.id));
    let running = match thread {
        Some(_) => rec.is_some_and(|a| a.status == ReviewStatus::Running),
        None => s.view().is_some_and(|v| v.advisors.values().any(|a| a.status == ReviewStatus::Running)),
    };
    let state = advisor_chip_state(policy, &adv.model, thread.filter(|t| t.repo().is_some()).map(|t| t.model.as_str()), running);
    let head = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(rune::icon(&rune_kit::glyphs::EYE, 14.0).color(k.c.text_muted).a11y_hidden())
        .child(text("Pre-land Advisor").font(k.ty.ui_medium).color(k.c.text_base).nowrap())
        .child(scope_badge(k, "Project-wide"))
        .child(spacer())
        .child(theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close advisor settings").on_press(|s: &mut UiState| s.open_menu = None).build().key("advisor-popover-close"));
    let (explain_text, warn_explain) = advisor_explanation(state, policy, &adv_name, &adv_effort_spoken, thread);
    let (policy_seg, explain) = advisor_policy_and_explain(k, &p.slug, policy, explain_text, warn_explain);
    let panel = with_popover_dismiss(
        col()
            .key("advisor-popover")
            .w(420.0)
            .padding(12.0)
            .gap(10.0)
            .radius(k.radius.lg)
            .fill(k.c.surface_raised)
            .clip_rounded(k.radius.lg)
            .role("dialog")
            .label("Pre-land Advisor settings")
            .child(super::popover_hit_shield())
            .child(head)
            .child(policy_seg)
            .child(explain)
            .child(advisor_popover_deck(s, k, &p.slug, adv))
            .child(advisor_popover_foot(k, p, thread, rec)),
        anchor,
        clear_gap,
        triggers,
    );
    theme::motion::appear(k.elevate(panel, &k.elevation.floating), theme::motion::POPOVER)
}

fn advisor_explanation(
    state: AdvisorChipState,
    policy: AdvisorReview,
    adv_name: &str,
    adv_effort: &str,
    thread: Option<&ThreadMeta>,
) -> (String, bool) {
    match state {
        AdvisorChipState::Running => (
            format!("Reviewing diff now with {adv_name} ({adv_effort}). Findings that touch a safeguard or irreversible risk escalate automatically."),
            false,
        ),
        AdvisorChipState::Off => (
            "Automatic pre-land review is off. Run a second opinion on demand from here or from Review.".to_owned(),
            false,
        ),
        AdvisorChipState::SameModel => {
            let tm = thread
                .map(|t| loom_engine::model_display(&t.provider, &t.model))
                .unwrap_or_else(|| adv_name.to_owned());
            (
                format!("Skipped on this thread: both this thread and Advisor use {tm}. Switch policy to Always or pick another Advisor model."),
                false,
            )
        }
        AdvisorChipState::Always => (
            format!("Runs automatically after every finished code thread with commits using {adv_name}, even on the same model."),
            false,
        ),
        AdvisorChipState::Auto => match (policy, thread) {
            (_, Some(t)) if t.repo().is_none() => (
                "Applies to code threads with commits. Research threads do not run pre-land reviews.".to_owned(),
                false,
            ),
            (_, Some(t)) => {
                let tm = loom_engine::model_display(&t.provider, &t.model);
                (format!("Will auto-review when this thread finishes: worker uses {tm} and Advisor uses {adv_name}."), false)
            }
            _ => ("Runs automatically after finished code threads whenever the Advisor uses a different model than the worker.".to_owned(), false),
        },
    }
}

// ---- Auto-pilot Popover (Option A) ----------------------------------------------------------------

fn autopilot_controls_blocks(k: &Kit, slug: &str, threshold: AutopilotAdvisorThreshold) -> El {
    let seg_k = theme::segmented_kit(k);
    let thresh_labels: Vec<&str> = AutopilotAdvisorThreshold::ALL.iter().map(|v| v.label()).collect();
    let thresh_sel = AutopilotAdvisorThreshold::ALL.iter().position(|v| *v == threshold).unwrap_or(1);
    let slug_th = slug.to_owned();
    let thresh_seg = SegmentedControl::new(&thresh_labels, Some(thresh_sel))
        .label("Advisor notes to act on")
        .fit()
        .scrolls(false)
        .on_pick(move |s: &mut UiState, idx, _| {
            if let Some(&next) = AutopilotAdvisorThreshold::ALL.get(idx) {
                s.send(Command::UpdateProject { slug: slug_th.clone(), edit: ProjectEdit::AutopilotAdvisorThreshold(next) });
            }
        })
        .build(&seg_k)
        .key("autopilot-popover-threshold");
    col()
        .w_full()
        .gap(6.0)
        .child(text("Advisor notes to act on").font(k.ty.text_xsmall_medium).color(k.c.text_base))
        .child(row().w_full().child(thresh_seg))
        .child(text(threshold.description()).key("autopilot-popover-threshold-desc").font(k.ty.caption()).color(k.c.text_muted).wrap().w_full())
}

fn autopilot_footer_blocks(k: &Kit, slug: &str, enabled: bool, threads: &[ThreadMeta]) -> (El, El) {
    let (mut shepherding, mut opted_out, mut any_thread_on, mut any_active_stage) = (0usize, 0usize, false, false);
    for t in threads {
        if t.git.landed || matches!(t.state.kind(), StateKind::Resolved | StateKind::Landing) { continue; }
        if t.autopilot_state.stage.is_active() { any_active_stage = true; any_thread_on = true; } else if t.autopilot == Some(true) { any_thread_on = true; }
        if autopilot_shepherding(enabled, t) { shepherding += 1; }
        else if enabled && (t.autopilot == Some(false) || t.autopilot_state.paused_by_user) { opted_out += 1; }
    }
    let summary_text = if !enabled && !any_thread_on { "Auto-pilot is off · manual mode".to_owned() } else { format!("{} active · {} opted out", loom_core::words::plural(shepherding, "thread"), loom_core::words::number(opted_out)) };
    let can_pause = enabled || any_thread_on;
    let (pause_label, pause_help) = match (can_pause, shepherding > 0 || any_active_stage) {
        (false, _) => ("Pause all", "Auto-pilot is already off"),
        (true, false) => ("Turn off", "Turn off Auto-pilot for this project (0 threads currently active)"),
        (true, true) => ("Pause all", "Turn off Auto-pilot for this project and pause all active Auto-pilot threads"),
    };
    let slug_p = slug.to_owned();
    let pause_btn = Button::new(pause_label).variant(ButtonVariant::Outline).control_size(ControlSize::Regular).disabled(!can_pause).help(pause_help)
        .on_press(move |s: &mut UiState| { s.open_menu = None; s.send(Command::PauseAllAutopilot { slug: slug_p.clone() }); })
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("autopilot-popover-pause-all");
    let action_row = row().w_full().pt(8.0).gap(8.0).center_y().border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(text(summary_text).key("autopilot-popover-summary").font(k.ty.text_xsmall).color(k.c.text_muted).grow(1.0).shrink().min_w(0.0)).child(pause_btn);
    let boundary = row().key("autopilot-popover-boundary").w_full().px(10.0).py(7.0).gap(7.0).items_start().radius(k.radius.md).fill(k.c.layer_01).border(1.0, k.c.border_weak)
        .child(rune::icon(&theme::CHECK, 12.0).color(k.c.success.icon).mt(2.0).a11y_hidden())
        .child(text("Hard boundary: never merges. Stops at Sign & Merge and escalates Needs you safeguards.").font(k.ty.text_xsmall).color(k.c.text_muted).wrap().grow(1.0).shrink().min_w(0.0));
    (action_row, boundary)
}

fn autopilot_popover(s: &UiState, k: &Kit, p: &Project, anchor: &'static str, clear_gap: f32, triggers: &'static [&'static str]) -> El {
    let eff = s.effective(p);
    let (enabled, threads, slug_t) = (eff.autopilot, s.view().map_or(&[][..], |v| v.threads.as_slice()), p.slug.clone());
    let head = row().w_full().gap(6.0).center_y()
        .child(text("Auto-pilot").font(k.ty.ui_medium).color(k.c.text_base).nowrap())
        .child(scope_badge(k, "Project-wide")).child(spacer())
        .child(theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close Auto-pilot settings").on_press(|s: &mut UiState| s.open_menu = None).build().key("autopilot-popover-close"));
    let toggle = Switch::new(enabled).label("Enable Auto-pilot for this project").hide_label()
        .on_toggle(move |s: &mut UiState| s.send(Command::UpdateProject { slug: slug_t.clone(), edit: ProjectEdit::Autopilot(!enabled) }))
        .build(k).key("autopilot-popover-toggle");
    let enable_row = row().w_full().gap(10.0).center_y()
        .child(col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(text("Enable for this project").font(k.ty.text_xsmall_medium).color(k.c.text_base)).child(trunc::end(text(p.name.clone()).font(k.ty.caption()).color(k.c.text_muted), p.name.clone()).shrink().min_w(0.0)))
        .child(toggle);
    let thresh_block = autopilot_controls_blocks(k, &p.slug, eff.autopilot_advisor_threshold);
    let (action_row, boundary) = autopilot_footer_blocks(k, &p.slug, enabled, threads);
    let adv_summary = super::settings::autopilot_advanced_summary(clamp_max_loops(eff.autopilot_max_loops), eff.autopilot_rebase_policy, eff.autopilot_fix_verification);
    let has_adv_override = p.overrides(Overridable::AutopilotMaxLoops) || p.overrides(Overridable::AutopilotRebasePolicy) || p.overrides(Overridable::AutopilotFixVerification);
    let adv_row = row().w_full().gap(8.0).center_y().child(text(adv_summary).font(k.ty.caption()).color(k.c.text_faint).grow(1.0).shrink().min_w(0.0))
        .child(Button::new("Advanced settings…").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).help(if has_adv_override { "Configure this project's retry loops, rebase timing, and verification auto-fix in Project Settings" } else { "Configure retry loops, rebase timing, and verification auto-fix in Loom Settings" })
            .on_press(move |s: &mut UiState, tx: &mut Tx| { s.open_menu = None; s.disclosures.autopilot_settings = crate::state::Disclosure::Open; if has_adv_override { s.open_project_settings(); s.set_settings_tab(SettingsTab::Workflow); tx.scroll_key_to(super::settings::AUTOPILOT_KEY, 0.0); } else { s.open_model_settings(); tx.scroll_key_to(super::loom_settings::AUTOPILOT_KEY, 0.0); } })
            .build(k).press_scale(theme::motion::PRESS_SCALE).key("autopilot-popover-advanced"));
    let body = col().key("autopilot-popover").w(368.0).padding(12.0).gap(8.0)
        .radius(k.radius.lg).fill(k.c.surface_raised).clip_rounded(k.radius.lg)
        .role("dialog").label("Auto-pilot settings")
        .child(super::popover_hit_shield()).child(head).child(enable_row).child(thresh_block).child(adv_row).child(action_row).child(boundary);
    let panel = with_popover_dismiss_align(body, anchor, clear_gap, triggers, Align::End);
    theme::motion::appear(k.elevate(panel, &k.elevation.floating), theme::motion::POPOVER)
}

// ---- Coordinator Project Usage & Per-Thread Share Popover ----------------------------------------

const TOP_USAGE_THREADS: usize = 5;

/// One thread's token share inside the Coordinator usage popover.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadUsageShare { pub id: String, pub title: String, pub exists: bool, pub tokens: u64, pub turns: u32, pub share_pct: f32 }

/// Project-wide token totals and ranked thread token breakdown for the Coordinator usage popover.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectUsageBreakdown {
    pub totals: loom_core::usage::Totals, pub cache_hit_pct: Option<f32>,
    pub coordinator_tokens: u64, pub coordinator_pct: f32,
    pub top_threads: Vec<ThreadUsageShare>, pub total_thread_count: usize,
    pub other_thread_count: usize, pub other_tokens: u64, pub other_pct: f32,
}

/// Aggregate project usage rows into totals + ranked thread token share (`None` when 0 turns).
pub fn project_usage_breakdown(rows: &[loom_core::model::UsageRow], threads: &[ThreadMeta]) -> Option<ProjectUsageBreakdown> {
    let (by_scope, totals) = loom_core::usage::summarize(rows);
    if totals.turns == 0 { return None; }
    let total_tokens = totals.tokens();
    let pct_of = |n: u64| if total_tokens > 0 { (n as f64 / total_tokens as f64 * 100.0) as f32 } else { 0.0 };
    let denom = totals.input.saturating_add(totals.cache_read).saturating_add(totals.cache_write);
    let cache_hit_pct = (denom > 0).then(|| (totals.cache_read as f64 / denom as f64 * 100.0) as f32);
    let coordinator_tokens = by_scope.get("coordinator").map_or(0, loom_core::usage::Totals::tokens);
    let mut ranked: Vec<ThreadUsageShare> = by_scope.into_iter().filter(|(k, t)| k != "coordinator" && k != "advisor" && t.turns > 0).map(|(id, t)| {
        let tokens = t.tokens();
        let found = threads.iter().find(|tm| tm.id == id);
        ThreadUsageShare { title: found.map_or_else(|| id.clone(), |tm| tm.title.clone()), id, exists: found.is_some(), tokens, turns: t.turns, share_pct: pct_of(tokens) }
    }).collect();
    ranked.sort_by(|a, b| b.tokens.cmp(&a.tokens).then(b.turns.cmp(&a.turns)).then(a.id.cmp(&b.id)));
    let total_thread_count = ranked.len();
    let rest = if ranked.len() > TOP_USAGE_THREADS { ranked.split_off(TOP_USAGE_THREADS) } else { Vec::new() };
    let other_tokens: u64 = rest.iter().map(|r| r.tokens).sum();
    Some(ProjectUsageBreakdown { totals, cache_hit_pct, coordinator_tokens, coordinator_pct: pct_of(coordinator_tokens), top_threads: ranked, total_thread_count, other_thread_count: rest.len(), other_tokens, other_pct: pct_of(other_tokens) })
}

fn usage_cost_label(totals: &loom_core::usage::Totals) -> String {
    match (totals.coverage(), totals.cost_usd) {
        (loom_core::usage::Coverage::Priced, Some(c)) => super::settings::format_usd(c, 2),
        (loom_core::usage::Coverage::Partial, Some(c)) => format!("{}+", super::settings::format_usd(c, 2)),
        _ => "Unpriced".to_owned(),
    }
}

fn coord_usage_chip(k: &Kit, usage: &ProjectUsageBreakdown, open: bool, layout: ContextChipLayout) -> El {
    let tok_label = theme::tokens(usage.totals.tokens());
    let help = format!("Project usage: {tok_label} tokens · {} · {}. Click for per-thread breakdown.", loom_core::words::plural(usage.totals.turns as usize, "turn"), usage_cost_label(&usage.totals));
    let children = if layout == ContextChipLayout::Compact { vec![rune::icon(&theme::USAGE_BARS, 12.0).color(k.c.text_muted).a11y_hidden()] } else { vec![theme::tech(k, tok_label.clone()).color(k.c.text_muted).nowrap()] };
    trigger_button(k, TriggerSpec { key: "composer-usage", menu_key: COORD_USAGE_MENU, label: format!("Project usage: {tok_label} tokens"), help, interaction: TriggerInteraction::of_open(open), shrink: false, tone: TriggerTone::Plain }, children)
}

fn usage_share_bar(k: &Kit, share_pct: f32, tokens: u64, muted: bool) -> El {
    let fill_w = (312.0 * (share_pct / 100.0)).clamp(if tokens > 0 { 2.0 } else { 0.0 }, 312.0);
    let alpha = if k.dark { if muted { 0.28 } else { 0.45 } } else if muted { 0.22 } else { 0.38 };
    row().w_full().h(3.0).radius(1.5).fill(k.c.layer_03).clip_rounded(1.5).a11y_hidden().child(el().w(fill_w).h(3.0).radius(1.5).fill(k.c.text_muted.alpha(alpha)))
}

fn coord_usage_popover(k: &Kit, usage: &ProjectUsageBreakdown, anchor: &'static str, clear_gap: f32, triggers: &'static [&'static str]) -> El {
    let head = row().w_full().gap(6.0).center_y()
        .child(text("Usage").font(k.ty.ui_medium).color(k.c.text_base).nowrap()).child(scope_badge(k, "This project")).child(spacer())
        .child(theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close project usage").row().on_press(|s: &mut UiState| s.open_menu = None).build().key("coord-usage-close"));
    let mut totals_block = col().w_full().gap(4.0).child(ctx_metric_row(k, "Total tokens", theme::tokens(usage.totals.tokens()), k.c.text_base));
    if let Some(hit) = usage.cache_hit_pct { totals_block = totals_block.child(ctx_metric_row(k, "Cache hit", format!("{}%", hit.round() as u32), k.c.text_muted)); }
    totals_block = totals_block.child(ctx_metric_row(k, "Turns · Cost", format!("{} · {}", loom_core::words::plural(usage.totals.turns as usize, "turn"), usage_cost_label(&usage.totals)), k.c.text_muted));
    let mut rank_head = row().w_full().gap(8.0).center_y().child(text("Threads using the most").font(k.ty.text_xsmall_medium).color(k.c.text_muted).grow(1.0).shrink().min_w(0.0));
    if usage.other_thread_count > 0 { rank_head = rank_head.child(theme::tech(k, format!("Top {} of {}", usage.top_threads.len(), usage.total_thread_count)).nowrap()); }
    let threads_body = if usage.top_threads.is_empty() {
        col().w_full().child(text("No thread usage yet.").font(k.ty.caption()).color(k.c.text_faint))
    } else {
        let mut list = col().key("coord-usage-threads").w_full().gap(4.0).role("list").label("Threads using the most");
        for item in &usage.top_threads {
            let (tok, pct) = (theme::tokens(item.tokens), item.share_pct.round() as u32);
            let top = row().w_full().gap(8.0).center_y()
                .child(trunc::end(text(item.title.clone()).font(k.ty.text_xsmall).color(k.c.text_base), item.title.clone()).grow(1.0).shrink().min_w(0.0))
                .child(theme::tech(k, tok.clone()).color(k.c.text_muted).nowrap())
                .child(row().w(32.0).justify_end().child(theme::tech(k, format!("{pct}%")).nowrap()));
            let inner = col().w_full().py(3.0).gap(3.0).radius(6.0).child(top).child(usage_share_bar(k, item.share_pct, item.tokens, false));
            let row_el = if item.exists {
                let tid = item.id.clone();
                k.interactive(inner.key(format!("coord-usage-thread:{}", item.id)).role("button").label(format!("Open {}: {tok} ({pct}%)", item.title))
                    .help(format!("{} ({}) · {} · Click to open thread", item.title, item.id, loom_core::words::plural(item.turns as usize, "turn"))).focusable(true))
                    .on_press(move |s: &mut UiState| { s.open_menu = None; s.open_thread(&tid); })
            } else { inner.key(format!("coord-usage-thread:{}", item.id)).role("listitem") };
            list = list.child(row_el);
        }
        if usage.other_thread_count > 0 {
            let (label, pct) = (format!("{} other {}", usage.other_thread_count, if usage.other_thread_count == 1 { "thread" } else { "threads" }), usage.other_pct.round() as u32);
            let other_top = row().w_full().gap(8.0).center_y().child(text(label).font(k.ty.text_xsmall).color(k.c.text_muted).grow(1.0).shrink().min_w(0.0))
                .child(theme::tech(k, theme::tokens(usage.other_tokens)).color(k.c.text_muted).nowrap()).child(row().w(32.0).justify_end().child(theme::tech(k, format!("{pct}%")).nowrap()));
            list = list.child(col().key("coord-usage-other").w_full().py(3.0).gap(3.0).role("listitem").child(other_top).child(usage_share_bar(k, usage.other_pct, usage.other_tokens, true)));
        }
        list
    };
    let threads_block = col().w_full().pt(8.0).gap(6.0).border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).child(rank_head).child(threads_body);
    let mut footer = row().w_full().pt(8.0).gap(8.0).center_y().border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak);
    footer = if usage.coordinator_tokens > 0 {
        footer.child(theme::tech(k, format!("Coordinator {} ({}%)", theme::tokens(usage.coordinator_tokens), usage.coordinator_pct.round() as u32)).grow(1.0).shrink().min_w(0.0).nowrap())
    } else { footer.child(spacer()) };
    footer = footer.child(Button::new("Usage in Settings…").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).help("Open Project Settings › Manage for cost per landed thread")
        .on_press(|s: &mut UiState, tx: &mut Tx| { s.open_menu = None; s.open_project_settings(); s.set_settings_tab(SettingsTab::Manage); tx.scroll_key_to("settings-usage", 0.0); })
        .build(k).press_scale(theme::motion::PRESS_SCALE).key("coord-usage-settings"));
    let content = col().key("coord-usage-popover").w(336.0).padding(12.0).gap(10.0).radius(k.radius.lg).fill(k.c.surface_raised).clip_rounded(k.radius.lg)
        .role("dialog").label("Project usage").child(super::popover_hit_shield()).child(head).child(totals_block).child(threads_block).child(footer);
    theme::motion::appear(k.elevate(with_popover_dismiss_align(content, anchor, clear_gap, triggers, Align::End), &k.elevation.floating), theme::motion::POPOVER)
}

// ---- Thread Context Fill & Cache Popover ---------------------------------------------------------

fn context_fill_tone(fill_pct: Option<f32>, k: &Kit) -> (TriggerTone, Color) {
    match fill_pct {
        Some(pct) if pct >= 90.0 => (TriggerTone::Danger, k.c.danger.icon),
        Some(pct) if pct >= 75.0 => (TriggerTone::Warning, k.c.warning.icon),
        _ => (TriggerTone::Plain, k.c.text_muted),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContextChipLayout {
    Full,
    Compact,
}

fn context_compact_label(summary: &loom_core::usage::ThreadContextSummary) -> String {
    match (summary.latest_fill_pct, summary.latest_cache_hit_pct) {
        (Some(fill), _) => format!("{}%", fill.round() as u32),
        (None, Some(cache)) => format!("{}%", cache.round() as u32),
        (None, None) => theme::tokens(summary.totals.tokens()),
    }
}

fn thread_context_chip(k: &Kit, summary: &loom_core::usage::ThreadContextSummary, open: bool, layout: ContextChipLayout) -> El {
    let (tone, ink) = context_fill_tone(summary.latest_fill_pct, k);
    let full_label = match (summary.latest_fill_pct, summary.latest_cache_hit_pct) {
        (Some(fill), Some(cache)) => format!("{}% · {}% cache", fill.round() as u32, cache.round() as u32),
        (Some(fill), None) => format!("{}% ctx", fill.round() as u32),
        (None, Some(cache)) => format!("{}% cache", cache.round() as u32),
        (None, None) => format!("{} tok", theme::tokens(summary.totals.tokens())),
    };
    let label = if layout == ContextChipLayout::Compact {
        context_compact_label(summary)
    } else if let Some(fill) = summary.latest_fill_pct.filter(|&f| f < 60.0) {
        format!("{}% ctx", fill.round() as u32)
    } else {
        full_label.clone()
    };
    let help = match (summary.latest_context_tokens, summary.context_window, summary.latest_fill_pct) {
        (Some(used), Some(win), Some(fill)) => format!(
            "Context fill: {} / {} ({}%) · {full_label}. Click for cache and token breakdown.",
            theme::tokens(used),
            theme::tokens(win),
            fill.round() as u32
        ),
        _ => format!("Thread context: {full_label}"),
    };
    trigger_button(
        k,
        TriggerSpec {
            key: "thread-context",
            menu_key: THREAD_CONTEXT_MENU,
            label: format!("Thread context: {full_label}"),
            help,
            interaction: if open { TriggerInteraction::Open } else { TriggerInteraction::Closed },
            shrink: false,
            tone,
        },
        vec![text(label).font(theme::mono(k.ty.text_xsmall)).color(ink).nowrap()],
    )
}

fn ctx_metric_row(k: &Kit, label: &'static str, value: String, value_ink: Color) -> El {
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text(label).font(k.ty.text_xsmall).color(k.c.text_muted).grow(1.0).shrink().min_w(0.0))
        .child(text(value).font(theme::mono(k.ty.text_xsmall)).color(value_ink).nowrap())
}

fn thread_context_actions(s: &UiState, k: &Kit, p: &Project, t: &ThreadMeta, high_fill: bool) -> Vec<El> {
    let snaps_on = loom_core::coordinator::prompt::prompt_snapshots_enabled(p) || s.view().and_then(|v| v.prompt_snapshots.get(&t.id)).is_some();
    let mut actions = Vec::new();
    if high_fill && t.provider == "pi" {
        let block = s.handoff_block(t);
        let disabled = block.is_some() || t.state.kind() == StateKind::Resolved;
        let help = block.unwrap_or_else(|| "Continue in a fresh pi session with a handoff packet".to_owned());
        let (sl, th) = (p.slug.clone(), t.id.clone());
        actions.push(
            Button::new("Start fresh")
                .variant(ButtonVariant::Outline)
                .control_size(ControlSize::Regular)
                .disabled(disabled)
                .help(help)
                .on_press(move |s: &mut UiState| {
                    s.open_menu = None;
                    s.send(Command::Handoff { slug: sl.clone(), tid: th.clone(), to: Some("pi".to_owned()) });
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("thread-context-start-fresh"),
        );
    }
    if snaps_on {
        let has_snap = s.view().and_then(|v| v.prompt_snapshots.get(&t.id)).is_some();
        let th = t.id.clone();
        let help = if has_snap { "Inspect the latest saved request-boundary prompt snapshot (read-only)" } else { "No prompt snapshot captured for this thread yet" };
        actions.push(
            Button::new("View last prompt")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .disabled(!has_snap)
                .help(help)
                .on_press(move |s: &mut UiState| {
                    s.open_menu = None;
                    s.prompt_snapshot_sheet = Some(th.clone());
                })
                .build(k)
                .press_scale(theme::motion::PRESS_SCALE)
                .key("thread-context-view-prompt"),
        );
    }
    actions
}

/// Friendly display name for a usage-ledger model id, turning bare slugs like `"gemini-4-argon"`
/// into `"Gemini 4 Argon"` even when the usage row omits the provider prefix (F26).
fn friendly_model_name(provider: &str, raw: &str, thread: &ThreadMeta) -> String {
    let raw = raw.trim();
    if raw.is_empty() { return loom_engine::model_display(&thread.provider, &thread.model); }
    if raw.contains('/') { return loom_engine::model_display(provider, raw); }
    if let Some(full) = thread.model_trail().iter().find(|m| m.rsplit_once('/').is_some_and(|(_, tail)| tail.eq_ignore_ascii_case(raw))) {
        return loom_engine::model_display(&thread.provider, full);
    }
    if raw.contains('-') { return loom_engine::model_display(provider, &format!("_/{raw}")); }
    loom_engine::model_display(provider, raw)
}

#[expect(clippy::too_many_arguments, reason = "context popover needs state, kit, project, thread, summary, anchor, gap, and sibling triggers")]
fn thread_context_popover(s: &UiState, k: &Kit, p: &Project, t: &ThreadMeta, summary: &loom_core::usage::ThreadContextSummary, anchor: &'static str, clear_gap: f32, triggers: &'static [&'static str]) -> El {
    let (_, fill_ink) = context_fill_tone(summary.latest_fill_pct, k);
    let model_name = friendly_model_name(&summary.latest_row.provider, &summary.latest_row.model, t);
    let head = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(text("Context").font(k.ty.ui_medium).color(k.c.text_base).nowrap())
        .child(trunc::end(text(model_name.clone()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint).nowrap(), model_name).shrink().min_w(0.0))
        .child(spacer())
        .child(theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Close context readout").row().on_press(|s: &mut UiState| s.open_menu = None).build().key("thread-context-close"));
    let fill_value = match (summary.latest_context_tokens, summary.context_window, summary.latest_fill_pct) {
        (Some(used), Some(win), Some(pct)) => format!("{} / {} ({}%)", theme::tokens(used), theme::tokens(win), pct.round() as u32),
        (Some(used), None, _) => format!("{} tokens", theme::tokens(used)),
        _ => "Not reported".to_owned(),
    };
    let fill_val_ink = if summary.latest_fill_pct.is_some_and(|pct| pct >= 75.0) { fill_ink } else { k.c.text_base };
    let fill_block = col().w_full().gap(4.0).child(ctx_metric_row(k, "Context fill", fill_value, fill_val_ink));
    let fmt_pct = |v: Option<f32>| v.map_or_else(|| "—".to_owned(), |pct| format!("{}%", pct.round() as u32));
    let latest = &summary.latest_row;
    let cache_block = col()
        .w_full()
        .pt(8.0)
        .gap(4.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(ctx_metric_row(k, "Latest cache hit", fmt_pct(summary.latest_cache_hit_pct), k.c.text_base))
        .child(ctx_metric_row(k, "Session cache hit", fmt_pct(summary.session_cache_hit_pct), k.c.text_muted))
        .child(ctx_metric_row(k, "Cache read", theme::tokens(latest.cache_read), k.c.text_muted))
        .child(ctx_metric_row(k, "Cache write", theme::tokens(latest.cache_write), k.c.text_muted))
        .child(ctx_metric_row(k, "Fresh input", theme::tokens(latest.input), k.c.text_muted))
        .child(ctx_metric_row(k, "Output", theme::tokens(latest.output), k.c.text_muted));
    let cost_str = match (summary.totals.coverage(), summary.totals.cost_usd) {
        (loom_core::usage::Coverage::Priced, Some(c)) => format!("${c:.2}"),
        (loom_core::usage::Coverage::Partial, Some(c)) => format!("${c:.2}+"),
        _ => "Unpriced".to_owned(),
    };
    let totals_block = col().w_full().pt(8.0).gap(4.0).border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).child(ctx_metric_row(k, "Thread totals", format!("{} · {cost_str}", loom_core::words::plural(summary.totals.turns as usize, "turn")), k.c.text_muted));
    let actions = thread_context_actions(s, k, p, t, summary.latest_fill_pct.is_some_and(|pct| pct >= 75.0));
    let mut content = col()
        .key("thread-context-popover")
        .w(300.0)
        .padding(12.0)
        .gap(10.0)
        .radius(k.radius.lg)
        .fill(k.c.surface_raised)
        .clip_rounded(k.radius.lg)
        .role("dialog")
        .label("Thread context")
        .child(super::popover_hit_shield())
        .child(head)
        .child(fill_block)
        .child(cache_block)
        .child(totals_block);
    if !actions.is_empty() {
        content = content.child(row().w_full().pt(8.0).gap(8.0).center_y().border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak).children(actions));
    }
    theme::motion::appear(k.elevate(with_popover_dismiss_align(content, anchor, clear_gap, triggers, Align::End), &k.elevation.floating), theme::motion::POPOVER)
}

fn scope_badge(k: &Kit, label: &'static str) -> El {
    row()
        .h(18.0)
        .px(6.0)
        .center()
        .radius(5.0)
        .fill(k.c.layer_03)
        .child(text(label).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_muted).nowrap())
}

fn manage_models_button(k: &Kit, key: &'static str) -> El {
    Button::new("Manage models…")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .help("Choose which models appear in pickers (Loom Settings › Agents › Models)")
        .on_press(|s: &mut UiState, tx: &mut Tx| {
            s.open_menu = None;
            s.open_model_settings();
            tx.scroll_key_to(super::loom_settings::MODELS_KEY, 0.0);
        })
        .build(k)
        .press_scale(theme::motion::PRESS_SCALE)
        .key(key)
}

fn title_word(s: &str) -> String {
    let mut chars = s.chars();
    let Some(first) = chars.next() else { return String::new() };
    let mut out = String::with_capacity(s.len());
    out.extend(first.to_uppercase());
    out.push_str(chars.as_str());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effort_steps_adapt_to_provider_levels_and_keep_current() {
        let neon = ["low", "medium", "high", "xhigh"].map(str::to_owned);
        let steps = effort_steps(&neon, "high");
        assert_eq!(steps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["off", "low", "medium", "high", "xhigh"]);
        assert!(!steps[0].supported, "off is disabled for neon");
        assert!(steps[3].selected && steps[3].supported && steps[3].bars == 3);

        let opus = ["minimal", "low", "medium", "high", "xhigh", "max"].map(str::to_owned);
        let steps_opus = effort_steps(&opus, "medium");
        assert_eq!(steps_opus.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["low", "medium", "high", "xhigh", "max"]);
        assert!(steps_opus.iter().all(|s| s.supported));

        // If the thread is currently on minimal, it stays represented in rank order.
        let steps_min = effort_steps(&opus, "minimal");
        assert_eq!(steps_min[0].id, "minimal");
        assert!(steps_min[0].selected && steps_min[0].supported);

        let no_think = ["off".to_owned()];
        let steps_off = effort_steps(&no_think, "off");
        assert!(steps_off[0].selected && steps_off[0].supported);
        assert!(steps_off[1..].iter().all(|s| !s.supported));
    }

    #[test]
    fn models_cluster_by_family_preserving_order() {
        let opts = vec![
            ModelOption { id: "anthropic/claude-opus-5-5".into(), label: "Claude Opus 5.5".into(), disabled: false, help: String::new() },
            ModelOption { id: "google/gemini-4-argon".into(), label: "Gemini 4 Argon".into(), disabled: false, help: String::new() },
            ModelOption { id: "anthropic/claude-sonnet-5-5".into(), label: "Claude Sonnet 5.5".into(), disabled: false, help: String::new() },
            ModelOption { id: "openai/gpt-5-3-codex".into(), label: "GPT-5.3 Codex".into(), disabled: false, help: String::new() },
        ];
        let groups = group_by_family("pi", opts);
        let names: Vec<&str> = groups.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(names, ["Anthropic", "Google", "OpenAI"]);
        assert_eq!(groups[0].1.len(), 2);
        assert_eq!(groups[1].1.len(), 1);
    }

    #[test]
    fn advisor_chip_state_covers_all_modes_and_same_model_skip() {
        assert_eq!(advisor_chip_state(AdvisorReview::CrossModel, "anthropic/claude-opus-5-5", Some("anthropic/claude-opus-5-5"), false), AdvisorChipState::SameModel);
        assert_eq!(advisor_chip_state(AdvisorReview::CrossModel, "anthropic/claude-opus-5-5", Some("anthropic/claude-sonnet-5-5"), false), AdvisorChipState::Auto);
        assert_eq!(advisor_chip_state(AdvisorReview::CrossModel, "anthropic/claude-opus-5-5", None, false), AdvisorChipState::Auto);
        assert_eq!(advisor_chip_state(AdvisorReview::Always, "anthropic/claude-opus-5-5", Some("anthropic/claude-opus-5-5"), false), AdvisorChipState::Always);
        assert_eq!(advisor_chip_state(AdvisorReview::Off, "anthropic/claude-opus-5-5", Some("anthropic/claude-sonnet-5-5"), false), AdvisorChipState::Off);
        assert_eq!(advisor_chip_state(AdvisorReview::Off, "anthropic/claude-opus-5-5", Some("anthropic/claude-sonnet-5-5"), true), AdvisorChipState::Running);
    }

    #[test]
    fn autopilot_chip_state_prioritizes_tripped_then_active_then_ready_then_off() {
        let mut t: ThreadMeta = serde_json::from_value(serde_json::json!({
            "id": "t-1",
            "title": "Fix outbox",
            "state": "idle"
        }))
        .unwrap();
        t.state = ThreadState::from(StateKind::ReadyForReview);
        t.workspace = loom_core::model::Workspace::Worktree {
            repo: "loom".into(),
            branch: "fix/outbox".into(),
            base: "main".into(),
            base_oid: Some("abc".into()),
        };

        assert_eq!(autopilot_chip_state(false, AutopilotAdvisorThreshold::MajorAndAbove, &[t.clone()]), AutopilotChipState::Off);
        assert_eq!(
            autopilot_chip_state(true, AutopilotAdvisorThreshold::MajorAndAbove, &[t.clone()]),
            AutopilotChipState::Active { shepherding: 0, threshold: AutopilotAdvisorThreshold::MajorAndAbove }
        );

        let mut ready = t.clone();
        ready.autopilot_state.mark_ready("head1".into(), false);
        assert_eq!(autopilot_chip_state(true, AutopilotAdvisorThreshold::MajorAndAbove, &[ready.clone()]), AutopilotChipState::ReadyToSign(1));

        let mut active = t.clone();
        active.autopilot_state.enter_hub_stage(AutopilotStage::RunningAdvisor);
        assert_eq!(
            autopilot_chip_state(true, AutopilotAdvisorThreshold::BlockersOnly, &[ready.clone(), active.clone()]),
            AutopilotChipState::Active { shepherding: 1, threshold: AutopilotAdvisorThreshold::BlockersOnly }
        );

        let mut tripped = t.clone();
        tripped.autopilot_state.trip_circuit("Loop cap reached".into(), "sig".into());
        assert_eq!(
            autopilot_chip_state(true, AutopilotAdvisorThreshold::AllNotes, &[ready, active, tripped.clone()]),
            AutopilotChipState::Tripped { count: 1, circuit: true }
        );

        // Opting out a tripped thread removes it from tripped count immediately.
        tripped.autopilot = Some(false);
        assert!(!autopilot_needs_human(true, &tripped));
    }

    #[test]
    fn project_usage_breakdown_ranks_threads_and_rolls_up_tail() {
        use loom_core::model::UsageRow;
        let row = |scope: &str, thread: Option<&str>, input: u64, cache_read: u64, cost: Option<f64>| UsageRow {
            ts: 1,
            scope: scope.into(),
            thread: thread.map(str::to_owned),
            provider: "pi".into(),
            model: "anthropic/claude-opus-5-5".into(),
            input,
            output: 0,
            cache_read,
            cache_write: 0,
            cost_usd: cost,
            effort: None,
            duration_ms: None,
            routed_by: None,
            context_tokens: None,
            context_window: None,
            phase: None,
        };
        let mk_thread = |id: &str, title: &str| -> ThreadMeta {
            serde_json::from_value(serde_json::json!({ "id": id, "title": title, "state": "idle" })).unwrap()
        };

        assert!(project_usage_breakdown(&[], &[]).is_none());

        let threads = vec![
            mk_thread("t-1", "Migrate Hub state"),
            mk_thread("t-2", "Diff comments"),
            mk_thread("t-3", "Scheduled jobs"),
            mk_thread("t-4", "Permission receipts"),
            mk_thread("t-5", "Diagnostic shelf"),
            mk_thread("t-6", "Terminal split resize"),
        ];
        let rows = vec![
            row("coordinator", None, 1_000, 9_000, Some(0.10)),
            row("thread", Some("t-2"), 2_000, 18_000, Some(0.20)),
            row("thread", Some("t-1"), 5_000, 45_000, Some(0.50)),
            row("advisor", Some("t-1"), 1_000, 9_000, Some(0.10)),
            row("thread", Some("t-3"), 1_500, 8_500, Some(0.10)),
            row("thread", Some("t-4"), 800, 4_200, Some(0.05)),
            row("thread", Some("t-5"), 400, 2_600, Some(0.03)),
            row("thread", Some("t-6"), 200, 800, Some(0.01)),
            row("thread", Some("t-deleted"), 100, 900, Some(0.01)),
        ];
        let bd = project_usage_breakdown(&rows, &threads).expect("non-empty usage");
        assert_eq!(bd.totals.turns, 9);
        assert_eq!(bd.totals.tokens(), 110_000);
        assert_eq!(bd.coordinator_tokens, 10_000);
        assert_eq!(bd.total_thread_count, 7);
        assert_eq!(bd.top_threads.len(), 5);
        assert_eq!(bd.top_threads[0].id, "t-1");
        assert_eq!(bd.top_threads[0].title, "Migrate Hub state");
        assert_eq!(bd.top_threads[0].tokens, 60_000);
        assert!(bd.top_threads[0].exists);
        assert_eq!(bd.top_threads[1].id, "t-2");
        assert_eq!(bd.other_thread_count, 2);
        assert_eq!(bd.other_tokens, 2_000);
    }
}
