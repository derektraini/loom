//! Project memory: topic files of `## Title` sections plus a generated `MEMORY.md` index.
//!
//! Single writer (the hub). Threads and the coordinator only propose. Every write first snapshots
//! the old file into `.history/`, so any change can be undone from Settings > Memory. Forgetting
//! leaves a tombstone so the same fact is not re-captured from a later thread report.

mod curation;
mod format;
mod index;
mod paths;
mod types;
#[cfg(test)]
mod tests;

pub use curation::extract_thread_refs;
pub use format::{
    hash, index_diff, infer_candidate_provenance, norm_title, parse_sections, safe_file,
    safe_hub_file, update_block,
};
pub(crate) use index::allocate_pinned_then_rest;
pub use paths::{
    extract_backfill_globs, extract_backfill_globs_for_crates, extract_paths, glob_match,
    suggest_candidate_paths, suggest_path_globs,
};
pub use types::{
    dedupe_candidates, effective_backfill_kind, format_lint_findings, needs_review_findings,
    should_auto_scope, Candidate, CandidateProvenance, CurationLogEntry, DreamOp, DreamReport,
    HistoryBatch, MemoryConfidence, MemoryKind, MemoryLintFinding, MemoryLintKind, MemoryPatch,
    MemoryTier, SearchHit, SearchSource, Section, SectionMeta, ARCHIVE_DIR, ARCHIVE_FILE,
    BACKFILL_FILES, CUE_MAX_CHARS, CURATION_LOG, EVIDENCE_MAX_CHARS, FIXED_FILES, HOOK_MAX_CHARS,
    HUBS_DIR, HUBS_MAX_FILES, HUBS_TOTAL_MAX_CHARS, HUB_MAX_CHARS, INDEX, INDEX_MAX_CHARS,
    INDEX_MAX_LINES, LINT_PROMPT_MAX_FINDINGS, MAX_DREAM_OPS, SEARCH_DEFAULT_LIMIT,
    SEARCH_MAX_CHARS, SEARCH_MAX_LIMIT,
};

use format::{
    clean_cue, clean_evidence, clean_paths, clean_rejected, clean_source, clean_verified, norm,
    render_sections,
};
use types::{Tombstone, BATCH_TOMBSTONES_FILE};

use crate::model::clip;
use crate::store::{append_jsonl, read_jsonl, read_rows, write_atomic, write_rows, Row};
use anyhow::{Context, Result};
use std::fs;
use std::path::PathBuf;

fn is_global_only_file(file: &str) -> bool {
    matches!(file, "preferences.md" | "requirements.md")
}

fn encode_history_name(file: &str) -> String {
    file.replace('/', "__")
}

fn decode_history_name(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(&format!("{HUBS_DIR}__")) {
        format!("{HUBS_DIR}/{rest}")
    } else if let Some(rest) = raw.strip_prefix(&format!("{ARCHIVE_DIR}__")) {
        format!("{ARCHIVE_DIR}/{rest}")
    } else {
        raw.to_owned()
    }
}

#[cfg(test)]
std::thread_local! {
    static TEST_FAIL_WRITE_FILE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn write_memory_file(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    #[cfg(test)]
    {
        let should_fail = TEST_FAIL_WRITE_FILE.with(|slot| {
            slot.borrow()
                .as_deref()
                .is_some_and(|name| path.file_name().and_then(|f| f.to_str()) == Some(name))
        });
        if should_fail {
            anyhow::bail!("injected test write failure for {}", path.display());
        }
    }
    write_atomic(path, bytes)
}

fn rollback_files(written: &[(PathBuf, Option<Vec<u8>>)]) {
    for (path, prev) in written.iter().rev() {
        match prev {
            Some(bytes) => {
                let _ = write_atomic(path, bytes);
            }
            None => {
                let _ = fs::remove_file(path);
            }
        }
    }
}
pub struct Memory {
    pub dir: PathBuf,
}

fn next_history_seq(hist: &std::path::Path) -> usize {
    fs::read_dir(hist)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter_map(|name| name.split('-').nth(1).and_then(|s| s.parse::<usize>().ok()))
                .max()
                .map_or(0, |m| m + 1)
        })
        .unwrap_or(0)
}

