//! Forward-Looking Ideas Engine & Loom Constellation backend.
//!
//! Single owner of:
//! - Fast local [`ProjectSignal`] extraction (<10 ms from `memory/hubs/*.md`, `pitfalls.md`,
//!   `decisions.md` + `rejected_alternatives`, `friction.jsonl`, `pipeline.jsonl`, and last 15
//!   landed threads) so the UI renders signals immediately before LLM synthesis finishes.
//! - Synthesis digest & strict JSON schema across 4 Creative Lenses (`NextLeap`, `FrictionKiller`,
//!   `WildCard`, `Unfinished`) and 4 [`SynthMode`]s (`Default`, `Steered`, `WeaveCrossover`,
//!   `RemixIdea`).
//! - Lineage-preserving deduplication ([`filter_duplicate_ideas`]): dedupes active and dismissed
//!   titles only, never deletes ideas citing past `t-NNNN` in `why_now` or `prompt`, and validates
//!   structured `signal_ids` against extracted signals.
//! - [`starter_sparks`] guaranteeing 0-thread ColdStart projects never hit a dead-end empty state.

use crate::memory::{Memory, MemoryTier, parse_sections};
use crate::model::{
    DisplayState, FrictionEntry, PipelineEvent, PipelineOutcome, ThreadKind, ThreadMeta, TurnPhase, clip,
};
use crate::plan::{PlanDocument, topics_overlap};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const MAX_SIGNALS: usize = 12;
pub const MAX_IDEAS: usize = 4;
pub const IDEAS_MEMORY_BUDGET: usize = 4_000;
pub const IDEAS_MAX_ACTIVE_THREADS: usize = 12;
pub const IDEAS_MAX_LANDED_THREADS: usize = 15;
pub const IDEAS_OUTCOME_WINDOW: usize = 100;
pub const IDEAS_OUTCOME_WEIGHTS_MAX_CHARS: usize = 520;

/// Category of a locally extracted project signal shown in Constellation's left column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalKind {
    #[default]
    Decision,
    MemoryHub,
    Pitfall,
    Friction,
    Pipeline,
    RecentArc,
}

impl SignalKind {
    pub const ALL: [Self; 6] = [
        Self::Pipeline,
        Self::Pitfall,
        Self::Decision,
        Self::RecentArc,
        Self::MemoryHub,
        Self::Friction,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Decision => "Decision",
            Self::MemoryHub => "Memory Hub",
            Self::Pitfall => "Pitfall",
            Self::Friction => "Friction",
            Self::Pipeline => "Pipeline",
            Self::RecentArc => "Recent Arc",
        }
    }

    /// Compact canonical telemetry key (`pipeline`, `pitfall`, `decision`, `arc`, `hub`, `friction`).
    pub fn short_key(self) -> &'static str {
        match self {
            Self::Pipeline => "pipeline",
            Self::Pitfall => "pitfall",
            Self::Decision => "decision",
            Self::RecentArc => "arc",
            Self::MemoryHub => "hub",
            Self::Friction => "friction",
        }
    }

    /// Infer signal source kind from a structured signal ID prefix (`sig-pip-1`, `sig-dec-2`, …).
    pub fn from_signal_id(id: &str) -> Option<Self> {
        let low = id.trim().to_ascii_lowercase();
        if low.starts_with("sig-pip-") {
            Some(Self::Pipeline)
        } else if low.starts_with("sig-pit-") {
            Some(Self::Pitfall)
        } else if low.starts_with("sig-dec-") {
            Some(Self::Decision)
        } else if low.starts_with("sig-arc-") {
            Some(Self::RecentArc)
        } else if low.starts_with("sig-hub-") {
            Some(Self::MemoryHub)
        } else if low.starts_with("sig-fri-") {
            Some(Self::Friction)
        } else {
            None
        }
    }
}

/// Lifecycle outcome recorded for a Constellation Idea in `projects/<slug>/ideas_outcomes.jsonl`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdeaOutcomeKind {
    Shown,
    Launched,
    Dismissed,
    Landed,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Persisted Idea lineage attached to a spawned `ThreadMeta` so `Landed` is recorded once on merge.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IdeaLineage {
    pub lens: IdeaLens,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signal_kinds: Vec<SignalKind>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub landed_recorded: bool,
}

/// Lightweight Idea lifecycle telemetry event persisted in `projects/<slug>/ideas_outcomes.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdeaOutcomeEvent {
    pub ts: i64,
    pub event: IdeaOutcomeKind,
    pub lens: IdeaLens,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signal_kinds: Vec<SignalKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Resolve deduplicated [`SignalKind`]s grounding `idea` from `signals` (falling back to ID prefix).
pub fn signal_kinds_for_idea(idea: &ProactiveIdea, signals: &[ProjectSignal]) -> Vec<SignalKind> {
    let by_id: HashMap<&str, SignalKind> = signals.iter().map(|s| (s.id.as_str(), s.kind)).collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for sid in &idea.signal_ids {
        if let Some(kind) = by_id.get(sid.as_str()).copied().or_else(|| SignalKind::from_signal_id(sid))
            && seen.insert(kind)
        {
            out.push(kind);
        }
    }
    out
}

/// Format a compact, deterministic rolling summary of accepted (`launched`/`landed`) vs. `dismissed`
/// signal source kinds for injection into the Constellation synthesis prompt.
///
/// Returns `None` until at least one actionable (`launched`, `landed`, or `dismissed`) event exists.
pub fn format_outcome_weights(events: &[IdeaOutcomeEvent]) -> Option<String> {
    let window = &events[events.len().saturating_sub(IDEAS_OUTCOME_WINDOW)..];
    let mut stats: HashMap<SignalKind, [usize; 3]> = HashMap::new();
    for ev in window {
        let slot = match ev.event {
            IdeaOutcomeKind::Shown => continue,
            IdeaOutcomeKind::Launched => 0,
            IdeaOutcomeKind::Landed => 1,
            IdeaOutcomeKind::Dismissed => 2,
        };
        for &k in &ev.signal_kinds {
            stats.entry(k).or_default()[slot] += 1;
        }
    }
    if stats.is_empty() {
        return None;
    }
    let mut rows: Vec<(SignalKind, [usize; 3], i32)> = SignalKind::ALL
        .into_iter()
        .filter_map(|k| {
            let c = *stats.get(&k)?;
            let score = (c[0] as i32) * 2 + (c[1] as i32) * 3 - (c[2] as i32) * 2;
            Some((k, c, score))
        })
        .collect();
    rows.sort_by(|a, b| b.2.cmp(&a.2).then((b.1[0] + b.1[1]).cmp(&(a.1[0] + a.1[1]))).then(a.1[2].cmp(&b.1[2])).then(a.0.short_key().cmp(b.0.short_key())));
    let mut out = String::from(
        "Prioritize signal kinds the user acts on while keeping all 4 lenses (next_leap, friction_killer, wild_card, unfinished) represented:",
    );
    for (kind, [launched, landed, dismissed], score) in rows {
        let tag = match score.cmp(&0) { std::cmp::Ordering::Greater => "prefer", std::cmp::Ordering::Less => "de-emphasize", std::cmp::Ordering::Equal => "neutral" };
        let landed_part = if landed > 0 { format!(" ({landed} landed)") } else { String::new() };
        let line = format!("\n- {}: {launched} launched{landed_part}, {dismissed} dismissed [{tag}]", kind.short_key());
        if out.chars().count() + line.chars().count() > IDEAS_OUTCOME_WEIGHTS_MAX_CHARS { break; }
        out.push_str(&line);
    }
    Some(out)
}

