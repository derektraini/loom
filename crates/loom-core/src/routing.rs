//! Pure-Rust local routing calibration loop (Phase 1 of t-0284).
//!
//! Joins persisted thread outcomes (`ThreadMeta`, `UsageRow`, `AdvisorRecord`) into
//! per-`(provider, canonical_model, archetype)` EWMA partitions with a 14-day half-life,
//! excludes git-churn `LoopBudget::Rebase` loops from effort scoring, protects new-model
//! exploration with a 14-day `CatalogDebut` grace window (`routing/catalog_seen.json`), and
//! renders a bounded (`<= 600` chars) `<routing_calibration>` brief for the Coordinator's
//! stable prompt prefix. Zero LLM calls, zero external I/O.

use crate::advisor::{AdvisorRecord, ReviewStatus, Severity};
use crate::autopilot::{AutopilotStage, LoopBudget};
use crate::model::{RoutedBy, StateKind, ThreadKind, ThreadMeta, ThreadState, UsageRow};
use loom_engine::Probe;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// EWMA half-life for historical routing observations (14 days in seconds).
pub const HALF_LIFE_SECS: f64 = 14.0 * 86_400.0;
/// Grace window during which switching cleanly to a newly cataloged model never penalizes the previous default (14 days).
pub const CATALOG_DEBUT_WINDOW_SECS: i64 = 14 * 86_400;
/// Minimum samples in an archetype cell before emitting calibrated effort guidance in `<routing_calibration>`.
pub const MIN_BRIEF_SAMPLES: u32 = 5;
/// Minimum samples for Phase 2 durable effort-rule proposals.
pub const MIN_PROPOSAL_SAMPLES: u32 = 8;
/// Minimum clean user switches within `AFFINITY_WINDOW_SECS` to surface task-specific model affinity.
pub const MIN_AFFINITY_SWITCHES: u32 = 3;
/// Rolling window for counting clean user model switches (30 days).
pub const AFFINITY_WINDOW_SECS: i64 = 30 * 86_400;
/// Retention window for archived model partitions after switching defaults (30 days).
pub const ARCHIVE_RETENTION_SECS: i64 = 30 * 86_400;
/// Threshold beyond which a reactivated archived partition receives 0.25x weight decay (14 days).
pub const ARCHIVE_REACTIVATE_DECAY_SECS: i64 = 14 * 86_400;
/// Hourly `Hub::tick` cadence for pure-Rust routing harvest.
pub const HARVEST_INTERVAL_SECS: i64 = 3_600;
/// Number of newly closed threads that triggers an immediate routing harvest.
pub const HARVEST_CLOSED_THRESHOLD: u32 = 5;
/// Hard upper bound (in Unicode scalar values) on the rendered `<routing_calibration>` block.
pub const CALIBRATION_BRIEF_MAX_CHARS: usize = 600;
/// Cooldown after a user dismisses a routing proposal before the same rule may re-fire (30 days).
pub const PROPOSAL_DISMISS_COOLDOWN_SECS: i64 = 30 * 86_400;
/// Upper bound on user-approved `<routing_rules>` injected alongside `<routing_calibration>`.
pub const ROUTING_RULES_MAX_CHARS: usize = 2_000;
/// Threshold for trivial 1-turn `high` overkill detection (< 45 seconds).
pub const FAST_CLEAN_TURN_MAX_MS: u64 = 45_000;
/// EWMA score at or above which an archetype is flagged as under-routed (prefer higher effort).
pub const EFFORT_UP_THRESHOLD: f64 = 1.2;
/// EWMA score at or below which an archetype is flagged as overkill (prefer lower effort).
pub const EFFORT_DOWN_THRESHOLD: f64 = -1.2;
/// Rework-rate delta between last 10 and prior <=30 observations that triggers fast historical decay.
pub const CAPABILITY_SHIFT_DELTA: f64 = 0.25;

/// Deterministic task archetype derived from [`ThreadKind`], title, and optional prompt snippet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Archetype {
    MechanicalGit,
    UiFrontend,
    MultiFileCore,
    Research,
}

impl Archetype {
    pub const ALL: [Self; 4] = [Self::MultiFileCore, Self::UiFrontend, Self::MechanicalGit, Self::Research];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MechanicalGit => "mechanical-git",
            Self::UiFrontend => "ui-frontend",
            Self::MultiFileCore => "multi-file-core",
            Self::Research => "research",
        }
    }
}

/// Lifecycle status of a `(provider, canonical_model)` calibration partition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartitionStatus {
    /// Collecting initial baseline (`< MIN_BRIEF_SAMPLES` in every archetype).
    #[default]
    WarmingUp,
    /// At least one archetype has `>= MIN_BRIEF_SAMPLES` observations.
    Calibrated,
    /// Previous default model retained for 30 days in case the user switches back.
    Archived,
}

impl PartitionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WarmingUp => "warming_up",
            Self::Calibrated => "calibrated",
            Self::Archived => "archived",
        }
    }
}

/// What triggered a routing harvest pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarvestTrigger {
    Hourly,
    ClosedBatch,
    ModelChanged,
    Manual,
}

/// Classification of any user model/effort switch observed on a thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchKind {
    None,
    EffortUp,
    EffortDown,
    /// Clean switch to a model within its 14-day `CatalogDebut` window (0.0 penalty to prior default).
    CatalogDebut,
    /// Clean switch to an established model without prior failure/rework (0.0 penalty; tracked as affinity).
    CleanModelAffinity,
    /// Model switch after failure, Advisor escalation, or review rework (+2.0 rescue signal on prior model).
    CapabilityRescue,
}

/// Per-provider/model entry in `projects/<slug>/routing/catalog_seen.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CatalogModelEntry {
    /// Unix seconds when first observed after baseline initialization (`0` = pre-existing baseline model).
    pub first_seen: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supported_efforts: Vec<String>,
}

/// Persisted `projects/<slug>/routing/catalog_seen.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CatalogSeen {
    /// Keyed by `"<provider>/<canonical_model>"`.
    pub models: BTreeMap<String, CatalogModelEntry>,
    /// Unix seconds when the baseline catalog was first recorded (`0` = uninitialized).
    #[serde(default)]
    pub initialized_at: i64,
}

impl CatalogSeen {
    /// Sync live [`Probe`] model catalogs into `self`, returning newly debuted model keys.
    ///
    /// On first initialization (`initialized_at == 0`), existing catalog entries are seeded as
    /// baseline models (`first_seen = 0`) so pre-existing models are not falsely treated as debuts.
    pub fn sync_probes(&mut self, probes: &[Probe], now: i64) -> (bool, Vec<String>) {
        let is_initial = self.initialized_at == 0;
        let mut changed = false;
        let mut debuted = Vec::new();
        let mut saw_any = false;
        for probe in probes {
            let prov = canonical_provider(&probe.provider);
            if prov.is_empty() {
                continue;
            }
            for raw_model in probe.models.iter().chain(probe.model_thinking.keys()) {
                let canon = canonical_model_id(raw_model);
                if canon.is_empty() {
                    continue;
                }
                saw_any = true;
                let key = partition_key(&prov, &canon);
                let efforts = probe.model_thinking.get(raw_model).cloned().unwrap_or_default();
                match self.models.get_mut(&key) {
                    Some(entry) => {
                        if !efforts.is_empty() && entry.supported_efforts != efforts {
                            entry.supported_efforts = efforts;
                            changed = true;
                        }
                    }
                    None => {
                        let first_seen = if is_initial { 0 } else { now.max(1) };
                        self.models.insert(key.clone(), CatalogModelEntry { first_seen, supported_efforts: efforts });
                        if !is_initial {
                            debuted.push(key);
                        }
                        changed = true;
                    }
                }
            }
        }
        if is_initial && saw_any {
            self.initialized_at = now.max(1);
            changed = true;
        }
        (changed, debuted)
    }

    /// Record a model debut timestamp explicitly (for tests or manual seeding).
    pub fn record_debut(&mut self, provider: &str, model: &str, first_seen: i64, supported_efforts: Vec<String>) {
        let key = partition_key(&canonical_provider(provider), &canonical_model_id(model));
        if self.initialized_at == 0 {
            self.initialized_at = first_seen.max(1);
        }
        self.models.insert(key, CatalogModelEntry { first_seen, supported_efforts });
    }

    /// True when `(provider, model)` debuted within the 14-day `CatalogDebut` grace window at `at`.
    pub fn is_catalog_debut(&self, provider: &str, model: &str, at: i64) -> bool {
        let key = partition_key(&canonical_provider(provider), &canonical_model_id(model));
        self.models
            .get(&key)
            .is_some_and(|e| e.first_seen > 0 && at >= e.first_seen && at - e.first_seen <= CATALOG_DEBUT_WINDOW_SECS)
    }
}

/// Per-effort breakdown inside an [`ArchetypeCell`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffortCellStats {
    pub samples: u32,
    pub weight_sum: f64,
    pub score_sum: f64,
    pub clean: u32,
    pub rework: u32,
}

impl EffortCellStats {
    pub fn ewma_score(&self) -> f64 {
        if self.weight_sum > 1e-9 { self.score_sum / self.weight_sum } else { 0.0 }
    }
}

/// EWMA counters for one `(provider, canonical_model, archetype)` cell.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchetypeCell {
    pub samples: u32,
    pub weight_sum: f64,
    pub score_sum: f64,
    pub last_ts: i64,
    pub clean_count: u32,
    pub rework_count: u32,
    pub cost_usd_sum: f64,
    pub priced_samples: u32,
    pub turns_sum: u32,
    pub duration_ms_sum: u64,
    pub timed_samples: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub by_effort: BTreeMap<String, EffortCellStats>,
    /// Bounded rolling outcomes (`true` = rework/escalation) for capability-shift fast decay (max 40).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_rework: Vec<bool>,
    /// Timestamps of clean user switches into this `(provider, model, archetype)` (pruned to 30d).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clean_switch_ts: Vec<i64>,
}