impl HistoryBatch {
    /// Snapshot `file` (relative to `dir`) once into `dir/.history/<ts>-<seq>-batch/`, recording
    /// a `.absent` marker when the file does not exist yet so [`HistoryBatch::undo_in_dir`] removes
    /// it cleanly.
    pub fn snapshot_file(&mut self, dir: &std::path::Path, file: &str, ts: i64) -> Result<()> {
        if !self.snapshotted.insert(file.to_owned()) {
            return Ok(());
        }
        let batch_dir = match &self.dir {
            Some(d) => d.clone(),
            None => {
                let hist = dir.join(".history");
                fs::create_dir_all(&hist)?;
                let n = next_history_seq(&hist);
                let d = hist.join(format!("{ts:012}-{n:05}-batch"));
                fs::create_dir_all(&d)?;
                self.dir = Some(d.clone());
                d
            }
        };
        let src = dir.join(file);
        let hist_name = encode_history_name(file);
        if src.exists() {
            fs::copy(&src, batch_dir.join(&hist_name)).with_context(|| format!("snapshot {file}"))?;
        } else {
            fs::write(batch_dir.join(format!("{hist_name}.absent")), b"")
                .with_context(|| format!("snapshot absent {file}"))?;
        }
        Ok(())
    }

    /// Restore the most recent batch snapshot under `dir/.history/`.
    pub fn undo_in_dir(dir: &std::path::Path) -> Result<Option<String>> {
        let hist = dir.join(".history");
        let mut names: Vec<String> = fs::read_dir(&hist)
            .map(|r| r.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        names.sort();
        let Some(last) = names.pop() else { return Ok(None) };
        let path = hist.join(&last);
        if !path.is_dir() {
            return Ok(None);
        }
        let mut restored: Vec<String> = Vec::new();
        let mut entries: Vec<String> = fs::read_dir(&path)
            .map(|r| r.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        entries.sort();
        for entry in entries {
            if let Some(raw_orig) = entry.strip_suffix(".absent") {
                let orig = decode_history_name(raw_orig);
                let target = dir.join(&orig);
                if target.exists() {
                    fs::remove_file(&target)?;
                }
                restored.push(orig);
            } else {
                let orig = decode_history_name(&entry);
                let dest = dir.join(&orig);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(path.join(&entry), &dest)?;
                restored.push(orig);
            }
        }
        fs::remove_dir_all(&path)?;
        let label = match restored.len() {
            0 => "snapshot".to_owned(),
            1 => restored.remove(0),
            n => format!("{n} files"),
        };
        Ok(Some(label))
    }

    /// Number of batch snapshots currently stored under `dir/.history/`.
    pub fn history_len_in_dir(dir: &std::path::Path) -> usize {
        fs::read_dir(dir.join(".history")).map(|r| r.count()).unwrap_or(0)
    }

    /// Keep at most `max_keep` newest snapshots under `dir/.history/`, pruning oldest entries.
    pub fn prune_history_in_dir(dir: &std::path::Path, max_keep: usize) {
        let hist = dir.join(".history");
        let mut names: Vec<String> = fs::read_dir(&hist)
            .map(|r| r.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        if names.len() <= max_keep {
            return;
        }
        names.sort();
        let drop_n = names.len() - max_keep;
        for old in names.into_iter().take(drop_n) {
            let p = hist.join(old);
            let _ = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
        }
    }
}

impl Memory {
    pub fn new(dir: impl Into<PathBuf>) -> Memory {
        Memory { dir: dir.into() }
    }

    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(self.dir.join(".history"))?;
        if !self.dir.join(INDEX).exists() {
            self.rebuild_index()?;
        }
        Ok(())
    }

    /// Topic files (not the index), fixed files first.
    pub fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.dir)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| n.ends_with(".md") && n != INDEX && !n.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default();
        names.sort_by_key(|n| (FIXED_FILES.iter().position(|f| f == n).unwrap_or(usize::MAX), n.clone()));
        names
    }