/// One locally extracted project signal (<10 ms) feeding Constellation's left column and lineage.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSignal {
    pub id: String,
    pub kind: SignalKind,
    /// Short provenance ref (`hubs/foo.md`, `pitfalls.md`, `friction.jsonl`, `pipeline.jsonl`, `t-0367`).
    pub ref_label: String,
    pub title: String,
    pub evidence: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected_alternatives: Vec<String>,
}

/// The 4 forward-looking Creative Lenses used by Constellation synthesis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdeaLens {
    #[default]
    NextLeap,
    FrictionKiller,
    WildCard,
    Unfinished,
}

impl IdeaLens {
    pub const ALL: [Self; 4] = [Self::NextLeap, Self::FrictionKiller, Self::WildCard, Self::Unfinished];

    pub fn label(self) -> &'static str {
        match self {
            Self::NextLeap => "Next Leap",
            Self::FrictionKiller => "Friction Killer",
            Self::WildCard => "Wild Card",
            Self::Unfinished => "Unfinished",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
            "friction_killer" | "friction" => Self::FrictionKiller,
            "wild_card" | "wildcard" => Self::WildCard,
            "unfinished" | "plan" | "loose" => Self::Unfinished,
            _ => Self::NextLeap,
        }
    }
}

/// Synthesis trigger mode for `Command::ProactiveIdeas`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SynthMode {
    #[default]
    Default,
    Steered(String),
    WeaveCrossover([String; 2]),
    RemixIdea(String),
}

/// One ColdStart starter spark offered immediately on 0-thread projects (0 LLM tokens).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarterSpark {
    pub id: String,
    pub lens: IdeaLens,
    pub title: String,
    pub hook: String,
    pub prompt: String,
}

/// One forward-looking Constellation strand returned by `Command::ProactiveIdeas`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProactiveIdea {
    #[serde(default)]
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub lens: IdeaLens,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub hook: String,
    #[serde(default)]
    pub why_now: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signal_ids: Vec<String>,
    #[serde(default)]
    pub is_woven: bool,
}

pub const CONSTELLATION_SYSTEM: &str = "\
You weave forward-looking next thread ideas for a Loom project from its extracted Project Signals \
(Memory hubs, architectural decisions & rejected alternatives, pitfalls, friction.jsonl, pipeline.jsonl, \
and recent landed arcs). Respond ONLY with JSON matching the schema. \
Distribute ideas across the 4 Creative Lenses: next_leap (build on recent wins), friction_killer \
(eliminate measured tooling/test/pipeline pain), wild_card (high-leverage unexpected synthesis), \
and unfinished (unacted gaps or loose threads). \
For each idea: write a crisp title (<= 64 chars), a 1-line hook (<= 110 chars), an untruncated \
forward-looking why_now (you MAY cite past t-NNNN threads as lineage for what to build next), \
a concrete self-contained prompt, and exact signal_ids chosen ONLY from the provided Project Signals. \
NEVER re-propose rejected_alternatives, active in-progress thread titles, or Recently dismissed titles.";

pub const CONSTELLATION_SCHEMA: &str = r#"{"type":"object","properties":{"ideas":{"type":"array","maxItems":4,"items":{"type":"object","properties":{"title":{"type":"string"},"lens":{"type":"string","enum":["next_leap","friction_killer","wild_card","unfinished"]},"hook":{"type":"string"},"why_now":{"type":"string"},"prompt":{"type":"string"},"signal_ids":{"type":"array","items":{"type":"string"}}},"required":["title","lens","hook","why_now","prompt","signal_ids"],"additionalProperties":false}}},"required":["ideas"],"additionalProperties":false}"#;

/// Extract up to [`MAX_SIGNALS`] ranked, diverse local signals from project memory, telemetry, and
/// the last 15 landed threads. Strictly local and bounded so it completes in <10 ms.
pub fn extract_project_signals<'a>(
    memory: Option<&Memory>,
    friction: &[FrictionEntry],
    pipeline: &[PipelineEvent],
    threads: impl IntoIterator<Item = &'a ThreadMeta>,
) -> Vec<ProjectSignal> {
    let (hubs, pitfalls, decisions) = memory.map(extract_memory_signals).unwrap_or_default();
    let buckets = [
        decisions,
        extract_friction_signals(friction),
        summarize_pipeline_signals(pipeline),
        hubs,
        pitfalls,
        extract_recent_arc_signals(threads),
    ];
    interleave_signals(&buckets, MAX_SIGNALS)
}