impl ArchetypeCell {
    pub fn ewma_score(&self) -> f64 {
        if self.weight_sum > 1e-9 { self.score_sum / self.weight_sum } else { 0.0 }
    }

    pub fn avg_cost_usd(&self) -> Option<f64> {
        (self.priced_samples > 0).then(|| self.cost_usd_sum / f64::from(self.priced_samples))
    }

    pub fn avg_turns(&self) -> Option<f64> {
        (self.samples > 0).then(|| f64::from(self.turns_sum) / f64::from(self.samples))
    }

    /// Dominant effort level observed in this cell (most samples, tie-broken by rank).
    pub fn dominant_effort(&self) -> Option<&str> {
        self.by_effort
            .iter()
            .max_by(|(ea, sa), (eb, sb)| sa.samples.cmp(&sb.samples).then_with(|| effort_rank(ea).cmp(&effort_rank(eb))))
            .map(|(e, _)| e.as_str())
    }

    /// Count clean switches into this cell within `[now - AFFINITY_WINDOW_SECS, now]`.
    pub fn recent_clean_switches(&self, now: i64) -> u32 {
        let cutoff = now.saturating_sub(AFFINITY_WINDOW_SECS);
        self.clean_switch_ts.iter().filter(|&&ts| ts >= cutoff).count() as u32
    }

    /// Apply exponential decay factor `scale` (e.g. `0.5` on capability shift or `0.25` on reactivation).
    pub fn scale_weights(&mut self, scale: f64) {
        self.weight_sum *= scale;
        self.score_sum *= scale;
        for eff in self.by_effort.values_mut() {
            eff.weight_sum *= scale;
            eff.score_sum *= scale;
        }
    }

    /// Record one scored observation, returning `true` if a capability-shift fast decay triggered.
    pub fn record(&mut self, obs: &CellObservation<'_>) -> bool {
        let ts = obs.ts;
        let w = if self.weight_sum == 0.0 {
            self.last_ts = ts;
            1.0
        } else if ts >= self.last_ts {
            let d = decay_factor((ts - self.last_ts) as f64);
            self.scale_weights(d);
            self.last_ts = ts;
            1.0
        } else {
            decay_factor((self.last_ts - ts) as f64)
        };
        self.samples = self.samples.saturating_add(1);
        self.weight_sum += w;
        self.score_sum += w * obs.score;
        if obs.rework {
            self.rework_count = self.rework_count.saturating_add(1);
        } else {
            self.clean_count = self.clean_count.saturating_add(1);
        }
        if let Some(c) = obs.cost_usd.filter(|c| c.is_finite() && *c >= 0.0) {
            self.cost_usd_sum += c;
            self.priced_samples = self.priced_samples.saturating_add(1);
        }
        self.turns_sum = self.turns_sum.saturating_add(obs.turns);
        if let Some(ms) = obs.duration_ms {
            self.duration_ms_sum = self.duration_ms_sum.saturating_add(ms);
            self.timed_samples = self.timed_samples.saturating_add(1);
        }
        if let Some(eff) = obs.effort.and_then(normalize_effort) {
            let e = self.by_effort.entry(eff).or_default();
            e.samples = e.samples.saturating_add(1);
            e.weight_sum += w;
            e.score_sum += w * obs.score;
            if obs.rework {
                e.rework = e.rework.saturating_add(1);
            } else {
                e.clean = e.clean.saturating_add(1);
            }
        }
        self.recent_rework.push(obs.rework);
        if self.recent_rework.len() > 40 {
            let drop_n = self.recent_rework.len() - 40;
            self.recent_rework.drain(..drop_n);
        }
        // Regime-shift detector: compare last 10 observations vs prior baseline (up to 30).
        if self.recent_rework.len() >= 20 {
            let split = self.recent_rework.len() - 10;
            let prior = &self.recent_rework[..split];
            let recent = &self.recent_rework[split..];
            let r_prior = prior.iter().filter(|&&b| b).count() as f64 / prior.len() as f64;
            let r_recent = recent.iter().filter(|&&b| b).count() as f64 / recent.len() as f64;
            if (r_recent - r_prior).abs() > CAPABILITY_SHIFT_DELTA {
                let keep = recent.to_vec();
                self.scale_weights(0.5);
                self.recent_rework = keep;
                return true;
            }
        }
        false
    }

    pub fn record_clean_switch(&mut self, ts: i64, now: i64) {
        self.clean_switch_ts.push(ts);
        let cutoff = now.saturating_sub(AFFINITY_WINDOW_SECS);
        self.clean_switch_ts.retain(|&t| t >= cutoff);
    }
}

/// One scored observation fed into [`ArchetypeCell::record`].
#[derive(Clone, Copy, Debug)]
pub struct CellObservation<'a> {
    pub score: f64,
    pub effort: Option<&'a str>,
    pub rework: bool,
    pub cost_usd: Option<f64>,
    pub turns: u32,
    pub duration_ms: Option<u64>,
    pub ts: i64,
}

/// Calibration partition for one `(provider, canonical_model)` pair.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelPartition {
    pub provider: String,
    pub model: String,
    pub status: PartitionStatus,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<i64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cells: BTreeMap<Archetype, ArchetypeCell>,
}

impl ModelPartition {
    pub fn new(provider: String, model: String, now: i64) -> Self {
        Self {
            provider,
            model,
            status: PartitionStatus::WarmingUp,
            created_at: now,
            updated_at: now,
            archived_at: None,
            cells: BTreeMap::new(),
        }
    }

    pub fn total_samples(&self) -> u32 {
        self.cells.values().map(|c| c.samples).sum()
    }

    pub fn refresh_status(&mut self) {
        if self.status == PartitionStatus::Archived {
            return;
        }
        self.status = if self.cells.values().any(|c| c.samples >= MIN_BRIEF_SAMPLES) {
            PartitionStatus::Calibrated
        } else {
            PartitionStatus::WarmingUp
        };
    }
}

/// Marker recording that a closed thread was already harvested at `turns`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarvestedMarker {
    pub ts: i64,
    pub turns: u32,
}

/// Persisted `projects/<slug>/routing/stats.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoutingStats {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_partition: Option<String>,
    pub last_harvested: i64,
    #[serde(default)]
    pub paused: bool,
    /// Per-`(provider, canonical_model)` partitions keyed by `"<provider>/<canonical_model>"`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub partitions: BTreeMap<String, ModelPartition>,
    /// Thread IDs already harvested, preventing double-counting across hourly ticks.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub harvested: BTreeMap<String, HarvestedMarker>,
    /// Cached `<routing_calibration>` brief frozen between harvest windows for prompt-cache stability.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cached_brief: String,
    /// Dismissed proposal rule keys mapped to the unix timestamp when their 30-day cooldown expires.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dismissed_until: BTreeMap<String, i64>,
    /// Proposal rule keys currently surfaced as an open or applied card (prevents duplicate cards).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub proposed_at: BTreeMap<String, i64>,
}

/// Append-only audit entry persisted in `projects/<slug>/routing/log.jsonl`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoutingLogEntry {
    pub ts: i64,
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<HarvestTrigger>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archetype: Option<Archetype>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Inputs for scoring one thread in the pure-Rust harvester.
pub struct ThreadInput<'a> {
    pub thread: &'a ThreadMeta,
    pub usage_rows: &'a [UsageRow],
    pub advisor: Option<&'a AdvisorRecord>,
    pub prompt_snippet: Option<&'a str>,
}

/// Deterministic signal computed for a single thread.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadSignal {
    pub thread_id: String,
    pub archetype: Archetype,
    pub provider: String,
    pub initial_model: String,
    pub initial_effort: Option<String>,
    pub final_model: String,
    pub final_effort: Option<String>,
    pub switch_kind: SwitchKind,
    /// Target model partition receiving the EWMA score (`final_model` on clean switch, else `initial_model`).
    pub target_model: String,
    /// Net score in `[-3.0, 4.0]` (`< 0` overkill, `> 0` under-routed).
    pub score: f64,
    /// True when thread exhibited review rework, Advisor escalation, or upward override.
    pub rework: bool,
    pub cost_usd: Option<f64>,
    pub turns: u32,
    pub duration_ms: Option<u64>,
    pub ts: i64,
}

/// Per-archetype summary exposed for Phase 2 Settings Inspector and Proposal evaluation.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ArchetypeSummary {
    pub archetype: Archetype,
    pub samples: u32,
    pub ewma_score: f64,
    pub clean_count: u32,
    pub rework_count: u32,
    pub dominant_effort: Option<String>,
    pub avg_cost_usd: Option<f64>,
    pub recent_clean_switches: u32,
}

/// Per-model summary exposed for Phase 2 Settings > Routing Inspector.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModelSummary {
    pub provider: String,
    pub model: String,
    pub status: PartitionStatus,
    pub total_samples: u32,
    pub active: bool,
    pub archetypes: Vec<ArchetypeSummary>,
}

/// High-confidence effort-bias candidate (for `<routing_calibration>` and Phase 2 Proposals).
#[derive(Clone, Debug, PartialEq)]
pub struct EffortBiasSignal {
    pub provider: String,
    pub model: String,
    pub archetype: Archetype,
    pub from_effort: String,
    pub suggested_effort: String,
    pub samples: u32,
    pub ewma_score: f64,
    pub rework_count: u32,
    pub clean_count: u32,
}

/// Repeated clean user switches toward a specific model for an archetype (Phase 1 brief + Phase 2 Proposals).
#[derive(Clone, Debug, PartialEq)]
pub struct ModelAffinitySignal {
    pub provider: String,
    pub model: String,
    pub archetype: Archetype,
    pub clean_switches: u32,
}

/// Normalize a provider ID (`"Pi "` -> `"pi"`).
pub fn canonical_provider(provider: &str) -> String {
    provider.trim().to_ascii_lowercase()
}