    /// Optional subsystem synthesis hub files under `memory/hubs/*.md`, sorted alphabetically.
    pub fn hub_files(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.dir.join(HUBS_DIR))
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| n.ends_with(".md") && !n.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// Read active subsystem hub files enforcing [`HUBS_MAX_FILES`], [`HUB_MAX_CHARS`], and
    /// [`HUBS_TOTAL_MAX_CHARS`] on read (even when files were placed in `memory/hubs/` outside
    /// [`Memory::write_hub`]). Empty, oversized, or over-budget hubs are skipped so `MEMORY.md`,
    /// worker briefs, and search stay strictly bounded.
    pub fn bounded_hubs(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut total_chars = 0usize;
        for file in self.hub_files() {
            if out.len() >= HUBS_MAX_FILES {
                break;
            }
            let text = self.read(&format!("{HUBS_DIR}/{file}"));
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let chars = trimmed.chars().count();
            if chars > HUB_MAX_CHARS || total_chars + chars > HUBS_TOTAL_MAX_CHARS {
                continue;
            }
            total_chars += chars;
            out.push((file, text));
        }
        out
    }

    /// Optional archived memory files under `memory/archive/*.md`, sorted alphabetically.
    pub fn archive_files(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.dir.join(ARCHIVE_DIR))
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| n.ends_with(".md") && !n.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// All user-editable memory files for Settings > Memory: topic files, all subsystem hub files
    /// on disk (`hubs/*.md`, including any oversized or over-cap files so the user can edit or
    /// delete them), and archived files (`archive/*.md`), each as `(relative_path, content)`.
    pub fn all_editable_files(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self.files().into_iter().map(|f| (f.clone(), self.read(&f))).collect();
        for f in self.hub_files() {
            let rel = format!("{HUBS_DIR}/{f}");
            let text = self.read(&rel);
            out.push((rel, text));
        }
        for f in self.archive_files() {
            let rel = format!("{ARCHIVE_DIR}/{f}");
            let text = self.read(&rel);
            out.push((rel, text));
        }
        out
    }

    /// Active topic files indexed in `MEMORY.md` (excludes `archive.md`).
    pub fn active_files(&self) -> Vec<String> {
        self.files().into_iter().filter(|f| f != ARCHIVE_FILE).collect()
    }

    pub fn read(&self, file: &str) -> String {
        fs::read_to_string(self.dir.join(file)).unwrap_or_default()
    }

    pub fn read_hub(&self, name: &str) -> String {
        let Ok(file) = safe_hub_file(name) else { return String::new() };
        fs::read_to_string(self.dir.join(HUBS_DIR).join(file)).unwrap_or_default()
    }

    /// Write or update a concise subsystem synthesis hub under `memory/hubs/<slug>.md`.
    /// Enforces [`HUBS_MAX_FILES`], [`HUB_MAX_CHARS`], and [`HUBS_TOTAL_MAX_CHARS`] to prevent
    /// Borges 1:1 map bloat. Snapshots any existing file for [`Memory::undo`] and rebuilds `MEMORY.md`.
    pub fn write_hub(&self, name: &str, text: &str, ts: i64) -> Result<String> {
        self.write_hub_inner(name, text, ts, None)
    }

    /// Write or update a subsystem synthesis hub as part of a shared [`HistoryBatch`] so one
    /// [`Memory::undo`] reverts the entire pass (including removing newly created hub files).
    pub fn write_hub_in_batch(&self, name: &str, text: &str, ts: i64, batch: &mut HistoryBatch) -> Result<String> {
        self.write_hub_inner(name, text, ts, Some(batch))
    }

    fn write_hub_inner(&self, name: &str, text: &str, ts: i64, batch: Option<&mut HistoryBatch>) -> Result<String> {
        let file = safe_hub_file(name)?;
        let trimmed = text.trim();
        anyhow::ensure!(!trimmed.is_empty(), "hub note needs content");
        let chars = trimmed.chars().count();
        anyhow::ensure!(
            chars <= HUB_MAX_CHARS,
            "hub note `{file}` exceeds {HUB_MAX_CHARS} characters ({chars}); keep hubs concise and link to topic-file sections instead of duplicating content"
        );
        let existing = self.hub_files();
        let is_update = existing.iter().any(|f| f == &file);
        anyhow::ensure!(
            is_update || existing.len() < HUBS_MAX_FILES,
            "at most {HUBS_MAX_FILES} subsystem hub notes are allowed; update or delete an existing hub first"
        );
        let other_chars: usize = existing
            .iter()
            .filter(|f| *f != &file)
            .map(|f| self.read(&format!("{HUBS_DIR}/{f}")).trim().chars().count())
            .sum();
        anyhow::ensure!(
            other_chars + chars <= HUBS_TOTAL_MAX_CHARS,
            "total hub notes size ({}) would exceed {HUBS_TOTAL_MAX_CHARS} characters; tighten hub notes first",
            other_chars + chars
        );
        let rel = format!("{HUBS_DIR}/{file}");
        match batch {
            Some(b) => self.snapshot_batch(&rel, ts, b)?,
            None => self.snapshot(&rel, ts)?,
        }
        fs::create_dir_all(self.dir.join(HUBS_DIR))?;
        write_atomic(&self.dir.join(&rel), format!("{trimmed}\n").as_bytes())?;
        self.rebuild_index()?;
        Ok(file)
    }