fn extract_memory_signals(mem: &Memory) -> (Vec<ProjectSignal>, Vec<ProjectSignal>, Vec<ProjectSignal>) {
    let hubs = mem
        .bounded_hubs()
        .into_iter()
        .take(4)
        .enumerate()
        .map(|(i, (file, text))| {
            let (title, evidence) = summarize_hub_markdown(&file, &text);
            ProjectSignal { id: format!("sig-hub-{}", i + 1), kind: SignalKind::MemoryHub, ref_label: format!("hubs/{file}"), title, evidence, rejected_alternatives: Vec::new() }
        })
        .collect();
    let pitfalls = parse_sections(&mem.read("pitfalls.md"))
        .into_iter()
        .filter(|s| s.tier != MemoryTier::Archive)
        .take(4)
        .enumerate()
        .map(|(i, sec)| {
            let ev = if sec.hook.trim().is_empty() { sec.content.as_str() } else { sec.hook.as_str() };
            ProjectSignal { id: format!("sig-pit-{}", i + 1), kind: SignalKind::Pitfall, ref_label: "pitfalls.md".to_owned(), title: clip(sec.title.trim(), 72), evidence: clip(&collapse_ws(ev), 160), rejected_alternatives: sec.rejected_alternatives }
        })
        .collect();
    let mut decs: Vec<_> = parse_sections(&mem.read("decisions.md")).into_iter().filter(|s| s.tier != MemoryTier::Archive).collect();
    decs.sort_by_key(|s| std::cmp::Reverse(!s.rejected_alternatives.is_empty()));
    let decisions = decs
        .into_iter()
        .take(4)
        .enumerate()
        .map(|(i, sec)| {
            let ev = if sec.hook.trim().is_empty() { sec.content.as_str() } else { sec.hook.as_str() };
            let ref_label = sec.source.clone().unwrap_or_else(|| "decisions.md".to_owned());
            ProjectSignal { id: format!("sig-dec-{}", i + 1), kind: SignalKind::Decision, ref_label, title: clip(sec.title.trim(), 72), evidence: clip(&collapse_ws(ev), 160), rejected_alternatives: sec.rejected_alternatives }
        })
        .collect();
    (hubs, pitfalls, decisions)
}

fn extract_friction_signals(friction: &[FrictionEntry]) -> Vec<ProjectSignal> {
    let mut counts: HashMap<String, (usize, &FrictionEntry)> = HashMap::new();
    for entry in friction.iter().rev().take(60) {
        let key = entry.what.trim().to_ascii_lowercase();
        if !key.is_empty() {
            counts.entry(key).and_modify(|(n, _)| *n += 1).or_insert((1, entry));
        }
    }
    let mut ranked: Vec<(usize, &FrictionEntry)> = counts.into_values().collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.ts.cmp(&a.1.ts)));
    ranked
        .into_iter()
        .take(3)
        .enumerate()
        .map(|(i, (count, entry))| {
            let ev = if entry.evidence.trim().is_empty() { format!("Reported {} in {}", crate::words::plural(count, "time"), entry.thread) } else { clip(&collapse_ws(&entry.evidence), 150) };
            ProjectSignal { id: format!("sig-fri-{}", i + 1), kind: SignalKind::Friction, ref_label: "friction.jsonl".to_owned(), title: clip(entry.what.trim(), 72), evidence: ev, rejected_alternatives: Vec::new() }
        })
        .collect()
}

fn extract_recent_arc_signals<'a>(threads: impl IntoIterator<Item = &'a ThreadMeta>) -> Vec<ProjectSignal> {
    let mut landed: Vec<&ThreadMeta> = threads.into_iter().filter(|t| matches!(t.display_state(), DisplayState::Done)).collect();
    landed.sort_by_key(|t| std::cmp::Reverse(t.updated));
    landed.truncate(IDEAS_MAX_LANDED_THREADS);
    landed
        .into_iter()
        .take(4)
        .enumerate()
        .map(|(i, t)| {
            let ev = if t.last_report.trim().is_empty() { format!("Landed {} thread", if t.kind() == ThreadKind::Code { "code" } else { "research" }) } else { clip(&collapse_ws(&t.last_report), 150) };
            ProjectSignal { id: format!("sig-arc-{}", i + 1), kind: SignalKind::RecentArc, ref_label: t.id.clone(), title: clip(t.title.trim(), 72), evidence: ev, rejected_alternatives: Vec::new() }
        })
        .collect()
}

fn interleave_signals(buckets: &[Vec<ProjectSignal>], limit: usize) -> Vec<ProjectSignal> {
    let mut out = Vec::with_capacity(limit);
    let mut cursors = vec![0usize; buckets.len()];
    while out.len() < limit {
        let mut progressed = false;
        for (i, bucket) in buckets.iter().enumerate() {
            if out.len() >= limit { break; }
            if let Some(sig) = bucket.get(cursors[i]) {
                out.push(sig.clone());
                cursors[i] += 1;
                progressed = true;
            }
        }
        if !progressed { break; }
    }
    out
}

fn summarize_hub_markdown(file: &str, text: &str) -> (String, String) {
    let mut heading = None;
    let mut body_line = None;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with("<!--") {
            continue;
        }
        if heading.is_none() && let Some(h) = line.strip_prefix("# ") {
            heading = Some(h.trim().to_owned());
            continue;
        }
        if !line.starts_with('#') && body_line.is_none() {
            body_line = Some(line.trim_start_matches(['-', '*', '>']).trim().to_owned());
            if heading.is_some() {
                break;
            }
        }
    }
    let fallback_title = file.trim_end_matches(".md").replace(['-', '_'], " ");
    let title = clip(heading.as_deref().unwrap_or(&fallback_title), 72);
    let evidence = clip(&body_line.unwrap_or_else(|| format!("Subsystem synthesis hub ({file})")), 160);
    (title, evidence)
}

