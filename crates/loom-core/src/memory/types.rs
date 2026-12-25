//! Core domain types and constants for project memory.

use super::format::{clean_paths, clean_rejected, norm};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;

pub const INDEX: &str = "MEMORY.md";
pub const HUBS_DIR: &str = "hubs";
pub const ARCHIVE_DIR: &str = "archive";
pub const ARCHIVE_FILE: &str = "archive.md";
pub const CURATION_LOG: &str = "curation.jsonl";
pub(super) const BATCH_TOMBSTONES_FILE: &str = "tombstones.added.jsonl";
pub const FIXED_FILES: [&str; 5] = ["decisions.md", "requirements.md", "pitfalls.md", "preferences.md", "reference.md"];
/// Topic files eligible for path-scope patches (preferences and requirements stay global).
pub const BACKFILL_FILES: [&str; 3] = ["decisions.md", "pitfalls.md", "reference.md"];
/// Maximum number of lines before the index is considered over budget.
pub const INDEX_MAX_LINES: usize = 150;
/// Maximum UTF-8 byte size (8 KB) for the injected memory index.
pub const INDEX_MAX_CHARS: usize = 8_000;
/// Maximum character length for a memory entry's `hook=` summary.
pub const HOOK_MAX_CHARS: usize = 140;
/// Maximum character length for a memory entry's `cue=` trigger condition.
pub const CUE_MAX_CHARS: usize = 140;
/// Maximum character length for a memory entry's `evidence=` observed proof.
pub const EVIDENCE_MAX_CHARS: usize = 200;
/// Maximum number of structured lint findings formatted into a single curator prompt block.
pub const LINT_PROMPT_MAX_FINDINGS: usize = 40;
pub(super) const MAX_SUGGESTED_GLOBS: usize = 6;
pub(super) const ROLLUP_GLOB_THRESHOLD: usize = 4;
/// Strict bounds on optional `memory/hubs/*.md` synthesis notes to prevent Borges 1:1 map bloat.
pub const HUBS_MAX_FILES: usize = 6;
pub const HUB_MAX_CHARS: usize = 4_000;
pub const HUBS_TOTAL_MAX_CHARS: usize = 20_000;
/// Bounds on `Memory::search` results.
pub const SEARCH_DEFAULT_LIMIT: usize = 8;
pub const SEARCH_MAX_LIMIT: usize = 12;
pub const SEARCH_MAX_CHARS: usize = 8_000;
pub const MAX_DREAM_OPS: usize = 64;

/// What a memory entry is. The files hold the lower-case word; a word this build does not know is
/// kept as it is, and no word at all is [`MemoryKind::Unset`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MemoryKind {
    Decision,
    Requirement,
    Pitfall,
    Preference,
    Reference,
    #[default]
    Unset,
    Other(String),
}

impl MemoryKind {
    pub fn as_str(&self) -> &str {
        match self {
            MemoryKind::Decision => "decision",
            MemoryKind::Requirement => "requirement",
            MemoryKind::Pitfall => "pitfall",
            MemoryKind::Preference => "preference",
            MemoryKind::Reference => "reference",
            MemoryKind::Unset => "",
            MemoryKind::Other(word) => word,
        }
    }

    pub fn parse(word: &str) -> MemoryKind {
        match word {
            "decision" => MemoryKind::Decision,
            "requirement" => MemoryKind::Requirement,
            "pitfall" => MemoryKind::Pitfall,
            "preference" => MemoryKind::Preference,
            "reference" => MemoryKind::Reference,
            "" => MemoryKind::Unset,
            other => MemoryKind::Other(other.to_owned()),
        }
    }

    /// The topic file an entry of this kind goes in when nothing names one.
    pub(super) fn file(&self) -> &'static str {
        match self {
            MemoryKind::Decision => "decisions.md",
            MemoryKind::Requirement => "requirements.md",
            MemoryKind::Pitfall => "pitfalls.md",
            MemoryKind::Preference => "preferences.md",
            MemoryKind::Reference | MemoryKind::Unset | MemoryKind::Other(_) => "reference.md",
        }
    }
}