    /// Delete a subsystem synthesis hub under `memory/hubs/<slug>.md` (snapshotted for undo).
    pub fn delete_hub(&self, name: &str, ts: i64) -> Result<bool> {
        self.delete_hub_inner(name, ts, None)
    }

    /// Delete a subsystem synthesis hub as part of a shared [`HistoryBatch`].
    pub fn delete_hub_in_batch(&self, name: &str, ts: i64, batch: &mut HistoryBatch) -> Result<bool> {
        self.delete_hub_inner(name, ts, Some(batch))
    }

    fn delete_hub_inner(&self, name: &str, ts: i64, batch: Option<&mut HistoryBatch>) -> Result<bool> {
        let file = safe_hub_file(name)?;
        let rel = format!("{HUBS_DIR}/{file}");
        let path = self.dir.join(&rel);
        if !path.exists() {
            return Ok(false);
        }
        match batch {
            Some(b) => self.snapshot_batch(&rel, ts, b)?,
            None => self.snapshot(&rel, ts)?,
        }
        let _ = fs::remove_file(&path);
        self.rebuild_index()?;
        Ok(true)
    }

    pub fn index(&self) -> String {
        self.read(INDEX)
    }
    pub fn preferences(&self) -> String {
        self.read("preferences.md")
    }
    pub fn sections(&self, file: &str) -> Vec<Section> {
        parse_sections(&self.read(file))
    }

    fn snapshot(&self, file: &str, ts: i64) -> Result<()> {
        let src = self.dir.join(file);
        if src.exists() {
            let hist = self.dir.join(".history");
            fs::create_dir_all(&hist)?;
            // A monotonic suffix keeps several writes within one second distinct and ordered.
            let n = next_history_seq(&hist);
            let hist_name = file.replace('/', "__");
            fs::copy(&src, hist.join(format!("{ts:012}-{n:05}-{hist_name}"))).with_context(|| format!("snapshot {file}"))?;
        }
        Ok(())
    }

    fn ensure_batch_dir(&self, ts: i64, batch: &mut HistoryBatch) -> Result<PathBuf> {
        match &batch.dir {
            Some(d) => Ok(d.clone()),
            None => {
                let hist = self.dir.join(".history");
                fs::create_dir_all(&hist)?;
                let n = next_history_seq(&hist);
                let d = hist.join(format!("{ts:012}-{n:05}-batch"));
                fs::create_dir_all(&d)?;
                batch.dir = Some(d.clone());
                Ok(d)
            }
        }
    }

    /// Snapshot `file` once into an atomic multi-file `.history/<ts>-<seq>-batch/` directory so
    /// one `undo()` restores every file touched by a dreaming pass or cross-file operation
    /// (including removing files created for the first time, via a `.absent` marker).
    fn snapshot_batch(&self, file: &str, ts: i64, batch: &mut HistoryBatch) -> Result<()> {
        if !batch.snapshotted.insert(file.to_owned()) {
            return Ok(());
        }
        let batch_dir = self.ensure_batch_dir(ts, batch)?;
        let src = self.dir.join(file);
        let hist_name = encode_history_name(file);
        if src.exists() {
            fs::copy(&src, batch_dir.join(&hist_name)).with_context(|| format!("snapshot {file}"))?;
        } else {
            fs::write(batch_dir.join(format!("{hist_name}.absent")), b"").with_context(|| format!("snapshot absent {file}"))?;
        }
        Ok(())
    }