fn summarize_pipeline_signals(events: &[PipelineEvent]) -> Vec<ProjectSignal> {
    let recent: Vec<&PipelineEvent> = events.iter().rev().take(120).collect();
    let mut by_phase: HashMap<TurnPhase, (usize, usize, f64, String)> = HashMap::new();
    for ev in &recent {
        let failed = usize::from(matches!(ev.outcome, PipelineOutcome::Churn));
        let is_churn = matches!(ev.phase, TurnPhase::VerificationFix | TurnPhase::AdvisorFix | TurnPhase::Rebase) || failed > 0;
        if !is_churn {
            continue;
        }
        let cost = ev.cost_usd.unwrap_or(0.0);
        by_phase
            .entry(ev.phase)
            .and_modify(|(n, f, c, _)| {
                *n += 1;
                *f += failed;
                *c += cost;
            })
            .or_insert((1, failed, cost, ev.tid.clone()));
    }
    let mut ranked: Vec<(TurnPhase, usize, usize, f64, String)> = by_phase
        .into_iter()
        .map(|(p, (n, f, c, tid))| (p, n, f, c, tid))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)));

    let mut out = Vec::new();
    for (idx, (phase, count, failed, cost, tid)) in ranked.into_iter().take(2).enumerate() {
        let phase_name = match phase {
            TurnPhase::VerificationFix => "Verification fix churn",
            TurnPhase::AdvisorFix => "Advisor fix churn",
            TurnPhase::Rebase => "Rebase loop churn",
            TurnPhase::SafeguardVerify => "Safeguard verification failures",
            TurnPhase::Advisor => "Advisor escalations",
            TurnPhase::PrPush => "PR push churn",
            TurnPhase::Gate => "Gate check churn",
            TurnPhase::PermissionReview => "Permission review escalations",
            TurnPhase::Worker => "Worker turn failures",
        };
        let cost_part = if cost > 0.005 { format!(" (${cost:.2} total)") } else { String::new() };
        let fail_part = if failed > 0 { format!(", {} failed", crate::words::number(failed)) } else { String::new() };
        out.push(ProjectSignal {
            id: format!("sig-pip-{}", idx + 1),
            kind: SignalKind::Pipeline,
            ref_label: "pipeline.jsonl".to_owned(),
            title: format!("{phase_name}{cost_part}"),
            evidence: format!("{} across recent runs{fail_part} (latest {tid})", crate::words::plural(count, "event")),
            rejected_alternatives: Vec::new(),
        });
    }
    if out.is_empty() && !recent.is_empty() {
        let total_cost: f64 = recent.iter().filter_map(|e| e.cost_usd).sum();
        let cost_note = if total_cost > 0.005 { format!(" · ${total_cost:.2}") } else { String::new() };
        out.push(ProjectSignal {
            id: "sig-pip-1".to_owned(),
            kind: SignalKind::Pipeline,
            ref_label: "pipeline.jsonl".to_owned(),
            title: format!("Pipeline telemetry ({}{cost_note})", crate::words::plural(recent.len(), "event")),
            evidence: "Recent worker, advisor, and verification events recorded cleanly.".to_owned(),
            rejected_alternatives: Vec::new(),
        });
    }
    out
}

/// Guaranteed 3 ColdStart starter sparks for 0-thread projects (never a dead-end empty state).
pub fn starter_sparks(project_name: &str, goal: &str, has_repos: bool) -> Vec<StarterSpark> {
    let name = if project_name.trim().is_empty() { "this project" } else { project_name.trim() };
    let goal_hint = if goal.trim().is_empty() {
        String::new()
    } else {
        format!(" Keep the project goal in focus: \"{}\".", clip(goal.trim(), 140))
    };
    let arch_prompt = if has_repos {
        format!("Map the repository architecture of {name}, identify its core modules and verification commands, and save concise Memory hubs for future threads.{goal_hint}")
    } else {
        format!("Outline the core architecture, key milestones, and decision log for {name}, and save initial Memory notes so future threads stay aligned.{goal_hint}")
    };
    let friction_prompt = if has_repos {
        format!("Audit {name} for the top 3 engineering friction points—slow build or test loops, missing guardrails, or brittle scripts—and propose concrete fixes.{goal_hint}")
    } else {
        format!("Identify the top 3 open risks, unknowns, or bottlenecks in {name} and propose concrete research or implementation threads to resolve them.{goal_hint}")
    };
    let plan_prompt = format!("Draft a focused 3-milestone Plan for {name} with a crisp Goal, concrete To-do steps, and key decisions to settle first.{goal_hint}");

    vec![
        StarterSpark {
            id: "starter-arch".to_owned(),
            lens: IdeaLens::NextLeap,
            title: "Map architecture to Memory".to_owned(),
            hook: "Scan the workspace and seed initial Memory hubs.".to_owned(),
            prompt: arch_prompt,
        },
        StarterSpark {
            id: "starter-friction".to_owned(),
            lens: IdeaLens::FrictionKiller,
            title: "Find top 3 friction points".to_owned(),
            hook: "Surface slow loops, flaky checks, and missing guards.".to_owned(),
            prompt: friction_prompt,
        },
        StarterSpark {
            id: "starter-plan".to_owned(),
            lens: IdeaLens::WildCard,
            title: "Draft a 3-step Plan".to_owned(),
            hook: "Set your Goal and first concrete threads together.".to_owned(),
            prompt: plan_prompt,
        },
    ]
}

/// Extract `(done_entries, decision_entries)` from a parsed `plan.md`.
pub fn plan_done_and_decision_entries(doc: &PlanDocument) -> (Vec<String>, Vec<String>) {
    let entries = |sec: &crate::plan::Section| -> Vec<String> {
        sec.steps()
            .map(|s| s.text.clone())
            .chain(
                sec.blocks
                    .iter()
                    .filter_map(|b| match b {
                        crate::plan::Block::Prose(p) => Some(p.lines()),
                        crate::plan::Block::Checklist(_) => None,
                    })
                    .flatten()
                    .map(|l| l.trim().trim_start_matches(['-', '*', '+']).trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            )
            .collect()
    };
    let (mut done_e, mut dec_e) = (Vec::new(), Vec::new());
    for sec in &doc.sections {
        if sec.is_done() {
            done_e.extend(entries(sec));
        } else if sec.is_decisions() {
            dec_e.extend(entries(sec));
        } else {
            done_e.extend(sec.steps().filter(|st| st.done).map(|st| st.text.clone()));
        }
    }
    (done_e, dec_e)
}

fn format_thread_line(t: &ThreadMeta) -> String {
    let (kind, state) = (if t.kind() == ThreadKind::Code { "Code" } else { "Research" }, t.display_state().label());
    let summary = collapse_ws(&t.last_report);
    if summary.is_empty() {
        format!("- @{} [{kind}, {state}] {}", t.id, t.title)
    } else {
        format!("- @{} [{kind}, {state}] {} — {}", t.id, t.title, clip(&summary, 140))
    }
}

/// Format active and last 15 landed threads for synthesis context.
pub fn format_threads_for_ideas<'a>(threads: impl Iterator<Item = &'a ThreadMeta>, done_plan: &[String]) -> String {
    let all: Vec<&ThreadMeta> = threads.collect();
    if all.is_empty() {
        return "(none)".to_owned();
    }
    let spawned_parents: HashSet<&str> = all.iter().filter_map(|t| t.spawned_from.as_deref()).collect();
    let (mut active, mut done): (Vec<&ThreadMeta>, Vec<&ThreadMeta>) =
        all.into_iter().partition(|t| !matches!(t.display_state(), DisplayState::Done));
    active.sort_by_key(|t| std::cmp::Reverse(t.updated));
    done.sort_by_key(|t| std::cmp::Reverse(t.updated));
    let mut done_tids: HashSet<String> = done
        .iter()
        .flat_map(|d| crate::plan::mentioned_threads(&d.title).into_iter().chain(crate::plan::mentioned_threads(&d.last_report)))
        .collect();
    done_tids.extend(done_plan.iter().flat_map(|e| crate::plan::mentioned_threads(e)));
    active.retain(|t| {
        if t.kind() != ThreadKind::Research || matches!(t.display_state(), DisplayState::Working | DisplayState::Queued) {
            return true;
        }
        !(spawned_parents.contains(t.id.as_str())
            || done_tids.contains(&t.id)
            || done.iter().any(|d| topics_overlap(&t.title, &d.title))
            || done_plan.iter().any(|e| topics_overlap(&t.title, e)))
    });
    let join = |v: Vec<String>| if v.is_empty() { "(none)".to_owned() } else { v.join("\n") };
    let active_block = join(active.into_iter().take(IDEAS_MAX_ACTIVE_THREADS).map(format_thread_line).collect());
    let done_block = join(done.into_iter().take(IDEAS_MAX_LANDED_THREADS).map(format_thread_line).collect());
    format!("### Active (do NOT duplicate)\n{active_block}\n\n### Recently Landed (last {IDEAS_MAX_LANDED_THREADS} — build forward from these, do NOT repeat)\n{done_block}")
}