impl Serialize for MemoryKind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MemoryKind {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(MemoryKind::parse(&String::deserialize(d)?))
    }
}

/// Injection tier for a memory section.
///
/// - [`MemoryTier::Core`] is pinned at the top alongside `preferences.md` and `requirements.md`.
/// - [`MemoryTier::Active`] is the default (omitted from `<!-- loom: ... -->` comments so legacy
///   files stay byte-compatible).
/// - [`MemoryTier::Archive`] stays searchable on disk in its topic file but is excluded from
///   `MEMORY.md` and [`Memory::brief_index`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MemoryTier {
    Core,
    #[default]
    Active,
    Archive,
}

impl MemoryTier {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryTier::Core => "core",
            MemoryTier::Active => "active",
            MemoryTier::Archive => "archive",
        }
    }

    pub fn parse(word: &str) -> MemoryTier {
        match word.trim().to_ascii_lowercase().as_str() {
            "core" => MemoryTier::Core,
            "archive" | "archived" => MemoryTier::Archive,
            _ => MemoryTier::Active,
        }
    }
}

impl Serialize for MemoryTier {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MemoryTier {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(MemoryTier::parse(&String::deserialize(d)?))
    }
}

/// Optional confidence level attached to a memory entry (`low`, `medium`, `high`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryConfidence {
    Low,
    Medium,
    High,
}

impl MemoryConfidence {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryConfidence::Low => "low",
            MemoryConfidence::Medium => "medium",
            MemoryConfidence::High => "high",
        }
    }

    pub fn parse(word: &str) -> Option<MemoryConfidence> {
        match word.trim().to_ascii_lowercase().as_str() {
            "low" => Some(MemoryConfidence::Low),
            "medium" | "med" => Some(MemoryConfidence::Medium),
            "high" => Some(MemoryConfidence::High),
            _ => None,
        }
    }
}

impl Serialize for MemoryConfidence {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for MemoryConfidence {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        MemoryConfidence::parse(&raw)
            .ok_or_else(|| serde::de::Error::custom(format!("invalid memory confidence: {raw}")))
    }
}

/// Provenance inferred from a matching inbox [`Candidate`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CandidateProvenance {
    pub source: Option<String>,
    pub source_turn: Option<u32>,
    pub cue: Option<String>,
    pub evidence: Option<String>,
    pub confidence: Option<MemoryConfidence>,
    pub verified: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: String,
    pub kind: MemoryKind,
    pub hook: String,
    /// Optional injection tier (`core`, default `active`, or `archive`).
    pub tier: MemoryTier,
    /// Optional path globs scoping when this entry is injected into worker briefs.
    /// Empty means global (eligible for every thread).
    pub paths: Vec<String>,
    /// Optional short summaries of alternatives considered and rejected.
    pub rejected_alternatives: Vec<String>,
    /// Optional provenance thread id (e.g. `t-0211`) that originated this entry.
    pub source: Option<String>,
    /// Optional provenance turn number on `source` that originated this entry.
    pub source_turn: Option<u32>,
    /// Optional trigger condition describing when this memory applies.
    pub cue: Option<String>,
    /// Optional observed proof backing this memory entry.
    pub evidence: Option<String>,
    /// Optional confidence level (`low`, `medium`, `high`).
    pub confidence: Option<MemoryConfidence>,
    /// Optional verification stamp (`YYYY-MM-DD`, short git commit OID, or note) written by `mark_verified`.
    pub verified: Option<String>,
    pub content: String,
}

impl Section {
    /// Compat alias for [`Section::source`]: provenance thread id (e.g. `t-0211`).
    pub fn source_thread(&self) -> Option<&str> {
        self.source.as_deref()
    }
}