    /// Record a tombstone added by this batch so `undo()` removes only the batch's own tombstone
    /// entries without clobbering tombstones added or cleared after the batch.
    fn record_batch_tombstone(&self, tomb: &Tombstone, ts: i64, batch: &mut HistoryBatch) -> Result<()> {
        let batch_dir = self.ensure_batch_dir(ts, batch)?;
        append_jsonl(&batch_dir.join(BATCH_TOMBSTONES_FILE), tomb)
    }

    fn revert_batch_tombstones(&self, added_path: &std::path::Path) -> Result<()> {
        let mut to_remove: Vec<Tombstone> = read_jsonl(added_path);
        if to_remove.is_empty() {
            return Ok(());
        }
        let path = self.dir.join("tombstones.jsonl");
        let all: Vec<Row<Tombstone>> = read_rows(&path);
        let mut kept: Vec<Row<Tombstone>> = Vec::with_capacity(all.len());
        for row in all {
            if let Some(t) = row.known()
                && let Some(pos) = to_remove.iter().position(|r| r.title == t.title && r.ts == t.ts)
            {
                to_remove.remove(pos);
                continue;
            }
            kept.push(row);
        }
        if kept.is_empty() {
            if path.exists() {
                fs::remove_file(&path)?;
            }
        } else {
            write_rows(&path, &kept)?;
        }
        Ok(())
    }

    /// Add or replace a section with optional hook, scoping, rejected alternatives, provenance, and
    /// verification metadata. When replacing an existing section and `meta.source` is `None`,
    /// any existing `source` on that section is preserved.
    pub fn remember_with_meta(
        &self,
        file: &str,
        title: &str,
        content: &str,
        kind: MemoryKind,
        meta: SectionMeta<'_>,
        ts: i64,
    ) -> Result<()> {
        self.remember_with_meta_and_tier_inner(file, title, content, kind, meta, None, ts, None)
    }

    /// Add or replace a section as part of a shared [`HistoryBatch`] so one [`Memory::undo`]
    /// reverts the entire dreaming pass.
    #[expect(clippy::too_many_arguments, reason = "explicit metadata arguments keep call sites clear without a throwaway builder")]
    pub fn remember_with_meta_in_batch(
        &self,
        file: &str,
        title: &str,
        content: &str,
        kind: MemoryKind,
        meta: SectionMeta<'_>,
        ts: i64,
        batch: &mut HistoryBatch,
    ) -> Result<()> {
        self.remember_with_meta_and_tier_inner(file, title, content, kind, meta, None, ts, Some(batch))
    }

    /// Add or replace a section with full metadata and an optional explicit injection tier in a
    /// single snapshot/write.
    #[expect(clippy::too_many_arguments, reason = "explicit metadata arguments keep call sites clear without a throwaway builder")]
    pub fn remember_with_meta_and_tier(
        &self,
        file: &str,
        title: &str,
        content: &str,
        kind: MemoryKind,
        meta: SectionMeta<'_>,
        tier: Option<MemoryTier>,
        ts: i64,
    ) -> Result<()> {
        self.remember_with_meta_and_tier_inner(file, title, content, kind, meta, tier, ts, None)
    }