/// Inputs required to assemble the forward-looking Constellation synthesis prompt.
pub struct DigestInput<'a> {
    pub slug: &'a str,
    pub signals: &'a [ProjectSignal],
    pub memory_brief: &'a str,
    pub plan_text: &'a str,
    pub dismissed: &'a [String],
    pub outcome_weights: &'a str,
    pub threads_block: &'a str,
    pub chat_block: &'a str,
    pub mode: &'a SynthMode,
}

fn join_or_none(v: Vec<String>) -> String {
    if v.is_empty() { "(none)".to_owned() } else { v.join("\n") }
}

fn format_plan_blocks(plan_text: &str) -> (String, String, String, String, String) {
    let doc = PlanDocument::parse(plan_text);
    let goal = doc.goal_text().map(|s| clip(&s, 400)).unwrap_or_else(|| "(none)".to_owned());
    let steps = join_or_none(doc.sections.iter().filter(|s| !s.is_loose_threads() && !s.is_done() && !s.is_decisions()).flat_map(crate::plan::Section::steps).filter(|st| !st.done).take(15).map(|st| format!("- {}", clip(&st.text, 120))).collect());
    let loose = join_or_none(doc.sections.iter().filter(|s| s.is_loose_threads()).flat_map(crate::plan::Section::steps).filter(|st| !st.done).take(15).map(|st| match &st.provenance { Some(p) => format!("- {} | {}", clip(&st.text, 100), clip(p, 40)), None => format!("- {}", clip(&st.text, 120)) }).collect());
    let (done_e, dec_e) = plan_done_and_decision_entries(&doc);
    let done = join_or_none(done_e.iter().take(20).map(|e| format!("- {}", clip(e, 120))).collect());
    let dec = if dec_e.is_empty() { "(none)".to_owned() } else { clip(&dec_e.iter().map(|e| format!("- {e}")).collect::<Vec<_>>().join("\n"), 1_600) };
    (goal, steps, loose, done, dec)
}

/// Build the structured prompt passed to the tool-free `Effort::Medium` Constellation oneshot.
pub fn build_synthesis_digest(input: &DigestInput<'_>) -> String {
    let signals_block = join_or_none(input.signals.iter().map(|s| {
        let rej = if s.rejected_alternatives.is_empty() { String::new() } else { format!(" [rejected: {}]", clip(&s.rejected_alternatives.join("; "), 120)) };
        format!("- [{}] ({} · {}) {} — {}{rej}", s.id, s.kind.label(), s.ref_label, s.title, s.evidence)
    }).collect());
    let mem_block = if input.memory_brief.trim().is_empty() { "(none)" } else { input.memory_brief.trim() };
    let (goal, steps_block, loose_block, plan_done_block, plan_decisions_block) = format_plan_blocks(input.plan_text);
    let dismissed_block = join_or_none(input.dismissed.iter().take(50).map(|t| format!("- {}", clip(t, 100))).collect());
    let weights_section = if input.outcome_weights.trim().is_empty() {
        String::new()
    } else {
        format!("\n\n## Signal engagement (rolling history)\n{}", input.outcome_weights.trim())
    };
    let task_directive = mode_directive(input.mode, input.signals);
    format!(
        "Project: {}\n\n## Project Signals (reference exact [sig-...] ids in signal_ids)\n{signals_block}\n\n## Memory index\n{mem_block}\n\n## Plan goal\n{goal}\n\n## Open plan steps\n{steps_block}\n\n## Loose threads\n{loose_block}\n\n## Plan Done (already completed — build forward, do NOT repeat)\n{plan_done_block}\n\n## Plan Decisions (already settled — respect these constraints)\n{plan_decisions_block}\n\n## Threads\n{}\n\n## Recently dismissed (do NOT resurface)\n{dismissed_block}\n\n## Recent chat\n{}{weights_section}\n\n## Synthesis directive\n{task_directive}",
        input.slug, input.threads_block, input.chat_block
    )
}

fn mode_directive(mode: &SynthMode, signals: &[ProjectSignal]) -> String {
    match mode {
        SynthMode::Default => "Synthesize up to 4 forward-looking ideas spanning the 4 lenses (next_leap, friction_killer, wild_card, unfinished). Ground each idea in 1-3 exact signal_ids from Project Signals.".to_owned(),
        SynthMode::Steered(focus) => format!(
            "Steer synthesis specifically toward: \"{}\". Return 3-4 forward-looking ideas across the lenses grounded in Project Signals that advance this focus without repeating active or dismissed work.",
            clip(focus.trim(), 200)
        ),
        SynthMode::WeaveCrossover([a, b]) => {
            let desc = |id: &str| {
                signals
                    .iter()
                    .find(|s| s.id == id)
                    .map(|s| format!("[{}] {} ({}): {}", s.id, s.title, s.ref_label, s.evidence))
                    .unwrap_or_else(|| format!("[{id}]"))
            };
            format!(
                "WEAVE CROSSOVER: Synthesize 1 high-leverage crossover strand combining these two specific signals:\n1. {}\n2. {}\nInclude both \"{a}\" and \"{b}\" in signal_ids. Explain in why_now why combining them unlocks something neither achieves alone.",
                desc(a),
                desc(b)
            )
        }
        SynthMode::RemixIdea(seed) => format!(
            "REMIX STRAND: Take the idea \"{}\" and push it one ambition notch bolder or from a fresh unexpected angle. Return 1 remixed strand grounded in Project Signals.",
            clip(seed.trim(), 240)
        ),
    }
}