/// Canonicalize a provider-qualified model ID or Loom alias into a stable bucket key.
///
/// Examples:
/// - `"google/gemini-4-argon"` and `"gemini-4-argon"` -> `"gemini-4-argon"`
/// - `"amazon-bedrock/anthropic.claude-opus-5-5"`, `"anthropic.claude-opus-5-5"`, and `"opus"` -> `"claude-opus-5-5"`
/// - `"google/gemini-4-argon:high"` -> `"gemini-4-argon"`
pub fn canonical_model_id(model: &str) -> String {
    let mut id = crate::advisor::canonical_model(model);
    for prefix in ["google.", "openai."] {
        if let Some(rest) = id.strip_prefix(prefix) {
            id = rest.to_owned();
            break;
        }
    }
    if let Some((base, suffix)) = id.rsplit_once(':')
        && matches!(suffix, "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max")
    {
        id = base.to_owned();
    }
    id
}

/// Partition key `"<canonical_provider>/<canonical_model>"`.
pub fn partition_key(provider: &str, canonical_model: &str) -> String {
    format!("{provider}/{canonical_model}")
}

/// Normalize an effort string (`" High "` -> `Some("high")`, `""` -> `None`).
pub fn normalize_effort(effort: &str) -> Option<String> {
    let s = effort.trim().to_ascii_lowercase();
    (!s.is_empty()).then_some(s)
}

/// Canonical ordering rank for effort levels.
pub fn effort_rank(effort: &str) -> u8 {
    match effort.trim().to_ascii_lowercase().as_str() {
        "off" => 0,
        "minimal" => 1,
        "low" => 2,
        "medium" => 3,
        "high" => 4,
        "xhigh" => 5,
        "max" => 6,
        _ => 3,
    }
}

/// Next higher effort step for under-routed hints (never escalates to `max` automatically).
pub fn step_effort_up(effort: &str) -> &'static str {
    match effort.trim().to_ascii_lowercase().as_str() {
        "off" | "minimal" => "low",
        "low" => "medium",
        _ => "high",
    }
}

/// Next lower effort step for overkill hints.
pub fn step_effort_down(effort: &str) -> &'static str {
    match effort.trim().to_ascii_lowercase().as_str() {
        "max" | "xhigh" | "high" => "medium",
        _ => "low",
    }
}

/// Exponential decay factor `0.5^(dt_secs / HALF_LIFE_SECS)`.
pub fn decay_factor(dt_secs: f64) -> f64 {
    if dt_secs <= 0.0 { 1.0 } else { 0.5_f64.powf(dt_secs / HALF_LIFE_SECS) }
}

/// True when `needle` appears in ASCII-lowercased `haystack` at non-alphanumeric word boundaries.
fn has_word(haystack: &str, needle: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() || nb.len() > hb.len() {
        return false;
    }
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(needle) {
        let i = start + rel;
        let end = i + nb.len();
        let left_ok = i == 0 || !hb[i - 1].is_ascii_alphanumeric();
        let right_ok = end == hb.len() || !hb[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = i + 1;
    }
    false
}

/// Deterministically classify a thread into one of four [`Archetype`] buckets.
pub fn classify_archetype(kind: ThreadKind, title: &str, prompt_snippet: Option<&str>) -> Archetype {
    if kind == ThreadKind::Research {
        return Archetype::Research;
    }
    let mut hay = title.to_ascii_lowercase();
    if let Some(p) = prompt_snippet {
        let clipped: String = p.chars().take(400).collect();
        hay.push(' ');
        hay.push_str(&clipped.to_ascii_lowercase());
    }
    const MECH_PHRASES: &[&str] = &[
        "rebase", "git cleanup", "merge conflict", "cherry-pick", "cherry pick", "gitignore",
        "re-sign", "resign", "bad git email", "dead code", "fix clippy", "version bump",
    ];
    const MECH_WORDS: &[&str] = &["typo", "typos", "rename", "renames", "fmt", "format", "formatting", "lint", "clippy", "chore", "sweep"];
    if MECH_PHRASES.iter().any(|p| hay.contains(p)) || MECH_WORDS.iter().any(|w| has_word(&hay, w)) {
        return Archetype::MechanicalGit;
    }
    const UI_PHRASES: &[&str] = &[
        "crates/loom-app", "loom-playground", "what's new", "whats new", "visual-first",
        "front-end", "frontend", "view/", "dark mode", "light mode", "popover", "sidebar",
        "composer", "onboarding", "tooltip", "settings", "overflow", "truncat",
    ];
    const UI_WORDS: &[&str] = &[
        "ui", "ux", "css", "html", "scene", "scenes", "modal", "sheet", "toast", "theme",
        "layout", "button", "icon", "font", "animation", "card", "pill", "badge", "scroll",
        "playground", "prototype",
    ];
    if UI_PHRASES.iter().any(|p| hay.contains(p)) || UI_WORDS.iter().any(|w| has_word(&hay, w)) {
        return Archetype::UiFrontend;
    }
    Archetype::MultiFileCore
}

/// True when a thread is closed/landed and has at least one turn suitable for routing harvest.
///
/// Open `Failed` / `Stopped` / `CircuitTripped` threads are intentionally excluded until closed
/// (`Resolved` or landed) so resuming them later never prematurely scores or double-counts them.
pub fn is_harvest_eligible(thread: &ThreadMeta, usage_rows: &[UsageRow]) -> bool {
    let has_activity = thread.turns > 0 || !usage_rows.is_empty();
    if !has_activity {
        return false;
    }
    thread.state.kind() == StateKind::Resolved || crate::usage::is_landed_code_thread(thread)
}

/// Extract the deterministic [`ThreadSignal`] for one thread.
///
/// Key invariants enforced here:
/// - `LoopBudget::Rebase` (`autopilot_state.rebase_loops` and rebase circuit trips) contributes `0.0`.
/// - Clean switches to a model within its 14-day `CatalogDebut` window contribute `0.0` and never
///   penalize the previous default model.
/// - Pre-turn-1 user switches still preserve Coordinator provenance via `ThreadMeta.initial_route`.
struct ResolvedRoute {
    provider: String,
    initial_model: String,
    initial_effort: Option<String>,
    final_model: String,
    final_effort: Option<String>,
}

fn resolve_initial_and_final_route(
    t: &ThreadMeta,
    first_row: Option<&UsageRow>,
    last_row: Option<&UsageRow>,
) -> Option<ResolvedRoute> {
    let (raw_prov, raw_init_model, raw_init_effort) = if let Some(ir) = &t.initial_route {
        (ir.provider.as_str(), ir.model.as_str(), ir.effort.as_str())
    } else if let Some(r) = first_row {
        (r.provider.as_str(), r.model.as_str(), r.effort.as_deref().unwrap_or(&t.effort))
    } else {
        (t.provider.as_str(), t.model.as_str(), t.effort.as_str())
    };
    let provider = canonical_provider(if raw_prov.is_empty() { &t.provider } else { raw_prov });
    let initial_model = canonical_model_id(raw_init_model);
    if provider.is_empty() || initial_model.is_empty() {
        return None;
    }
    let initial_effort = normalize_effort(raw_init_effort);
    let final_model_raw = if !t.model.is_empty() { t.model.as_str() } else { last_row.map_or("", |r| r.model.as_str()) };
    let final_model = {
        let m = canonical_model_id(final_model_raw);
        if m.is_empty() { initial_model.clone() } else { m }
    };
    let final_effort = normalize_effort(&t.effort).or_else(|| last_row.and_then(|r| r.effort.as_deref()).and_then(normalize_effort));
    Some(ResolvedRoute { provider, initial_model, initial_effort, final_model, final_effort })
}

struct SwitchParams<'a> {
    user_switched: bool,
    had_failure_or_rework: bool,
    provider: &'a str,
    initial_model: &'a str,
    final_model: &'a str,
    initial_effort: Option<&'a str>,
    final_effort: Option<&'a str>,
    ts: i64,
}

fn classify_switch_kind(p: &SwitchParams<'_>, catalog: &CatalogSeen) -> SwitchKind {
    if p.user_switched && p.final_model != p.initial_model {
        if p.had_failure_or_rework {
            SwitchKind::CapabilityRescue
        } else if catalog.is_catalog_debut(p.provider, p.final_model, p.ts) {
            SwitchKind::CatalogDebut
        } else {
            SwitchKind::CleanModelAffinity
        }
    } else if p.user_switched && p.final_model == p.initial_model && p.final_effort != p.initial_effort {
        match (p.initial_effort, p.final_effort) {
            (Some(a), Some(b)) if effort_rank(b) > effort_rank(a) => SwitchKind::EffortUp,
            (Some(a), Some(b)) if effort_rank(b) < effort_rank(a) => SwitchKind::EffortDown,
            _ => SwitchKind::None,
        }
    } else {
        SwitchKind::None
    }
}

fn compute_thread_score(
    t: &ThreadMeta,
    switch_kind: SwitchKind,
    active_effort: Option<&str>,
    has_advisor_escalation: bool,
    duration_ms: Option<u64>,
) -> f64 {
    let review_circuit = t.autopilot_state.stage == AutopilotStage::CircuitTripped
        && t.autopilot_state.tripped_budget == Some(LoopBudget::Review);
    let has_review_rework = t.autopilot_state.loops >= 2 || review_circuit;
    let had_failure_or_rework = matches!(t.state, ThreadState::Failed { .. }) || has_review_rework || has_advisor_escalation;
    let is_high_effort = matches!(active_effort, Some("high" | "xhigh" | "max"));
    let fast_clean = is_high_effort
        && t.turns == 1
        && !had_failure_or_rework
        && !matches!(t.state, ThreadState::Stopped { .. })
        && switch_kind != SwitchKind::EffortUp
        && duration_ms.map_or(t.work_secs > 0 && t.work_secs < 45, |ms| ms < FAST_CLEAN_TURN_MAX_MS);
    let mut score: f64 = match switch_kind {
        SwitchKind::EffortUp => 2.5,
        SwitchKind::EffortDown => -2.5,
        SwitchKind::CapabilityRescue => 2.0,
        SwitchKind::CatalogDebut | SwitchKind::CleanModelAffinity | SwitchKind::None => 0.0,
    };
    if has_advisor_escalation {
        score += if is_high_effort { 0.5 } else { 1.5 };
    }
    if has_review_rework {
        score += 1.5;
    }
    if fast_clean {
        score -= 1.0;
    }
    score.clamp(-3.0, 4.0)
}