/// Optional metadata passed to [`Memory::remember_with_meta`].
#[derive(Clone, Debug, Default)]
pub struct SectionMeta<'a> {
    pub hook: Option<&'a str>,
    pub paths: &'a [String],
    pub rejected_alternatives: &'a [String],
    pub source: Option<&'a str>,
    pub source_turn: Option<u32>,
    pub cue: Option<&'a str>,
    pub evidence: Option<&'a str>,
    pub confidence: Option<MemoryConfidence>,
    pub verified: Option<&'a str>,
}

/// One atomic per-entry operation emitted by the memory dreaming pass.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DreamOp {
    /// Merge one or more duplicate/overlapping entries into `target_title` in `file`.
    Merge {
        file: String,
        target_title: String,
        #[serde(default)]
        source_titles: Vec<String>,
        #[serde(default)]
        source_file: Option<String>,
        #[serde(default)]
        hook: Option<String>,
        content: String,
        #[serde(default)]
        kind: Option<MemoryKind>,
        #[serde(default)]
        paths: Option<Vec<String>>,
        #[serde(default)]
        rejected_alternatives: Option<Vec<String>>,
    },
    /// Tighten or clarify an existing entry's one-line index hook.
    UpdateHook {
        file: String,
        title: String,
        hook: String,
    },
    /// Attach path globs to an existing entry (merged with any existing globs, or replacing them
    /// when `replace` is true).
    AddPaths {
        file: String,
        title: String,
        paths: Vec<String>,
        #[serde(default)]
        replace: bool,
    },
    /// Move a stale or historical entry from an active topic file into `archive.md`.
    DemoteArchive {
        file: String,
        title: String,
        #[serde(default)]
        reason: Option<String>,
    },
    /// Record ground-truth verification for an entry, optionally updating its hook or body.
    MarkVerified {
        file: String,
        title: String,
        #[serde(default)]
        verified: Option<String>,
        #[serde(default)]
        hook: Option<String>,
        #[serde(default)]
        content: Option<String>,
    },
    /// Remove an obsolete or contradicted entry and leave a tombstone.
    Forget {
        #[serde(default)]
        file: Option<String>,
        title: String,
        #[serde(default)]
        reason: Option<String>,
    },
}

/// Summary returned by [`Memory::apply_dream_ops_in_batch`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamReport {
    pub requested: usize,
    pub applied: usize,
    pub files_touched: Vec<String>,
    pub errors: Vec<String>,
}

/// Durable log row written to `curation.jsonl` after every dreaming attempt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurationLogEntry {
    pub ts: i64,
    /// `"ok"`, `"partial"`, `"noop"`, or `"failed"`.
    pub status: String,
    pub provider: String,
    pub model: String,
    pub ops_requested: usize,
    pub ops_applied: usize,
    pub ops_failed: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files_touched: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Category of structured deterministic memory lint finding (zero LLM tokens).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryLintKind {
    /// A `paths=` glob matches 0 existing files under the project's repository root.
    DeadPath,
    /// A section mentions `pending` alongside a `t-NNNN` thread that is already resolved.
    StalePendingThread,
    /// The same normalized section title appears in more than one topic file.
    DuplicateTitle,
    /// A section's `<!-- loom: ... hook=... -->` metadata is missing, malformed, or >140 chars.
    InvalidHook,
}

impl MemoryLintKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryLintKind::DeadPath => "dead_path",
            MemoryLintKind::StalePendingThread => "stale_pending_thread",
            MemoryLintKind::DuplicateTitle => "duplicate_title",
            MemoryLintKind::InvalidHook => "invalid_hook",
        }
    }
}

/// One structured deterministic lint finding for a project memory section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryLintFinding {
    pub kind: MemoryLintKind,
    pub file: String,
    pub title: String,
    pub detail: String,
}