/// Parse structured JSON returned by the Constellation oneshot (tolerates legacy `source`-only items).
pub fn parse_ideas(raw: &serde_json::Value, mode: &SynthMode) -> Option<Vec<ProactiveIdea>> {
    let arr = raw.get("ideas").and_then(serde_json::Value::as_array)?;
    let is_woven = matches!(mode, SynthMode::WeaveCrossover(_));
    let out = arr
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let title = item.get("title").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty())?.to_owned();
            let lens = item
                .get("lens")
                .and_then(serde_json::Value::as_str)
                .map(IdeaLens::parse)
                .or_else(|| item.get("source").and_then(serde_json::Value::as_str).map(IdeaLens::parse))
                .unwrap_or(IdeaLens::NextLeap);
            let source = item
                .get("source")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| lens.label().to_owned());
            let why_now = item.get("why_now").and_then(serde_json::Value::as_str).map(str::trim).unwrap_or("").to_owned();
            let hook = item
                .get("hook")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| clip(&why_now, 110));
            let prompt = item
                .get("prompt")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| if why_now.is_empty() { title.clone() } else { format!("{title}\n\n{why_now}") });
            let signal_ids: Vec<String> = item
                .get("signal_ids")
                .and_then(serde_json::Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)).collect())
                .unwrap_or_default();
            Some(ProactiveIdea {
                id: format!("{}-{}", if is_woven { "woven" } else { "idea" }, idx + 1),
                title,
                lens,
                source,
                hook,
                why_now,
                prompt,
                signal_ids,
                is_woven,
            })
        })
        .collect();
    Some(out)
}

/// Deduplicate synthesized ideas against active thread titles and dismissed titles ONLY, never
/// deleting ideas that cite past `t-NNNN` threads in `why_now` or `prompt`, and validate
/// structured `signal_ids` lineage against `signals`.
pub fn filter_duplicate_ideas(
    ideas: Vec<ProactiveIdea>,
    active_titles: &[&str],
    dismissed: &[String],
    signals: &[ProjectSignal],
    mode: &SynthMode,
    max_items: usize,
) -> Vec<ProactiveIdea> {
    let valid_ids: HashSet<&str> = signals.iter().map(|s| s.id.as_str()).collect();
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim()) || topics_overlap(a, b);
    let mut kept: Vec<ProactiveIdea> = Vec::new();
    for mut idea in ideas {
        let dup = active_titles.iter().any(|at| same(&idea.title, at))
            || dismissed.iter().any(|d| same(&idea.title, d))
            || kept.iter().any(|k| same(&idea.title, &k.title));
        if dup {
            continue;
        }
        idea.signal_ids = validate_signal_ids(&idea, signals, &valid_ids, mode);
        if matches!(mode, SynthMode::WeaveCrossover(_)) {
            idea.is_woven = true;
        }
        kept.push(idea);
        if kept.len() >= max_items {
            break;
        }
    }
    kept
}