    #[expect(clippy::too_many_arguments, reason = "explicit metadata arguments keep call sites clear without a throwaway builder")]
    fn remember_with_meta_and_tier_inner(
        &self,
        file: &str,
        title: &str,
        content: &str,
        kind: MemoryKind,
        meta: SectionMeta<'_>,
        tier: Option<MemoryTier>,
        ts: i64,
        batch: Option<&mut HistoryBatch>,
    ) -> Result<()> {
        anyhow::ensure!(!title.trim().is_empty(), "memory entry needs a title");
        anyhow::ensure!(!content.trim().is_empty(), "memory entry needs content");
        match batch {
            Some(b) => self.snapshot_batch(file, ts, b)?,
            None => self.snapshot(file, ts)?,
        }
        let mut sections = self.sections(file);
        let existing_tier = sections
            .iter()
            .find(|s| norm(&s.title) == norm(title))
            .map_or(MemoryTier::Active, |s| s.tier);
        let mut entry = Section {
            title: title.trim().replace('\n', " "),
            kind,
            hook: meta.hook.map(str::trim).filter(|h| !h.is_empty()).map(|h| clip(h, 140)).unwrap_or_else(|| clip(content.trim().lines().next().unwrap_or(""), 100)),
            tier: tier.unwrap_or(existing_tier),
            paths: clean_paths(meta.paths),
            rejected_alternatives: clean_rejected(meta.rejected_alternatives),
            source: clean_source(meta.source),
            source_turn: meta.source_turn.filter(|&n| n > 0),
            cue: clean_cue(meta.cue),
            evidence: clean_evidence(meta.evidence),
            confidence: meta.confidence,
            verified: clean_verified(meta.verified),
            content: content.trim().to_owned(),
        };
        match sections.iter_mut().find(|s| norm(&s.title) == norm(title)) {
            Some(s) => {
                if entry.source.is_none() {
                    entry.source = s.source.clone();
                }
                if entry.source_turn.is_none() {
                    entry.source_turn = s.source_turn;
                }
                if entry.cue.is_none() {
                    entry.cue = s.cue.clone();
                }
                if entry.evidence.is_none() {
                    entry.evidence = s.evidence.clone();
                }
                if entry.confidence.is_none() {
                    entry.confidence = s.confidence;
                }
                *s = entry;
            }
            None => sections.push(entry),
        }
        write_atomic(&self.dir.join(file), render_sections(file, &sections).as_bytes())?;
        self.clear_tombstone(title);
        self.unarchive_title(file, title);
        self.rebuild_index()
    }

    fn unarchive_title(&self, file: &str, title: &str) {
        let file = safe_file(Some(file), None);
        let path = self.dir.join(ARCHIVE_DIR).join(&file);
        if !path.exists() {
            return;
        }
        let archived = parse_sections(&fs::read_to_string(&path).unwrap_or_default());
        let kept: Vec<Section> = archived.iter().filter(|s| norm(&s.title) != norm(title)).cloned().collect();
        if kept.len() != archived.len() {
            if kept.is_empty() {
                let _ = fs::remove_file(&path);
            } else {
                let _ = write_atomic(&path, render_sections(&file, &kept).as_bytes());
            }
        }
    }

    /// Remove a section by title (from `file`, or from every file when `None`). Returns how many
    /// sections were removed. Also removes any archived copy and leaves a tombstone so the fact
    /// is never re-captured or surfaced by [`Memory::search`].
    pub fn forget(&self, file: Option<&str>, title: &str, ts: i64) -> Result<usize> {
        let mut batch = HistoryBatch::new();
        let mut touched = Vec::new();
        let removed = self.forget_inner(file, title, ts, true, &mut batch, &mut touched)?;
        self.rebuild_index()?;
        Ok(removed)
    }

    fn forget_inner(
        &self,
        file: Option<&str>,
        title: &str,
        ts: i64,
        tombstone_if_empty: bool,
        batch: &mut HistoryBatch,
        touched: &mut Vec<String>,
    ) -> Result<usize> {
        anyhow::ensure!(!title.trim().is_empty(), "forget needs a title");
        let mut removed = 0;
        let files = match file {
            Some(f) => vec![f.to_owned()],
            None => self.files(),
        };
        for f in files {
            let sections = self.sections(&f);
            let kept: Vec<Section> = sections.iter().filter(|s| norm(&s.title) != norm(title)).cloned().collect();
            if kept.len() != sections.len() {
                self.snapshot_batch(&f, ts, batch)?;
                removed += sections.len() - kept.len();
                write_atomic(&self.dir.join(&f), render_sections(&f, &kept).as_bytes())?;
                if !touched.contains(&f) {
                    touched.push(f.clone());
                }
            }
            self.unarchive_title(&f, title);
        }
        if file.is_none() {
            for f in self.archive_files() {
                self.unarchive_title(&f, title);
            }
        }
        if removed > 0 || tombstone_if_empty {
            let tomb = Tombstone { title: norm(title), ts };
            if removed > 0 {
                self.record_batch_tombstone(&tomb, ts, batch)?;
            }
            append_jsonl(&self.dir.join("tombstones.jsonl"), &tomb)?;
        }
        Ok(removed)
    }

    pub fn is_tombstoned(&self, title: &str) -> bool {
        read_jsonl::<Tombstone>(&self.dir.join("tombstones.jsonl")).iter().any(|t| t.title == norm(title))
    }