impl MemoryLintFinding {
    /// Read-time derived `needs_review` signal: true when a section's `paths=` glob no longer
    /// matches any file under the project's repository roots. Never persisted on disk.
    pub fn needs_review(&self) -> bool {
        self.kind == MemoryLintKind::DeadPath
    }
}

/// Filter lint findings down to read-time derived `needs_review` items (`DeadPath` only).
pub fn needs_review_findings(findings: &[MemoryLintFinding]) -> Vec<&MemoryLintFinding> {
    findings.iter().filter(|f| f.needs_review()).collect()
}

/// Format lint findings as a bounded `<memory_lint>` block (at most [`LINT_PROMPT_MAX_FINDINGS`])
/// for curator prompts or diagnostics.
pub fn format_lint_findings(findings: &[MemoryLintFinding]) -> String {
    if findings.is_empty() {
        return String::new();
    }
    let mut out = String::from("<memory_lint>\nDeterministic pre-lint findings (0 LLM tokens):\n");
    for f in findings.iter().take(LINT_PROMPT_MAX_FINDINGS) {
        out.push_str(&format!("- [{}] {} :: {} — {}\n", f.kind.as_str(), f.file, f.title, f.detail));
    }
    if findings.len() > LINT_PROMPT_MAX_FINDINGS {
        out.push_str(&format!("(+{} more findings omitted)\n", findings.len() - LINT_PROMPT_MAX_FINDINGS));
    }
    out.push_str("</memory_lint>\n");
    out
}

/// A memory candidate proposed by a thread, waiting for consolidation (urgent pitfalls ride the
/// live `thread_reports` fast path; routine candidates accumulate for offline dreaming).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub thread: String,
    pub title: String,
    pub kind: MemoryKind,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected_alternatives: Vec<String>,
    #[serde(default, alias = "source_thread", skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_turn: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<MemoryConfidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<String>,
    pub ts: i64,
}

impl Candidate {
    /// Whether this candidate is high-urgency and stays on the live `thread_reports` fast path.
    pub fn is_urgent(&self) -> bool {
        self.kind == MemoryKind::Pitfall
    }

    /// Compat alias for [`Candidate::source`]: provenance thread id.
    pub fn source_thread(&self) -> Option<&str> {
        self.source.as_deref()
    }
}

fn non_empty_str(s: &Option<String>) -> bool {
    s.as_deref().is_some_and(|v| !v.trim().is_empty())
}

/// Deduplicate overlapping memory candidates (for example from parallel threads) by normalized
/// title, preserving first-seen order. When multiple candidates share a normalized title, the
/// newer timestamp's title, content, and non-empty provenance fields win (keeping a non-`Unset`
/// kind), while `thread` provenance, `paths`, and `rejected_alternatives` are merged without
/// duplicates.
fn merge_candidate_provenance(slot: &mut Candidate, c: &Candidate, newer_wins: bool) {
    let take_str = |dst: &mut Option<String>, src: &Option<String>| {
        if non_empty_str(src) && (newer_wins || !non_empty_str(dst)) {
            *dst = src.clone();
        }
    };
    if c.kind != MemoryKind::Unset && (newer_wins || slot.kind == MemoryKind::Unset) {
        slot.kind = c.kind.clone();
    }
    take_str(&mut slot.source, &c.source);
    if c.source_turn.is_some_and(|n| n > 0) && (newer_wins || slot.source_turn.is_none()) {
        slot.source_turn = c.source_turn;
    }
    take_str(&mut slot.cue, &c.cue);
    take_str(&mut slot.evidence, &c.evidence);
    if c.confidence.is_some() && (newer_wins || slot.confidence.is_none()) {
        slot.confidence = c.confidence;
    }
    take_str(&mut slot.verified, &c.verified);
}