fn validate_signal_ids(
    idea: &ProactiveIdea,
    signals: &[ProjectSignal],
    valid_ids: &HashSet<&str>,
    mode: &SynthMode,
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push_valid = |out: &mut Vec<String>, id: &str| {
        if valid_ids.contains(id) && seen.insert(id.to_owned()) {
            out.push(id.to_owned());
        }
    };
    if let SynthMode::WeaveCrossover([a, b]) = mode {
        push_valid(&mut out, a);
        push_valid(&mut out, b);
    }
    for id in &idea.signal_ids {
        push_valid(&mut out, id);
    }
    if out.is_empty() && !signals.is_empty() {
        let haystack = format!("{} {} {}", idea.title, idea.why_now, idea.prompt).to_ascii_lowercase();
        for sig in signals {
            let ref_l = sig.ref_label.to_ascii_lowercase();
            if (!ref_l.is_empty() && haystack.contains(&ref_l)) || topics_overlap(&idea.title, &sig.title) {
                push_valid(&mut out, &sig.id);
                if out.len() >= 2 {
                    break;
                }
            }
        }
    }
    if out.is_empty() && !signals.is_empty() {
        let preferred_kind = match idea.lens {
            IdeaLens::NextLeap => SignalKind::RecentArc,
            IdeaLens::FrictionKiller => SignalKind::Friction,
            IdeaLens::WildCard => SignalKind::MemoryHub,
            IdeaLens::Unfinished => SignalKind::Pitfall,
        };
        if let Some(sig) = signals.iter().find(|s| s.kind == preferred_kind).or_else(|| signals.first()) {
            out.push(sig.id.clone());
        }
    }
    out
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryKind, SectionMeta};
    use crate::model::{ThreadState, Workspace};

    fn stub_thread(id: &str, title: &str, kind: ThreadKind, state: ThreadState, updated: i64, report: &str) -> ThreadMeta {
        let workspace = match kind {
            ThreadKind::Code => Workspace::Worktree {
                repo: "loom".into(),
                branch: format!("loom/{id}"),
                base: "main".into(),
                base_oid: None,
            },
            ThreadKind::Research => Workspace::Research,
        };
        ThreadMeta {
            id: id.to_owned(),
            title: title.to_owned(),
            workspace,
            state,
            created: updated,
            updated,
            last_report: report.to_owned(),
            ..ThreadMeta::default()
        }
    }

    #[test]
    fn schema_is_strict_and_covers_four_creative_lenses() {
        let v: serde_json::Value = serde_json::from_str(CONSTELLATION_SCHEMA).expect("valid schema");
        assert_eq!(v["additionalProperties"], false);
        assert_eq!(v["properties"]["ideas"]["maxItems"], 4);
        assert_eq!(v["properties"]["ideas"]["items"]["additionalProperties"], false);
        let lenses: Vec<&str> = v["properties"]["ideas"]["items"]["properties"]["lens"]["enum"]
            .as_array()
            .expect("lens enum")
            .iter()
            .filter_map(|x| x.as_str())
            .collect();
        assert_eq!(lenses, vec!["next_leap", "friction_killer", "wild_card", "unfinished"]);
    }

    #[test]
    fn local_signal_extraction_completes_under_10ms_and_surfaces_all_sources() {
        let dir = std::env::temp_dir().join(format!("loom-constellation-sigs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mem = Memory::new(dir.clone());
        mem.ensure().expect("ensure mem");
        mem.write_hub("coordinator-and-ui.md", "# Coordinator & UI Architecture\n\nUnified centre page and braided Strand tracks.", 1_000)
            .expect("write hub");
        mem.remember_with_meta_and_tier(
            "pitfalls.md",
            "Rune dark SegmentedControl quirk",
            "theme::segmented_kit short-circuits dark mode.",
            MemoryKind::Pitfall,
            SectionMeta { hook: Some("dark segmented control inversion"), ..Default::default() },
            None,
            1_001,
        )
        .expect("write pitfall");
        mem.remember_with_meta_and_tier(
            "decisions.md",
            "Zero-Rex Sign-at-Land",
            "Host signs commit-tree -S on Land.",
            MemoryKind::Decision,
            SectionMeta {
                hook: Some("Sign-at-Land with patch-id carry-forward"),
                rejected_alternatives: &["Write user.email into .git/config".into()],
                source: Some("t-0313"),
                ..Default::default()
            },
            None,
            1_002,
        )
        .expect("write decision");

        let friction = vec![
            FrictionEntry { ts: 100, thread: "t-0370".into(), turn: 2, what: "Concurrent ui_phase3b timing flake".into(), evidence: "Passed 38/38 solo".into() },
            FrictionEntry { ts: 101, thread: "t-0370".into(), turn: 3, what: "Concurrent ui_phase3b timing flake".into(), evidence: "Contention under sibling worktrees".into() },
        ];
        let pipeline = vec![
            PipelineEvent::new("t-0342", TurnPhase::VerificationFix, "auto", 4200, PipelineOutcome::Churn).with_cost(Some(0.41)),
            PipelineEvent::new("t-0342", TurnPhase::VerificationFix, "auto", 3900, PipelineOutcome::Resolved).with_cost(Some(0.42)),
        ];
        let done = |ts| ThreadState::Resolved { at: Some(ts), why: String::new() };
        let threads: Vec<ThreadMeta> = (0..40)
            .map(|i| stub_thread(&format!("t-{i:04}"), &format!("Landed feature arc {i}"), ThreadKind::Code, done(1000 + i), 1000 + i, "Shipped cleanly."))
            .collect();

        let started = std::time::Instant::now();
        let signals = extract_project_signals(Some(&mem), &friction, &pipeline, threads.iter());
        let elapsed = started.elapsed();

        assert!(elapsed.as_millis() < 10, "local ProjectSignal extraction took {:?}, expected <10 ms", elapsed);
        assert!(signals.len() >= 6 && signals.len() <= MAX_SIGNALS, "signals: {signals:?}");
        assert!(signals.iter().any(|s| s.kind == SignalKind::MemoryHub && s.ref_label == "hubs/coordinator-and-ui.md"));
        assert!(signals.iter().any(|s| s.kind == SignalKind::Pitfall && s.ref_label == "pitfalls.md"));
        assert!(signals.iter().any(|s| s.kind == SignalKind::Decision && !s.rejected_alternatives.is_empty()));
        assert!(signals.iter().any(|s| s.kind == SignalKind::Friction && s.ref_label == "friction.jsonl"));
        assert!(signals.iter().any(|s| s.kind == SignalKind::Pipeline && s.ref_label == "pipeline.jsonl"));
        assert!(signals.iter().any(|s| s.kind == SignalKind::RecentArc && s.ref_label == "t-0039"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_duplicate_ideas_preserves_past_thread_lineage_and_validates_signal_ids() {
        let signals = vec![
            ProjectSignal { id: "sig-dec-1".into(), kind: SignalKind::Decision, ref_label: "t-0367".into(), title: "Quiet Core popover".into(), evidence: "4-slot strip".into(), rejected_alternatives: vec![] },
            ProjectSignal { id: "sig-fri-1".into(), kind: SignalKind::Friction, ref_label: "friction.jsonl".into(), title: "Concurrent ui_phase3b flake".into(), evidence: "Solo lock".into(), rejected_alternatives: vec![] },
        ];
        let active_titles = ["Implement dark theme polish"];
        let dismissed = vec!["Add sound effects on merge".to_owned()];

        let candidates = vec![
            // Cites past @t-0367 in BOTH why_now and prompt — MUST NOT be deleted!
            ProactiveIdea {
                id: "idea-1".into(),
                title: "Bring Quiet Core 4-slot rhythm to Review".into(),
                lens: IdeaLens::NextLeap,
                source: "Next Leap".into(),
                hook: "Unify Review strip with t-0367 popover.".into(),
                why_now: "Builds directly on @t-0367's Quiet Core popover to prevent narrow-window wrapping.".into(),
                prompt: "Audit view/review.rs against @t-0367 (view/thread.rs) and extract a floating details popover.".into(),
                signal_ids: vec!["sig-dec-1".into(), "sig-hallucinated".into(), "sig-dec-1".into()],
                is_woven: false,
            },
            // Active thread duplicate — MUST be filtered.
            ProactiveIdea {
                id: "idea-2".into(),
                title: "Implement dark theme polish".into(),
                lens: IdeaLens::Unfinished,
                source: "Unfinished".into(),
                hook: "Duplicate active.".into(),
                why_now: "Already active.".into(),
                prompt: "Duplicate.".into(),
                signal_ids: vec!["sig-fri-1".into()],
                is_woven: false,
            },
            // Dismissed title — MUST be filtered.
            ProactiveIdea {
                id: "idea-3".into(),
                title: "Add sound effects on merge".into(),
                lens: IdeaLens::WildCard,
                source: "Wild Card".into(),
                hook: "Dismissed.".into(),
                why_now: "Dismissed.".into(),
                prompt: "Dismissed.".into(),
                signal_ids: vec!["sig-fri-1".into()],
                is_woven: false,
            },
            // Empty signal_ids — lineage validation infers sig-fri-1 from ref_label/lens.
            ProactiveIdea {
                id: "idea-4".into(),
                title: "Auto-quarantine flaky UI suites behind solo lock".into(),
                lens: IdeaLens::FrictionKiller,
                source: "Friction Killer".into(),
                hook: "Stop concurrent gate flakes.".into(),
                why_now: "friction.jsonl shows concurrent ui_phase3b timing contention after t-0342.".into(),
                prompt: "Route flaky.json UI tests behind solo lock citing t-0342.".into(),
                signal_ids: vec![],
                is_woven: false,
            },
        ];

        let kept = filter_duplicate_ideas(candidates, &active_titles, &dismissed, &signals, &SynthMode::Default, MAX_IDEAS);
        assert_eq!(kept.len(), 2, "past t-NNNN citations must survive; only active/dismissed titles deduped: {kept:?}");
        assert_eq!(kept[0].title, "Bring Quiet Core 4-slot rhythm to Review");
        assert!(kept[0].why_now.contains("@t-0367") && kept[0].prompt.contains("@t-0367"));
        assert_eq!(kept[0].signal_ids, vec!["sig-dec-1".to_owned()], "hallucinated & duplicate signal_ids must be stripped");
        assert_eq!(kept[1].title, "Auto-quarantine flaky UI suites behind solo lock");
        assert_eq!(kept[1].signal_ids, vec!["sig-fri-1".to_owned()], "lineage fallback must bind to valid signal");
    }

    #[test]
    fn weave_crossover_mode_marks_woven_and_preserves_picked_pair_in_signal_ids() {
        let signals = vec![
            ProjectSignal { id: "sig-dec-1".into(), kind: SignalKind::Decision, ref_label: "t-0367".into(), title: "Quiet Core".into(), evidence: "Popover".into(), rejected_alternatives: vec![] },
            ProjectSignal { id: "sig-pip-1".into(), kind: SignalKind::Pipeline, ref_label: "pipeline.jsonl".into(), title: "Verification churn".into(), evidence: "$0.83".into(), rejected_alternatives: vec![] },
        ];
        let mode = SynthMode::WeaveCrossover(["sig-dec-1".into(), "sig-pip-1".into()]);
        let raw = serde_json::json!({
            "ideas": [{
                "title": "Live Cost Spark inside Thread Details Popover",
                "lens": "wild_card",
                "hook": "Surface verification churn inside Details.",
                "why_now": "Combines t-0367 popover with pipeline.jsonl.",
                "prompt": "Add pipeline breakdown row inside thread details popover.",
                "signal_ids": ["sig-dec-1"]
            }]
        });
        let parsed = parse_ideas(&raw, &mode).expect("parse woven");
        let kept = filter_duplicate_ideas(parsed, &[], &[], &signals, &mode, 1);
        assert_eq!(kept.len(), 1);
        assert!(kept[0].is_woven);
        assert_eq!(kept[0].signal_ids, vec!["sig-dec-1".to_owned(), "sig-pip-1".to_owned()]);
    }

    #[test]
    fn cold_start_starter_sparks_always_return_three_actionable_items() {
        let sparks = starter_sparks("NewApp", "Build a fast local note tool", true);
        assert_eq!(sparks.len(), 3);
        assert!(sparks.iter().all(|s| !s.title.is_empty() && !s.hook.is_empty() && !s.prompt.is_empty()));
        assert!(sparks[0].prompt.contains("NewApp"));
        assert!(sparks[0].prompt.contains("Build a fast local note tool"));
    }

    #[test]
    fn outcome_weights_ranks_accepted_above_dismissed_and_preserves_all_lenses() {
        assert!(format_outcome_weights(&[]).is_none());
        let shown_only = vec![IdeaOutcomeEvent {
            ts: 100,
            event: IdeaOutcomeKind::Shown,
            lens: IdeaLens::NextLeap,
            signal_kinds: vec![SignalKind::Pipeline],
            thread: None,
            title: Some("Only shown".into()),
        }];
        assert!(format_outcome_weights(&shown_only).is_none());

        let events = vec![
            IdeaOutcomeEvent { ts: 101, event: IdeaOutcomeKind::Launched, lens: IdeaLens::FrictionKiller, signal_kinds: vec![SignalKind::Pipeline], thread: Some("t-0001".into()), title: Some("Fix gate churn".into()) },
            IdeaOutcomeEvent { ts: 102, event: IdeaOutcomeKind::Landed, lens: IdeaLens::FrictionKiller, signal_kinds: vec![SignalKind::Pipeline], thread: Some("t-0001".into()), title: Some("Fix gate churn".into()) },
            IdeaOutcomeEvent { ts: 103, event: IdeaOutcomeKind::Dismissed, lens: IdeaLens::WildCard, signal_kinds: vec![SignalKind::MemoryHub], thread: None, title: Some("Speculative hub refactor".into()) },
            IdeaOutcomeEvent { ts: 104, event: IdeaOutcomeKind::Dismissed, lens: IdeaLens::WildCard, signal_kinds: vec![SignalKind::MemoryHub], thread: None, title: Some("Another hub idea".into()) },
            IdeaOutcomeEvent { ts: 105, event: IdeaOutcomeKind::Launched, lens: IdeaLens::NextLeap, signal_kinds: vec![SignalKind::RecentArc, SignalKind::Decision], thread: Some("t-0002".into()), title: Some("Follow-up arc".into()) },
        ];
        let summary = format_outcome_weights(&events).expect("non-empty weights");
        assert!(summary.contains("all 4 lenses (next_leap, friction_killer, wild_card, unfinished)"), "{summary}");
        assert!(summary.contains("- pipeline: 1 launched (1 landed), 0 dismissed [prefer]"), "{summary}");
        assert!(summary.contains("- hub: 0 launched, 2 dismissed [de-emphasize]"), "{summary}");
        assert!(summary.find("- pipeline:").unwrap() < summary.find("- hub:").unwrap(), "accepted must rank above dismissed: {summary}");
        assert!(summary.chars().count() <= IDEAS_OUTCOME_WEIGHTS_MAX_CHARS);

        let digest = build_synthesis_digest(&DigestInput {
            slug: "demo",
            signals: &[],
            memory_brief: "",
            plan_text: "",
            dismissed: &[],
            outcome_weights: &summary,
            threads_block: "(none)",
            chat_block: "(none)",
            mode: &SynthMode::Default,
        });
        assert!(digest.contains("## Signal engagement (rolling history)\n"));
        assert!(digest.contains("- pipeline: 1 launched (1 landed), 0 dismissed [prefer]"));
    }
}