    fn clear_tombstone(&self, title: &str) {
        let path = self.dir.join("tombstones.jsonl");
        let all: Vec<Row<Tombstone>> = read_rows(&path);
        let kept: Vec<&Row<Tombstone>> = all.iter().filter(|r| r.known().is_none_or(|t| t.title != norm(title))).collect();
        if kept.len() != all.len() {
            let _ = write_rows(&path, &kept.into_iter().cloned().collect::<Vec<_>>());
        }
    }

    /// A user edit from Settings > Memory: replace a topic file, hub note (`hubs/*.md`), or
    /// archive file (`archive/*.md`).
    pub fn write_file(&self, file: &str, text: &str, ts: i64) -> Result<()> {
        let trimmed = file.trim();
        if let Some(hub_rel) = trimmed.strip_prefix("hubs/") {
            anyhow::ensure!(!hub_rel.contains(".."), "invalid hub path: {file}");
            self.write_hub(hub_rel, text, ts)?;
            return Ok(());
        }
        if let Some(arch_rel) = trimmed.strip_prefix("archive/") {
            anyhow::ensure!(!arch_rel.contains(".."), "invalid archive path: {file}");
            let arch_file = safe_file(Some(arch_rel), None);
            let rel = format!("{ARCHIVE_DIR}/{arch_file}");
            self.snapshot(&rel, ts)?;
            fs::create_dir_all(self.dir.join(ARCHIVE_DIR))?;
            write_atomic(&self.dir.join(&rel), text.as_bytes())?;
            return Ok(());
        }
        let file = safe_file(Some(trimmed), None);
        self.snapshot(&file, ts)?;
        write_atomic(&self.dir.join(&file), text.as_bytes())?;
        self.rebuild_index()
    }

    pub fn delete_file(&self, file: &str, ts: i64) -> Result<()> {
        let trimmed = file.trim();
        if let Some(hub_rel) = trimmed.strip_prefix("hubs/") {
            anyhow::ensure!(!hub_rel.contains(".."), "invalid hub path: {file}");
            self.delete_hub(hub_rel, ts)?;
            return Ok(());
        }
        if let Some(arch_rel) = trimmed.strip_prefix("archive/") {
            anyhow::ensure!(!arch_rel.contains(".."), "invalid archive path: {file}");
            let arch_file = safe_file(Some(arch_rel), None);
            let rel = format!("{ARCHIVE_DIR}/{arch_file}");
            self.snapshot(&rel, ts)?;
            let _ = fs::remove_file(self.dir.join(&rel));
            return Ok(());
        }
        let file = safe_file(Some(trimmed), None);
        self.snapshot(&file, ts)?;
        let _ = fs::remove_file(self.dir.join(&file));
        self.rebuild_index()
    }

    /// Restore the most recent history snapshot (single file or multi-file batch, including topic,
    /// hub, or archive files). Returns a short description of what was restored.
    pub fn undo(&self) -> Result<Option<String>> {
        let hist = self.dir.join(".history");
        let mut names: Vec<String> = fs::read_dir(&hist).map(|r| r.flatten().filter_map(|e| e.file_name().into_string().ok()).collect()).unwrap_or_default();
        names.sort();
        let Some(last) = names.pop() else { return Ok(None) };
        let path = hist.join(&last);
        if path.is_dir() {
            let mut restored: Vec<String> = Vec::new();
            let mut entries: Vec<String> = fs::read_dir(&path)
                .map(|r| r.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
                .unwrap_or_default();
            entries.sort();
            for entry in entries {
                if entry == BATCH_TOMBSTONES_FILE {
                    self.revert_batch_tombstones(&path.join(&entry))?;
                } else if let Some(raw_orig) = entry.strip_suffix(".absent") {
                    let orig = decode_history_name(raw_orig);
                    let target = self.dir.join(&orig);
                    if target.exists() {
                        fs::remove_file(&target)?;
                    }
                    if orig != "tombstones.jsonl" {
                        restored.push(orig);
                    }
                } else {
                    let orig = decode_history_name(&entry);
                    let dest = self.dir.join(&orig);
                    if let Some(parent) = dest.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::copy(path.join(&entry), &dest)?;
                    if orig != "tombstones.jsonl" {
                        restored.push(orig);
                    }
                }
            }
            fs::remove_dir_all(&path)?;
            self.rebuild_index()?;
            let label = match restored.len() {
                0 => "memory".to_owned(),
                1 => restored.remove(0),
                n => format!("{n} files"),
            };
            return Ok(Some(label));
        }
        // `<ts>-<seq>-<file>` (`hubs__<name>.md` / `archive__<name>.md` decode back to subdirs).
        let raw_file = last.splitn(3, '-').nth(2).unwrap_or("");
        anyhow::ensure!(!raw_file.is_empty(), "bad history entry {last}");
        let file = decode_history_name(raw_file);
        let dest = self.dir.join(&file);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&path, &dest)?;
        fs::remove_file(&path)?;
        if !file.starts_with(&format!("{HUBS_DIR}/")) && !file.starts_with(&format!("{ARCHIVE_DIR}/")) {
            for s in self.sections(&file) {
                self.unarchive_title(&file, &s.title);
            }
        }
        self.rebuild_index()?;
        Ok(Some(file))
    }