pub fn score_thread(input: &ThreadInput<'_>, catalog: &CatalogSeen) -> Option<ThreadSignal> {
    let t = input.thread;
    let route = resolve_initial_and_final_route(t, input.usage_rows.first(), input.usage_rows.last())?;
    let archetype = classify_archetype(t.kind(), &t.title, input.prompt_snippet);
    let ts = input.usage_rows.last().map(|r| r.ts).unwrap_or(t.updated).max(t.created);
    let review_circuit = t.autopilot_state.stage == AutopilotStage::CircuitTripped
        && t.autopilot_state.tripped_budget == Some(LoopBudget::Review);
    let has_review_rework = t.autopilot_state.loops >= 2 || review_circuit;
    let has_advisor_escalation = input.advisor.is_some_and(|a| {
        a.status == ReviewStatus::Done && (a.escalated > 0 || a.findings.iter().any(|f| f.severity == Severity::Blocker))
    });
    let had_failure_or_rework = matches!(t.state, ThreadState::Failed { .. }) || has_review_rework || has_advisor_escalation;
    let user_switched = t.routed_by == RoutedBy::User || input.usage_rows.iter().any(|r| r.routed_by == Some(RoutedBy::User));
    let switch_kind = classify_switch_kind(
        &SwitchParams {
            user_switched,
            had_failure_or_rework,
            provider: &route.provider,
            initial_model: &route.initial_model,
            final_model: &route.final_model,
            initial_effort: route.initial_effort.as_deref(),
            final_effort: route.final_effort.as_deref(),
            ts,
        },
        catalog,
    );
    let is_clean_model_switch = matches!(switch_kind, SwitchKind::CatalogDebut | SwitchKind::CleanModelAffinity);
    let active_effort = if is_clean_model_switch { route.final_effort.as_deref() } else { route.initial_effort.as_deref() };
    let (cost_usd, duration_ms) = aggregate_usage(input.usage_rows);
    let score = compute_thread_score(t, switch_kind, active_effort, has_advisor_escalation, duration_ms);
    let target_model = if is_clean_model_switch { route.final_model.clone() } else { route.initial_model.clone() };
    let rework = has_review_rework || has_advisor_escalation || matches!(switch_kind, SwitchKind::EffortUp | SwitchKind::CapabilityRescue);
    Some(ThreadSignal {
        thread_id: t.id.clone(),
        archetype,
        provider: route.provider,
        initial_model: route.initial_model,
        initial_effort: route.initial_effort,
        final_model: route.final_model,
        final_effort: route.final_effort,
        switch_kind,
        target_model,
        score,
        rework,
        cost_usd,
        turns: t.turns.max(input.usage_rows.len() as u32),
        duration_ms,
        ts,
    })
}

fn aggregate_usage(rows: &[UsageRow]) -> (Option<f64>, Option<u64>) {
    let mut cost: Option<f64> = None;
    let mut dur: Option<u64> = None;
    for r in rows {
        if let Some(c) = r.cost_usd.filter(|c| c.is_finite() && *c >= 0.0) {
            cost = Some(cost.unwrap_or(0.0) + c);
        }
        if let Some(ms) = r.duration_ms {
            dur = Some(dur.unwrap_or(0).saturating_add(ms));
        }
    }
    (cost, dur)
}

impl RoutingStats {
    /// Ensure `(provider, model)` is the active partition. Switching defaults archives the
    /// previous partition (retained 30 days) and opens a clean `WarmingUp` partition for any
    /// unseen model (or reactivates a <30d archive, applying 0.25x decay if archived >14d).
    /// Returns `true` when the active partition changed.
    pub fn ensure_active_partition(&mut self, provider: &str, model: &str, now: i64) -> (bool, Vec<RoutingLogEntry>) {
        let prov = canonical_provider(provider);
        let canon = canonical_model_id(model);
        let mut logs = Vec::new();
        if prov.is_empty() || canon.is_empty() {
            return (false, logs);
        }
        let key = partition_key(&prov, &canon);
        let changed = self.active_partition.as_deref() != Some(key.as_str());

        if changed {
            if let Some(prev_key) = self.active_partition.take()
                && let Some(prev) = self.partitions.get_mut(&prev_key)
            {
                prev.status = PartitionStatus::Archived;
                prev.archived_at = Some(now);
                prev.updated_at = now;
            }
            let reactivated = match self.partitions.get_mut(&key) {
                Some(existing) => {
                    let archived_age = existing.archived_at.map(|a| (now - a).max(0)).unwrap_or(0);
                    if existing.status == PartitionStatus::Archived && archived_age > ARCHIVE_RETENTION_SECS {
                        *existing = ModelPartition::new(prov.clone(), canon.clone(), now);
                        "reset_expired_archive"
                    } else {
                        if existing.status == PartitionStatus::Archived && archived_age > ARCHIVE_REACTIVATE_DECAY_SECS {
                            for cell in existing.cells.values_mut() {
                                cell.scale_weights(0.25);
                            }
                        }
                        existing.status = PartitionStatus::WarmingUp;
                        existing.archived_at = None;
                        existing.updated_at = now;
                        existing.refresh_status();
                        "reactivated_archive"
                    }
                }
                None => {
                    self.partitions.insert(key.clone(), ModelPartition::new(prov.clone(), canon.clone(), now));
                    "new_warming_up"
                }
            };
            self.active_partition = Some(key.clone());
            logs.push(RoutingLogEntry {
                ts: now,
                event: "partition_activated".into(),
                trigger: Some(HarvestTrigger::ModelChanged),
                partition: Some(key),
                archetype: None,
                thread: None,
                detail: Some(reactivated.into()),
            });
        } else {
            self.partitions.entry(key).or_insert_with(|| ModelPartition::new(prov, canon, now));
        }

        // Prune archived partitions older than 30 days.
        self.partitions.retain(|_, p| {
            p.status != PartitionStatus::Archived
                || p.archived_at.is_none_or(|a| (now - a).max(0) <= ARCHIVE_RETENTION_SECS)
        });
        (changed, logs)
    }

    /// Observe one thread into `self` if it is eligible and not already harvested at its current turn count.
    pub fn observe_thread(
        &mut self,
        input: &ThreadInput<'_>,
        catalog: &CatalogSeen,
        now: i64,
    ) -> (Option<ThreadSignal>, Vec<RoutingLogEntry>) {
        if self.paused || !is_harvest_eligible(input.thread, input.usage_rows) || self.harvested.contains_key(&input.thread.id) {
            return (None, Vec::new());
        }
        let turns = input.thread.turns.max(input.usage_rows.len() as u32);
        let Some(sig) = score_thread(input, catalog) else {
            return (None, Vec::new());
        };
        let key = partition_key(&sig.provider, &sig.target_model);
        let is_active = self.active_partition.as_deref() == Some(key.as_str());
        let part = self.partitions.entry(key.clone()).or_insert_with(|| {
            let mut p = ModelPartition::new(sig.provider.clone(), sig.target_model.clone(), now);
            if !is_active && self.active_partition.is_some() {
                p.status = PartitionStatus::WarmingUp;
            }
            p
        });
        part.updated_at = now;
        let cell = part.cells.entry(sig.archetype).or_default();
        let obs_effort = match sig.switch_kind {
            SwitchKind::CatalogDebut | SwitchKind::CleanModelAffinity => sig.final_effort.as_deref(),
            SwitchKind::None | SwitchKind::EffortUp | SwitchKind::EffortDown | SwitchKind::CapabilityRescue => sig.initial_effort.as_deref(),
        };
        let shifted = cell.record(&CellObservation {
            score: sig.score,
            effort: obs_effort,
            rework: sig.rework,
            cost_usd: sig.cost_usd,
            turns: sig.turns,
            duration_ms: sig.duration_ms,
            ts: sig.ts,
        });
        let mut logs = Vec::new();
        if matches!(sig.switch_kind, SwitchKind::CatalogDebut | SwitchKind::CleanModelAffinity) {
            cell.record_clean_switch(sig.ts, now);
            let event = if sig.switch_kind == SwitchKind::CatalogDebut { "catalog_debut_switch" } else { "clean_model_switch" };
            logs.push(RoutingLogEntry {
                ts: now,
                event: event.into(),
                trigger: None,
                partition: Some(key.clone()),
                archetype: Some(sig.archetype),
                thread: Some(sig.thread_id.clone()),
                detail: Some(format!("{} -> {} (0.0 penalty to prior default)", sig.initial_model, sig.final_model)),
            });
        }
        if shifted {
            logs.push(RoutingLogEntry {
                ts: now,
                event: "capability_shift_decay".into(),
                trigger: None,
                partition: Some(key),
                archetype: Some(sig.archetype),
                thread: Some(sig.thread_id.clone()),
                detail: Some("rolling 10-thread rework rate shifted >25pp; halved historical EWMA weights".into()),
            });
        }
        part.refresh_status();
        self.harvested.insert(sig.thread_id.clone(), HarvestedMarker { ts: now, turns });
        (Some(sig), logs)
    }

    /// Clear calibration data for one `(provider, model)` partition (ready for Phase 2 Settings Reset).
    pub fn reset_model(&mut self, provider: &str, model: &str, now: i64) {
        let prov = canonical_provider(provider);
        let canon = canonical_model_id(model);
        let key = partition_key(&prov, &canon);
        if self.active_partition.as_deref() == Some(key.as_str()) {
            self.partitions.insert(key, ModelPartition::new(prov.clone(), canon.clone(), now));
        } else {
            self.partitions.remove(&key);
        }
        self.cached_brief = format_calibration_brief(self, &prov, &canon, now);
    }