fn merge_candidate_into(slot: &mut Candidate, c: &Candidate) {
    let tid = c.thread.trim();
    if !tid.is_empty() && !slot.thread.split(", ").any(|t| t == tid) {
        if slot.thread.is_empty() {
            slot.thread = tid.to_owned();
        } else {
            slot.thread.push_str(", ");
            slot.thread.push_str(tid);
        }
    }
    let newer_wins = c.ts >= slot.ts;
    if newer_wins {
        slot.ts = c.ts;
        slot.title = c.title.clone();
        if !c.content.trim().is_empty() {
            slot.content = c.content.clone();
        }
    }
    merge_candidate_provenance(slot, c, newer_wins);
    let mut merged_paths = slot.paths.clone();
    merged_paths.extend(c.paths.iter().cloned());
    slot.paths = clean_paths(&merged_paths);
    let mut merged_rejected = slot.rejected_alternatives.clone();
    merged_rejected.extend(c.rejected_alternatives.iter().cloned());
    slot.rejected_alternatives = clean_rejected(&merged_rejected);
}

pub fn dedupe_candidates(candidates: &[Candidate]) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    let mut by_key: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for c in candidates {
        let key = norm(&c.title);
        if key.is_empty() {
            continue;
        }
        if let Some(&idx) = by_key.get(&key) {
            merge_candidate_into(&mut out[idx], c);
        } else {
            let mut item = c.clone();
            item.paths = clean_paths(&item.paths);
            item.rejected_alternatives = clean_rejected(&item.rejected_alternatives);
            by_key.insert(key, out.len());
            out.push(item);
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Tombstone {
    pub(super) title: String,
    pub(super) ts: i64,
}

/// Patch operations applied by the dreaming/curation pass to topic files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MemoryPatch {
    /// Attach path globs to an existing section (matched by normalized title).
    AddPaths { file: String, title: String, paths: Vec<String> },
}

/// Whether entries of `kind` should receive automated path scoping when no paths were provided.
/// Preferences and requirements remain global by default.
pub fn should_auto_scope(kind: &MemoryKind) -> bool {
    matches!(kind, MemoryKind::Decision | MemoryKind::Pitfall | MemoryKind::Reference)
}

/// Effective kind of a section for path patches: falls back to the topic file name when legacy
/// entries omit `<!-- loom: kind=... -->` metadata (`MemoryKind::Unset`).
pub fn effective_backfill_kind(file: &str, kind: &MemoryKind) -> MemoryKind {
    if *kind != MemoryKind::Unset {
        return kind.clone();
    }
    match file {
        "decisions.md" => MemoryKind::Decision,
        "pitfalls.md" => MemoryKind::Pitfall,
        "reference.md" => MemoryKind::Reference,
        "preferences.md" => MemoryKind::Preference,
        "requirements.md" => MemoryKind::Requirement,
        _ => MemoryKind::Unset,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchSource {
    Hub,
    Topic,
    Archive,
}

impl SearchSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            SearchSource::Hub => "hub",
            SearchSource::Topic => "topic",
            SearchSource::Archive => "archive",
        }
    }

    pub(super) fn rank(&self) -> u8 {
        match self {
            SearchSource::Hub => 0,
            SearchSource::Topic => 1,
            SearchSource::Archive => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    /// Path relative to the project's `memory/` directory (e.g. `decisions.md`, `hubs/sign-at-land.md`, `archive/decisions.md`).
    pub file: String,
    pub source: SearchSource,
    pub title: String,
    pub kind: MemoryKind,
    pub hook: String,
    pub paths: Vec<String>,
    pub rejected_alternatives: Vec<String>,
    pub content: String,
    pub score: usize,
}

/// Shared multi-file snapshot batch so one [`Memory::undo`] reverts an entire dreaming pass
/// (including newly created hub or topic files via `.absent` markers and added tombstones).
#[derive(Default)]
pub struct HistoryBatch {
    pub(super) dir: Option<PathBuf>,
    pub(super) snapshotted: HashSet<String>,
}

impl HistoryBatch {
    pub fn new() -> Self {
        Self::default()
    }
}