    pub fn history_len(&self) -> usize {
        fs::read_dir(self.dir.join(".history")).map(|r| r.count()).unwrap_or(0)
    }

    pub fn push_candidate(&self, c: &Candidate) -> Result<()> {
        if self.is_tombstoned(&c.title) {
            return Ok(());
        }
        append_jsonl(&self.dir.join("inbox.jsonl"), c)
    }

    /// The first `n` pending candidates, left in place until [`Memory::drop_inbox`] is called
    /// after a successful commit.
    pub fn peek_inbox(&self, n: usize) -> Vec<Candidate> {
        read_jsonl::<Candidate>(&self.dir.join("inbox.jsonl")).into_iter().take(n).collect()
    }

    /// The first `n` urgent (fast-path) pending candidates after skipping the first `skip` known
    /// rows (used when an offline dreaming pass holds a snapshot of the leading `skip` rows), left
    /// in place until [`Memory::drop_urgent_inbox_after`] is called after the report turn succeeds.
    pub fn peek_urgent_inbox_after(&self, skip: usize, n: usize) -> Vec<Candidate> {
        read_jsonl::<Candidate>(&self.dir.join("inbox.jsonl")).into_iter().skip(skip).filter(Candidate::is_urgent).take(n).collect()
    }

    /// Remove the first `n` candidates (the ones a successful dreaming pass has consolidated).
    pub fn drop_inbox(&self, n: usize) {
        if n == 0 {
            return;
        }
        let path = self.dir.join("inbox.jsonl");
        // The first `n` rows this build knows go; a line it cannot read stays where it is.
        let mut seen = 0;
        let rest: Vec<Row<Candidate>> = read_rows::<Row<Candidate>>(&path)
            .into_iter()
            .filter(|r| {
                if r.known().is_some() {
                    seen += 1;
                }
                r.known().is_none() || seen > n
            })
            .collect();
        if rest.is_empty() {
            let _ = fs::remove_file(&path);
        } else {
            let _ = write_rows(&path, &rest);
        }
    }

    /// Remove the first `n` urgent (fast-path) candidates appearing after the first `skip` known
    /// rows, leaving the leading `skip` rows, routine candidates, and unknown rows intact.
    pub fn drop_urgent_inbox_after(&self, skip: usize, n: usize) {
        if n == 0 {
            return;
        }
        let path = self.dir.join("inbox.jsonl");
        let mut known_seen = 0;
        let mut dropped = 0;
        let rest: Vec<Row<Candidate>> = read_rows::<Row<Candidate>>(&path)
            .into_iter()
            .filter(|r| match r.known() {
                Some(c) => {
                    known_seen += 1;
                    if known_seen > skip && c.is_urgent() && dropped < n {
                        dropped += 1;
                        false
                    } else {
                        true
                    }
                }
                None => true,
            })
            .collect();
        if rest.is_empty() {
            let _ = fs::remove_file(&path);
        } else {
            let _ = write_rows(&path, &rest);
        }
    }

    pub fn over_budget(&self) -> bool {
        let idx = self.index();
        idx.lines().count() > INDEX_MAX_LINES || idx.len() > INDEX_MAX_CHARS
    }
}