    /// Summaries of every tracked model partition (for Phase 2 Settings > Routing Inspector).
    pub fn model_summaries(&self, active_provider: &str, active_model: &str, now: i64) -> Vec<ModelSummary> {
        let active_key = partition_key(&canonical_provider(active_provider), &canonical_model_id(active_model));
        self.partitions
            .iter()
            .map(|(k, p)| ModelSummary {
                provider: p.provider.clone(),
                model: p.model.clone(),
                status: p.status,
                total_samples: p.total_samples(),
                active: *k == active_key,
                archetypes: p
                    .cells
                    .iter()
                    .map(|(&arch, c)| ArchetypeSummary {
                        archetype: arch,
                        samples: c.samples,
                        ewma_score: c.ewma_score(),
                        clean_count: c.clean_count,
                        rework_count: c.rework_count,
                        dominant_effort: c.dominant_effort().map(str::to_owned),
                        avg_cost_usd: c.avg_cost_usd(),
                        recent_clean_switches: c.recent_clean_switches(now),
                    })
                    .collect(),
            })
            .collect()
    }

    /// Actionable effort-bias signals for `(provider, model)` meeting `min_samples`.
    pub fn effort_bias_signals(&self, provider: &str, model: &str, min_samples: u32) -> Vec<EffortBiasSignal> {
        let prov = canonical_provider(provider);
        let canon = canonical_model_id(model);
        let Some(part) = self.partitions.get(&partition_key(&prov, &canon)) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (&archetype, cell) in &part.cells {
            if cell.samples < min_samples {
                continue;
            }
            let score = cell.ewma_score();
            let from_effort = cell.dominant_effort().unwrap_or("medium").to_owned();
            let suggested = if score >= EFFORT_UP_THRESHOLD {
                step_effort_up(&from_effort)
            } else if score <= EFFORT_DOWN_THRESHOLD {
                step_effort_down(&from_effort)
            } else {
                continue;
            };
            if suggested == from_effort {
                continue;
            }
            out.push(EffortBiasSignal {
                provider: prov.clone(),
                model: canon.clone(),
                archetype,
                from_effort,
                suggested_effort: suggested.to_owned(),
                samples: cell.samples,
                ewma_score: score,
                rework_count: cell.rework_count,
                clean_count: cell.clean_count,
            });
        }
        out.sort_by(|a, b| b.ewma_score.abs().total_cmp(&a.ewma_score.abs()).then(a.archetype.cmp(&b.archetype)));
        out
    }

    /// Clean task-specific model-adoption signals (`>= min_switches` in 30d to a non-default model).
    pub fn model_affinity_signals(
        &self,
        active_provider: &str,
        active_model: &str,
        now: i64,
        min_switches: u32,
    ) -> Vec<ModelAffinitySignal> {
        let active_key = partition_key(&canonical_provider(active_provider), &canonical_model_id(active_model));
        let mut out = Vec::new();
        for (k, part) in &self.partitions {
            if *k == active_key {
                continue;
            }
            for (&archetype, cell) in &part.cells {
                let n = cell.recent_clean_switches(now);
                if n >= min_switches {
                    out.push(ModelAffinitySignal {
                        provider: part.provider.clone(),
                        model: part.model.clone(),
                        archetype,
                        clean_switches: n,
                    });
                }
            }
        }
        out.sort_by(|a, b| b.clean_switches.cmp(&a.clean_switches).then(a.archetype.cmp(&b.archetype)));
        out
    }
}

fn xml_attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn clip_chars(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        return s.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Format a deterministic, timestamp-free `<routing_calibration>` block guaranteed `<= 600` chars.
///
/// Returns an empty string when calibration is paused or no partitions have been initialized yet.
fn build_calibration_lines(
    stats: &RoutingStats,
    prov: &str,
    canon: &str,
    part: Option<&ModelPartition>,
    affinities: &[ModelAffinitySignal],
) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let calibrated = part.is_some_and(|p| p.status == PartitionStatus::Calibrated);
    if !calibrated {
        let total = part.map_or(0, ModelPartition::total_samples);
        lines.push(format!("- Collecting baseline ({}/{} threads); use default effort routing.", total.min(MIN_BRIEF_SAMPLES), MIN_BRIEF_SAMPLES));
    } else if let Some(p) = part {
        let biases = stats.effort_bias_signals(prov, canon, MIN_BRIEF_SAMPLES);
        for b in &biases {
            let dir = if b.ewma_score >= EFFORT_UP_THRESHOLD { "under-routed" } else { "overkill" };
            lines.push(format!("- {}: {} {} ({:+.1}, {}/{} rework); prefer {}.", b.archetype.as_str(), b.from_effort, dir, b.ewma_score, b.rework_count, b.samples, b.suggested_effort));
        }
        for (&arch, cell) in &p.cells {
            if cell.samples < MIN_BRIEF_SAMPLES || biases.iter().any(|b| b.archetype == arch) {
                continue;
            }
            let eff = cell.dominant_effort().unwrap_or("medium");
            let cost = cell.avg_cost_usd().map(|c| format!(", avg ${c:.2}")).unwrap_or_default();
            lines.push(format!("- {}: {} clean ({}/{}{}).", arch.as_str(), eff, cell.clean_count, cell.samples, cost));
        }
    }
    for aff in affinities {
        lines.push(format!("- {}: user picked {} cleanly ({}x); match when fitting.", aff.archetype.as_str(), xml_text(&clip_chars(&aff.model, 40)), aff.clean_switches));
    }
    lines
}

pub fn format_calibration_brief(stats: &RoutingStats, provider: &str, model: &str, now: i64) -> String {
    if stats.paused || stats.partitions.is_empty() {
        return String::new();
    }
    let prov = canonical_provider(provider);
    let canon = canonical_model_id(model);
    if prov.is_empty() || canon.is_empty() {
        return String::new();
    }
    let part = stats.partitions.get(&partition_key(&prov, &canon));
    let total = part.map_or(0, ModelPartition::total_samples);
    let affinities = stats.model_affinity_signals(&prov, &canon, now, MIN_AFFINITY_SWITCHES);
    if total == 0 && affinities.is_empty() && stats.partitions.len() <= 1 && stats.harvested.is_empty() {
        return String::new();
    }

    let calibrated = part.is_some_and(|p| p.status == PartitionStatus::Calibrated);
    let model_attr = xml_attr(&clip_chars(&canon, 64));
    let open = if calibrated {
        format!("<routing_calibration model=\"{model_attr}\">\n")
    } else {
        format!("<routing_calibration model=\"{model_attr}\" status=\"warming_up\">\n")
    };
    let close = "</routing_calibration>";
    let overhead = open.chars().count() + close.chars().count();
    if overhead >= CALIBRATION_BRIEF_MAX_CHARS {
        return String::new();
    }
    let mut budget = CALIBRATION_BRIEF_MAX_CHARS - overhead;
    let mut body = String::new();
    for raw in build_calibration_lines(stats, &prov, &canon, part, &affinities) {
        let line = format!("{}\n", xml_text(&raw));
        let len = line.chars().count();
        if len <= budget {
            body.push_str(&line);
            budget -= len;
        } else if body.is_empty() && budget > 4 {
            body.push_str(&clip_chars(&xml_text(&raw), budget - 1));
            body.push('\n');
            break;
        }
    }
    if body.is_empty() {
        return String::new();
    }
    let out = format!("{open}{body}{close}");
    debug_assert!(out.chars().count() <= CALIBRATION_BRIEF_MAX_CHARS);
    out
}

/// A calm, high-confidence routing rule candidate ready to surface as `ConvBody::RoutingProposal`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutingProposalCandidate {
    pub rule_key: String,
    pub kind: String,
    pub evidence: String,
    pub summary: String,
    pub rule_line: String,
}

/// Live snapshot sent to `loom-app` for Settings > Workflow > Routing calibration.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct RoutingInspectorView {
    pub paused: bool,
    pub calibration_brief: String,
    pub models: Vec<ModelSummary>,
    pub rules: String,
    pub rules_history: usize,
}

/// Visual tone for an advisory, non-binding Constellation Inspector routing hint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdvisoryTone {
    Warning,
    Clean,
    Affinity,
    WarmingUp,
}

/// Advisory, non-binding per-archetype `(provider, model)` hint derived from `<routing_calibration>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdeaRoutingHint {
    pub archetype: Archetype,
    pub provider: String,
    pub model: String,
    pub badge: String,
    pub note: String,
    pub tone: AdvisoryTone,
}

/// Derive a non-binding advisory routing hint for a Constellation Idea from live `<routing_calibration>`
/// EWMA summaries. Returns `None` when calibration is paused or no model partitions exist yet.
pub fn advisory_hint_for_idea(view: &RoutingInspectorView, kind: ThreadKind, title: &str, prompt: &str) -> Option<IdeaRoutingHint> {
    if view.paused || view.models.is_empty() { return None; }
    let archetype = classify_archetype(kind, title, Some(prompt));
    let active = view.models.iter().find(|m| m.active).or_else(|| view.models.first())?;
    let arch_str = archetype.as_str();
    let active_cell = active.archetypes.iter().find(|a| a.archetype == archetype);

    if let Some(cell) = active_cell.filter(|c| c.samples >= MIN_BRIEF_SAMPLES) {
        let eff = cell.dominant_effort.as_deref().unwrap_or("medium");
        let (badge, note, tone) = if cell.ewma_score >= EFFORT_UP_THRESHOLD {
            (format!("{arch_str} · consider higher effort"), format!("{}/{}: {eff} under-routed ({}/{} rework, {:+.1}) · advisory", active.provider, active.model, cell.rework_count, cell.samples, cell.ewma_score), AdvisoryTone::Warning)
        } else if cell.ewma_score <= EFFORT_DOWN_THRESHOLD {
            (format!("{arch_str} · lower effort ok"), format!("{}/{}: {eff} overkill ({}/{} clean, {:+.1}) · advisory", active.provider, active.model, cell.clean_count, cell.samples, cell.ewma_score), AdvisoryTone::Clean)
        } else {
            let cost = cell.avg_cost_usd.map(|c| format!(", avg ${c:.2}")).unwrap_or_default();
            (format!("{arch_str} · {eff} clean"), format!("{}/{}: {}/{} clean{cost} · advisory", active.provider, active.model, cell.clean_count, cell.samples), AdvisoryTone::Clean)
        };
        return Some(IdeaRoutingHint { archetype, provider: active.provider.clone(), model: active.model.clone(), badge, note, tone });
    }

    if let Some((other, cell)) = view.models.iter().filter(|m| !m.active).find_map(|m| {
        m.archetypes.iter().find(|a| a.archetype == archetype && a.recent_clean_switches >= MIN_AFFINITY_SWITCHES).map(|a| (m, a))
    }) {
        return Some(IdeaRoutingHint {
            archetype,
            provider: other.provider.clone(),
            model: other.model.clone(),
            badge: format!("{arch_str} · {} affinity", clip_chars(&other.model, 24)),
            note: format!("{}/{}: picked cleanly {}x for {arch_str} · advisory", other.provider, other.model, cell.recent_clean_switches),
            tone: AdvisoryTone::Affinity,
        });
    }

    let samples = active_cell.map_or(0, |c| c.samples);
    Some(IdeaRoutingHint {
        archetype,
        provider: active.provider.clone(),
        model: active.model.clone(),
        badge: format!("{arch_str} · baseline"),
        note: format!("{}/{}: {samples}/{MIN_BRIEF_SAMPLES} calibrated samples · advisory", active.provider, active.model),
        tone: AdvisoryTone::WarmingUp,
    })
}

/// Settings > Routing Inspector actions bundled under `Command::Routing`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum RoutingOp {
    SetPaused(bool),
    ResetModel { provider: String, model: String },
    SaveRules(String),
    UndoRules,
    /// Revert only one applied `ConvBody::RoutingProposal` card's rule line without clobbering later edits.
    UndoProposal { entry: u64 },
    /// Manually clear an active per-model provider-error backoff pause and wake queued threads.
    ClearModelBackoff { model: String },
}

impl RoutingStats {
    /// Record a 30-day dismiss cooldown for `rule_key` and clear its open-proposal marker.
    pub fn dismiss_proposal(&mut self, rule_key: &str, now: i64) {
        self.dismissed_until.insert(rule_key.to_owned(), now.saturating_add(PROPOSAL_DISMISS_COOLDOWN_SECS));
        self.proposed_at.remove(rule_key);
    }

    /// True while `rule_key` is still inside its 30-day dismiss cooldown window.
    pub fn is_proposal_dismissed(&self, rule_key: &str, now: i64) -> bool {
        self.dismissed_until.get(rule_key).is_some_and(|&until| until > now)
    }

    /// Clear the active proposal marker (e.g. after Undo) so a rule may be re-evaluated if needed.
    pub fn clear_proposal_marker(&mut self, rule_key: &str) {
        self.proposed_at.remove(rule_key);
    }
}

/// Pick at most one calm, high-confidence routing rule proposal to surface in Coordinator chat.
///
/// Triggers when either:
/// - `>= 3` clean user switches in 30d indicate task-specific adoption of a newly available model, or
/// - `N >= 8` threads on the active model show strong effort bias (`|ewma_score| >= 1.2`).
///
/// Skips rules already present in `rules_md`, already proposed, or inside a 30-day dismiss cooldown.
fn proposal_already_covered(stats: &RoutingStats, rule_key: &str, rule_line: &str, rules_md: &str, now: i64) -> bool {
    stats.is_proposal_dismissed(rule_key, now) || stats.proposed_at.contains_key(rule_key) || rules_md.contains(rule_line)
}

pub fn next_routing_proposal(
    stats: &RoutingStats,
    catalog: &CatalogSeen,
    active_provider: &str,
    active_model: &str,
    rules_md: &str,
    now: i64,
) -> Option<RoutingProposalCandidate> {
    if stats.paused {
        return None;
    }
    let prov = canonical_provider(active_provider);
    let canon = canonical_model_id(active_model);
    if prov.is_empty() || canon.is_empty() {
        return None;
    }
    for a in stats.model_affinity_signals(&prov, &canon, now, MIN_AFFINITY_SWITCHES) {
        if !catalog.is_catalog_debut(&a.provider, &a.model, now) {
            continue;
        }
        let rule_key = format!("model:{}:{}", a.archetype.as_str(), partition_key(&a.provider, &a.model));
        let rule_line = format!("- For {} threads, prefer {} (medium effort).", a.archetype.as_str(), a.model);
        if proposal_already_covered(stats, &rule_key, &rule_line, rules_md, now) {
            continue;
        }
        let summary = format!("You cleanly switched {} recent {} threads to {}. Save this preference in routing/rules.md?", a.clean_switches, a.archetype.as_str(), a.model);
        return Some(RoutingProposalCandidate { rule_key, kind: "Model adoption".into(), evidence: format!("{} clean switches", a.clean_switches), summary, rule_line });
    }
    for b in stats.effort_bias_signals(&prov, &canon, MIN_PROPOSAL_SAMPLES) {
        let rule_key = format!("effort:{}/{}:{}", b.provider, b.model, b.archetype.as_str());
        let rule_line = format!("- For {} threads on {}, start at {} effort.", b.archetype.as_str(), b.model, b.suggested_effort);
        if proposal_already_covered(stats, &rule_key, &rule_line, rules_md, now) {
            continue;
        }
        let dir = if b.ewma_score >= EFFORT_UP_THRESHOLD { "rework or upward overrides" } else { "fast clean finishes or downward overrides" };
        let summary = format!("Across {} {} threads on {}, {} effort showed consistent {}. Default {} to {}?", b.samples, b.archetype.as_str(), b.model, b.from_effort, dir, b.archetype.as_str(), b.suggested_effort);
        return Some(RoutingProposalCandidate { rule_key, kind: "Effort calibration".into(), evidence: format!("{} threads · {}/{} rework", b.samples, b.rework_count, b.samples), summary, rule_line });
    }
    None
}

/// Append one Markdown rule bullet to `routing/rules.md` idempotently, creating a clean header when empty.
pub fn append_rule_markdown(existing: &str, rule_line: &str) -> String {
    let trimmed_rule = rule_line.trim();
    if trimmed_rule.is_empty() {
        return existing.to_owned();
    }
    if existing.lines().any(|l| l.trim() == trimmed_rule) {
        return existing.to_owned();
    }
    let body = existing.trim_end();
    if body.is_empty() {
        format!("# Project routing rules\n\n{trimmed_rule}\n")
    } else {
        format!("{body}\n{trimmed_rule}\n")
    }
}

/// Remove one Markdown rule bullet from `routing/rules.md`, returning an empty string if only the
/// default `# Project routing rules` heading remains.
pub fn remove_rule_markdown(existing: &str, rule_line: &str) -> String {
    let target = rule_line.trim();
    if target.is_empty() || existing.trim().is_empty() {
        return existing.to_owned();
    }
    let kept: Vec<&str> = existing.lines().filter(|l| l.trim() != target).collect();
    let has_content = kept.iter().any(|l| {
        let t = l.trim();
        !t.is_empty() && t != "# Project routing rules"
    });
    if !has_content {
        return String::new();
    }
    let mut out = kept.join("\n");
    if existing.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Format user-approved `routing/rules.md` as a bounded `<routing_rules>` block for the Coordinator prefix.
pub fn format_routing_rules_block(rules_md: &str) -> String {
    let trimmed = rules_md.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let open = "<routing_rules>\n";
    let close = "\n</routing_rules>";
    let budget = ROUTING_RULES_MAX_CHARS.saturating_sub(open.chars().count() + close.chars().count());
    let body = clip_chars(&xml_text(trimmed), budget);
    format!("{open}{body}{close}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advisor::{Finding, Verdict};
    use crate::model::{InitialRoute, Workspace};

    fn code_thread(id: &str, title: &str, model: &str, effort: &str) -> ThreadMeta {
        let mut t = ThreadMeta::new(id, title, crate::model::ThreadOrigin::Coordinator, 1_000_000);
        t.provider = "pi".into();
        t.model = model.into();
        t.effort = effort.into();
        t.routed_by = RoutedBy::Coordinator;
        t.initial_route = Some(InitialRoute {
            provider: "pi".into(),
            model: model.into(),
            effort: effort.into(),
            routed_by: RoutedBy::Coordinator,
        });
        t.workspace = Workspace::Worktree {
            repo: "loom".into(),
            branch: format!("loom/loom/{id}"),
            base: "main".into(),
            base_oid: None,
        };
        t.state = ThreadState::Resolved { at: Some(1_000_120), why: "Merged PR #1".into() };
        t.git.landed = true;
        t.turns = 1;
        t.work_secs = 60;
        t.updated = 1_000_120;
        t
    }

    fn usage_row(tid: &str, model: &str, effort: &str, ts: i64, duration_ms: u64, cost: f64, routed_by: RoutedBy) -> UsageRow {
        UsageRow {
            ts,
            scope: "thread".into(),
            thread: Some(tid.into()),
            provider: "pi".into(),
            model: model.into(),
            input: 1000,
            output: 200,
            cache_read: 0,
            cache_write: 0,
            cost_usd: Some(cost),
            effort: Some(effort.into()),
            duration_ms: Some(duration_ms),
            routed_by: Some(routed_by),
            context_tokens: None,
            context_window: None,
            phase: None,
        }
    }

    #[test]
    fn canonical_model_id_normalizes_provider_prefixes_aliases_and_effort_suffixes() {
        assert_eq!(canonical_model_id("google/gemini-4-argon"), "gemini-4-argon");
        assert_eq!(canonical_model_id("gemini-4-argon"), "gemini-4-argon");
        assert_eq!(canonical_model_id("google/gemini-4-argon:high"), "gemini-4-argon");
        assert_eq!(canonical_model_id("amazon-bedrock/anthropic.claude-opus-5-5"), "claude-opus-5-5");
        assert_eq!(canonical_model_id("anthropic.claude-opus-5-5"), "claude-opus-5-5");
        assert_eq!(canonical_model_id("opus"), "claude-opus-5-5");
        assert_eq!(canonical_model_id("sonnet"), "claude-sonnet-5-5");
        assert_eq!(canonical_model_id("gcp:gemini-4-argon"), "gemini-4-argon");
    }

    #[test]
    fn classify_archetype_is_deterministic_and_uses_word_boundaries() {
        assert_eq!(classify_archetype(ThreadKind::Research, "Audit routing telemetry", None), Archetype::Research);
        assert_eq!(classify_archetype(ThreadKind::Code, "Fix stalled rebase in main repo", None), Archetype::MechanicalGit);
        assert_eq!(classify_archetype(ThreadKind::Code, "Sweep bad git emails", None), Archetype::MechanicalGit);
        assert_eq!(classify_archetype(ThreadKind::Code, "Polish composer popover layout", None), Archetype::UiFrontend);
        assert_eq!(classify_archetype(ThreadKind::Code, "Build Hub concurrency checkpoint recovery", None), Archetype::MultiFileCore);
        // "build" / "require" contain "ui" as substring, must NOT match UiFrontend!
        assert_eq!(classify_archetype(ThreadKind::Code, "Require deterministic build lock in store.rs", None), Archetype::MultiFileCore);
    }

    #[test]
    fn rebase_loops_and_rebase_circuit_trips_contribute_zero() {
        let catalog = CatalogSeen::default();
        let mut t = code_thread("t-0001", "Refactor Hub checkpoint lock", "google/gemini-4-argon", "medium");
        t.autopilot_state.rebase_loops = 4;
        t.autopilot_state.stage = AutopilotStage::CircuitTripped;
        t.autopilot_state.tripped_budget = Some(LoopBudget::Rebase);

        let rows = vec![usage_row("t-0001", "google/gemini-4-argon", "medium", 1_000_120, 60_000, 0.15, RoutedBy::Coordinator)];
        let sig = score_thread(&ThreadInput { thread: &t, usage_rows: &rows, advisor: None, prompt_snippet: None }, &catalog)
            .expect("signal");
        assert_eq!(sig.score, 0.0, "LoopBudget::Rebase must contribute 0.0");
        assert!(!sig.rework, "Rebase loops must not count as reasoning rework");

        // Contrast: Review rework loops >= 2 or Review circuit trip contributes +1.5.
        t.autopilot_state.loops = 2;
        t.autopilot_state.tripped_budget = Some(LoopBudget::Review);
        let sig_review = score_thread(&ThreadInput { thread: &t, usage_rows: &rows, advisor: None, prompt_snippet: None }, &catalog)
            .expect("signal");
        assert_eq!(sig_review.score, 1.5);
        assert!(sig_review.rework);
    }

    #[test]
    fn pre_turn_1_user_override_preserves_coordinator_provenance_via_initial_route() {
        let catalog = CatalogSeen::default();
        // Coordinator picked medium; user bumped to high BEFORE Turn 1 ever wrote a UsageRow.
        let mut t = code_thread("t-0002", "Refactor Hub actor lock", "google/gemini-4-argon", "medium");
        t.effort = "high".into();
        t.routed_by = RoutedBy::User;
        let rows = vec![usage_row("t-0002", "google/gemini-4-argon", "high", 1_000_120, 80_000, 0.40, RoutedBy::User)];
        let sig = score_thread(&ThreadInput { thread: &t, usage_rows: &rows, advisor: None, prompt_snippet: None }, &catalog)
            .expect("signal");
        assert_eq!(sig.switch_kind, SwitchKind::EffortUp);
        assert_eq!(sig.initial_effort.as_deref(), Some("medium"));
        assert_eq!(sig.final_effort.as_deref(), Some("high"));
        assert_eq!(sig.score, 2.5);
        assert_eq!(sig.target_model, "gemini-4-argon");
    }

    #[test]
    fn catalog_debut_switch_does_not_penalize_previous_default_model() {
        let now = 2_000_000;
        let mut catalog = CatalogSeen::default();
        let p0 = Probe { provider: "pi".into(), models: vec!["google/gemini-4-argon".into()], ..Probe::default() };
        let (changed0, debuted0) = catalog.sync_probes(&[p0], now - 30 * 86_400);
        assert!(changed0 && debuted0.is_empty(), "baseline models must not be marked as debuts");

        let p1 = Probe { provider: "pi".into(), models: vec!["google/gemini-4-argon".into(), "anthropic/claude-sonnet-5-6".into()], ..Probe::default() };
        let (changed1, debuted1) = catalog.sync_probes(&[p1], now - 2 * 86_400);
        assert!(changed1 && debuted1 == vec!["pi/claude-sonnet-5-6"]);
        assert!(catalog.is_catalog_debut("pi", "claude-sonnet-5-6", now));
        assert!(!catalog.is_catalog_debut("pi", "claude-sonnet-5-6", now + 20 * 86_400));

        let mut stats = RoutingStats::default();
        stats.ensure_active_partition("pi", "google/gemini-4-argon", now - 86_400);

        let mut t = code_thread("t-0010", "Investigate routing telemetry", "google/gemini-4-argon", "medium");
        t.workspace = Workspace::Research;
        t.model = "anthropic/claude-sonnet-5-6".into();
        t.routed_by = RoutedBy::User;
        t.autopilot_state.rebase_loops = 3;
        t.updated = now;
        let rows = vec![usage_row("t-0010", "anthropic/claude-sonnet-5-6", "medium", now, 50_000, 0.12, RoutedBy::User)];
        let (sig, logs) = stats.observe_thread(&ThreadInput { thread: &t, usage_rows: &rows, advisor: None, prompt_snippet: None }, &catalog, now);
        let sig = sig.expect("signal");
        assert_eq!((sig.switch_kind, sig.score, sig.target_model.as_str()), (SwitchKind::CatalogDebut, 0.0, "claude-sonnet-5-6"));
        assert!(logs.iter().any(|l| l.event == "catalog_debut_switch"));
        assert_eq!(stats.partitions["pi/gemini-4-argon"].total_samples(), 0, "CatalogDebut switch must never penalize previous default model");
        let newp = &stats.partitions["pi/claude-sonnet-5-6"];
        assert_eq!((newp.total_samples(), newp.cells[&Archetype::Research].recent_clean_switches(now)), (1, 1));

        let mut t_rescue = code_thread("t-0011", "Fix Hub lock deadlock", "google/gemini-4-argon", "medium");
        t_rescue.model = "anthropic/claude-sonnet-5-6".into();
        t_rescue.routed_by = RoutedBy::User;
        t_rescue.updated = now;
        let adv = AdvisorRecord {
            rules: Vec::new(),
            status: ReviewStatus::Done,
            verdict: Verdict::Findings,
            escalated: 1,
            findings: vec![Finding { severity: Severity::Blocker, title: "Race".into(), detail: "Lock order".into(), escalate: true, ..Finding::default() }],
            ..AdvisorRecord::default()
        };
        let sig2 = stats.observe_thread(&ThreadInput { thread: &t_rescue, usage_rows: &rows, advisor: Some(&adv), prompt_snippet: None }, &catalog, now).0.expect("rescue signal");
        assert_eq!((sig2.switch_kind, sig2.target_model.as_str()), (SwitchKind::CapabilityRescue, "gemini-4-argon"));
        assert!(sig2.score >= 3.5);
    }

    #[test]
    fn model_change_starts_clean_warming_up_partition_and_archives_previous() {
        let now = 5_000_000;
        let catalog = CatalogSeen::default();
        let mut stats = RoutingStats::default();
        stats.ensure_active_partition("pi", "google/gemini-4-argon", now);

        // Calibrate gemini-4-argon with 6 under-routed multi-file-core threads.
        for i in 0..6 {
            let id = format!("t-{:04}", i + 1);
            let mut t = code_thread(&id, "Refactor Hub persistence", "google/gemini-4-argon", "medium");
            t.effort = "high".into();
            t.routed_by = RoutedBy::User;
            t.updated = now + i as i64 * 60;
            let rows = vec![usage_row(&id, "google/gemini-4-argon", "high", t.updated, 90_000, 0.30, RoutedBy::User)];
            stats.observe_thread(&ThreadInput { thread: &t, usage_rows: &rows, advisor: None, prompt_snippet: None }, &catalog, t.updated);
        }
        assert_eq!(stats.partitions["pi/gemini-4-argon"].status, PartitionStatus::Calibrated);

        // User switches project default_model to claude-opus-5-5.
        let (changed, logs) = stats.ensure_active_partition("pi", "amazon-bedrock/anthropic.claude-opus-5-5", now + 1000);
        assert!(changed);
        assert!(logs.iter().any(|l| l.event == "partition_activated"));
        assert_eq!(stats.partitions["pi/gemini-4-argon"].status, PartitionStatus::Archived);
        assert_eq!(stats.partitions["pi/claude-opus-5-5"].status, PartitionStatus::WarmingUp);
        assert_eq!(stats.partitions["pi/claude-opus-5-5"].total_samples(), 0);

        let brief = format_calibration_brief(&stats, "pi", "claude-opus-5-5", now + 1000);
        assert!(brief.contains("status=\"warming_up\""), "{brief}");
        assert!(brief.contains("Collecting baseline (0/5 threads)"), "{brief}");
        assert!(!brief.contains("under-routed"), "old model bias must never leak into new model: {brief}");
        assert!(brief.chars().count() <= CALIBRATION_BRIEF_MAX_CHARS);

        // Returning to archived model after 20 days reactivates with 0.25x weight decay.
        let before_w = stats.partitions["pi/gemini-4-argon"].cells[&Archetype::MultiFileCore].weight_sum;
        stats.ensure_active_partition("pi", "gemini-4-argon", now + 1000 + 20 * 86_400);
        let after_w = stats.partitions["pi/gemini-4-argon"].cells[&Archetype::MultiFileCore].weight_sum;
        assert!((after_w - before_w * 0.25).abs() < 1e-6);
    }

    #[test]
    fn ewma_14_day_half_life_and_brief_stays_under_600_chars() {
        let mut cell = ArchetypeCell::default();
        let t0 = 10_000_000;
        cell.record(&CellObservation { score: 2.0, effort: Some("medium"), rework: true, cost_usd: Some(0.25), turns: 2, duration_ms: Some(60_000), ts: t0 });
        // 14 days later, prior observation decays to 0.5 weight; new 0.0 has weight 1.0 -> (1.0 + 0.0) / 1.5 = 0.6667.
        cell.record(&CellObservation { score: 0.0, effort: Some("medium"), rework: false, cost_usd: Some(0.20), turns: 1, duration_ms: Some(30_000), ts: t0 + 14 * 86_400 });
        assert!((cell.ewma_score() - (1.0 / 1.5)).abs() < 1e-6, "got {}", cell.ewma_score());

        // Stress-test <=600-char formatter with all 4 archetypes + long model name + affinities.
        let mut stats = RoutingStats::default();
        let long_model = "super-long-enterprise-model-name-with-many-segments-v99-preview-extended";
        stats.ensure_active_partition("pi", long_model, t0);
        let p = stats.partitions.get_mut(&partition_key("pi", long_model)).unwrap();
        for arch in Archetype::ALL {
            let mut c = ArchetypeCell::default();
            for j in 0..8 {
                c.record(&CellObservation { score: 2.5, effort: Some("medium"), rework: true, cost_usd: Some(0.42), turns: 2, duration_ms: Some(50_000), ts: t0 + j });
            }
            p.cells.insert(arch, c);
        }
        p.refresh_status();
        let mut other = ModelPartition::new("pi".into(), "another-very-long-newly-adopted-model-name-v6".into(), t0);
        for arch in Archetype::ALL {
            let mut c = ArchetypeCell::default();
            for j in 0..4 {
                c.record_clean_switch(t0 + j, t0 + 10);
            }
            other.cells.insert(arch, c);
        }
        stats.partitions.insert(partition_key("pi", &other.model), other);

        let brief = format_calibration_brief(&stats, "pi", long_model, t0 + 10);
        assert!(!brief.is_empty());
        assert!(brief.starts_with("<routing_calibration "));
        assert!(brief.ends_with("</routing_calibration>"));
        assert!(
            brief.chars().count() <= CALIBRATION_BRIEF_MAX_CHARS,
            "brief exceeded 600 chars: {} chars\n{brief}",
            brief.chars().count()
        );
    }

    #[test]
    fn capability_shift_halves_historical_weights_and_harvest_is_idempotent() {
        let now = 20_000_000;
        let catalog = CatalogSeen::default();
        let mut stats = RoutingStats::default();
        stats.ensure_active_partition("pi", "gemini-4-argon", now);

        // 12 rework threads followed by 10 clean threads -> rework rate drops from 100% to 0% (>25pp shift).
        let mut shift_logged = false;
        for i in 0..22 {
            let id = format!("t-{:04}", i + 1);
            let mut t = code_thread(&id, "Core hub work", "gemini-4-argon", "medium");
            if i < 12 {
                t.autopilot_state.loops = 2;
            }
            t.updated = now + i as i64 * 60;
            let rows = vec![usage_row(&id, "gemini-4-argon", "medium", t.updated, 50_000, 0.2, RoutedBy::Coordinator)];
            let (sig, logs) = stats.observe_thread(&ThreadInput { thread: &t, usage_rows: &rows, advisor: None, prompt_snippet: None }, &catalog, t.updated);
            assert!(sig.is_some());
            if logs.iter().any(|l| l.event == "capability_shift_decay") {
                shift_logged = true;
            }
            // Re-observing the same thread must be a no-op (idempotent).
            let (dup, _) = stats.observe_thread(&ThreadInput { thread: &t, usage_rows: &rows, advisor: None, prompt_snippet: None }, &catalog, t.updated + 3600);
            assert!(dup.is_none(), "harvest must be idempotent for already-harvested threads");
        }
        assert!(shift_logged, "expected capability_shift_decay log entry on >25pp rework-rate drop");
        assert_eq!(stats.partitions["pi/gemini-4-argon"].total_samples(), 22);
    }

    #[test]
    fn open_failed_stopped_threads_and_reopened_resolved_threads_are_never_double_counted() {
        let now = 30_000_000;
        let catalog = CatalogSeen::default();
        let mut stats = RoutingStats::default();
        stats.ensure_active_partition("pi", "gemini-4-argon", now);

        // 1. Open Failed / Stopped / CircuitTripped threads are not harvested prematurely.
        let mut t = code_thread("t-0099", "Refactor Hub checkpoint lock", "gemini-4-argon", "medium");
        t.git.landed = false;
        t.state = ThreadState::Failed { why: "transient error".into(), retry: None };
        let rows1 = vec![usage_row("t-0099", "gemini-4-argon", "medium", now, 40_000, 0.15, RoutedBy::Coordinator)];
        let (sig, _) = stats.observe_thread(&ThreadInput { thread: &t, usage_rows: &rows1, advisor: None, prompt_snippet: None }, &catalog, now);
        assert!(sig.is_none(), "open Failed thread must not be harvested before closing");

        t.state = ThreadState::Stopped { why: "paused".into() };
        let (sig, _) = stats.observe_thread(&ThreadInput { thread: &t, usage_rows: &rows1, advisor: None, prompt_snippet: None }, &catalog, now + 60);
        assert!(sig.is_none(), "open Stopped thread must not be harvested before closing");

        t.autopilot_state.stage = AutopilotStage::CircuitTripped;
        let (sig, _) = stats.observe_thread(&ThreadInput { thread: &t, usage_rows: &rows1, advisor: None, prompt_snippet: None }, &catalog, now + 120);
        assert!(sig.is_none(), "open CircuitTripped thread must not be harvested before closing");
        assert_eq!(stats.partitions["pi/gemini-4-argon"].total_samples(), 0);

        // 2. Once resumed and Resolved, it is harvested exactly once.
        t.state = ThreadState::Resolved { at: Some(now + 200), why: "Merged PR #99".into() };
        t.git.landed = true;
        t.turns = 2;
        let mut rows2 = rows1;
        rows2.push(usage_row("t-0099", "gemini-4-argon", "medium", now + 200, 50_000, 0.20, RoutedBy::Coordinator));
        let (sig, _) = stats.observe_thread(&ThreadInput { thread: &t, usage_rows: &rows2, advisor: None, prompt_snippet: None }, &catalog, now + 200);
        assert!(sig.is_some());
        assert_eq!(stats.partitions["pi/gemini-4-argon"].total_samples(), 1);

        // 3. Reopening the Resolved thread, running more turns (even after switching models), and
        //    re-resolving must NOT add a second sample or touch another partition.
        t.turns = 4;
        t.model = "anthropic/claude-opus-5-5".into();
        t.routed_by = RoutedBy::User;
        rows2.push(usage_row("t-0099", "anthropic/claude-opus-5-5", "high", now + 500, 60_000, 0.40, RoutedBy::User));
        let (sig, _) = stats.observe_thread(&ThreadInput { thread: &t, usage_rows: &rows2, advisor: None, prompt_snippet: None }, &catalog, now + 500);
        assert!(sig.is_none(), "reopened and re-resolved thread must never be double-counted");
        assert_eq!(stats.partitions["pi/gemini-4-argon"].total_samples(), 1);
        assert!(!stats.partitions.contains_key("pi/claude-opus-5-5"));
    }

    #[test]
    fn advisory_hint_for_idea_maps_archetype_ewma_and_respects_pause() {
        let view = RoutingInspectorView {
            paused: false,
            calibration_brief: String::new(),
            models: vec![
                ModelSummary {
                    provider: "pi".into(),
                    model: "gemini-4-argon".into(),
                    status: PartitionStatus::Calibrated,
                    total_samples: 19,
                    active: true,
                    archetypes: vec![
                        ArchetypeSummary { archetype: Archetype::MultiFileCore, samples: 9, ewma_score: 1.8, clean_count: 3, rework_count: 6, dominant_effort: Some("medium".into()), avg_cost_usd: Some(0.42), recent_clean_switches: 0 },
                        ArchetypeSummary { archetype: Archetype::UiFrontend, samples: 10, ewma_score: 0.1, clean_count: 10, rework_count: 0, dominant_effort: Some("medium".into()), avg_cost_usd: Some(0.24), recent_clean_switches: 0 },
                    ],
                },
                ModelSummary {
                    provider: "pi".into(),
                    model: "claude-opus-5-5".into(),
                    status: PartitionStatus::WarmingUp,
                    total_samples: 4,
                    active: false,
                    archetypes: vec![
                        ArchetypeSummary { archetype: Archetype::Research, samples: 4, ewma_score: 0.0, clean_count: 4, rework_count: 0, dominant_effort: Some("medium".into()), avg_cost_usd: Some(0.18), recent_clean_switches: 4 },
                    ],
                },
            ],
            rules: String::new(),
            rules_history: 0,
        };

        let core_hint = advisory_hint_for_idea(&view, ThreadKind::Code, "Refactor Hub checkpoint lock", "Update crates/loom-core").expect("core hint");
        assert_eq!(core_hint.archetype, Archetype::MultiFileCore);
        assert_eq!(core_hint.tone, AdvisoryTone::Warning);
        assert!(core_hint.note.contains("pi/gemini-4-argon") && core_hint.note.contains("6/9 rework"));

        let ui_hint = advisory_hint_for_idea(&view, ThreadKind::Code, "Polish Review layout popover", "Update view/review.rs").expect("ui hint");
        assert_eq!(ui_hint.archetype, Archetype::UiFrontend);
        assert_eq!(ui_hint.tone, AdvisoryTone::Clean);
        assert!(ui_hint.note.contains("10/10 clean"));

        let res_hint = advisory_hint_for_idea(&view, ThreadKind::Research, "Research routing UX", "Explore options").expect("research affinity hint");
        assert_eq!(res_hint.archetype, Archetype::Research);
        assert_eq!(res_hint.tone, AdvisoryTone::Affinity);
        assert!(res_hint.note.contains("pi/claude-opus-5-5") && res_hint.note.contains("4x"));

        let paused = RoutingInspectorView { paused: true, ..view };
        assert!(advisory_hint_for_idea(&paused, ThreadKind::Code, "Refactor Hub", "core").is_none());
    }
}
