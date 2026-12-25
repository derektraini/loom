//! Dream operations, deterministic linting, patch application, and curation logging.

use super::format::{
    clean_meta_value, clean_paths, clean_rejected, norm, render_sections, safe_file,
    split_paths_meta,
};
use super::paths::{glob_match, normalize_rel};
use super::types::{
    effective_backfill_kind, should_auto_scope, CurationLogEntry, DreamOp, DreamReport,
    HistoryBatch, MemoryKind, MemoryLintFinding, MemoryLintKind, MemoryPatch, MemoryTier, Section,
    ARCHIVE_FILE, BACKFILL_FILES, CURATION_LOG, HOOK_MAX_CHARS, MAX_DREAM_OPS,
};
use super::{is_global_only_file, rollback_files, write_memory_file, Memory};
use crate::model::clip;
use crate::store::{append_jsonl, read_jsonl, write_atomic};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

impl Memory {
    fn update_hook_inner(
        &self,
        file: &str,
        title: &str,
        hook: &str,
        ts: i64,
        batch: &mut HistoryBatch,
        touched: &mut Vec<String>,
    ) -> Result<()> {
        let file = safe_file(Some(file), None);
        anyhow::ensure!(file != ARCHIVE_FILE, "cannot update_hook in {ARCHIVE_FILE}");
        let hook = clean_meta_value(hook, 140);
        anyhow::ensure!(!hook.is_empty(), "update_hook needs a non-empty hook");
        let mut sections = self.sections(&file);
        let target = sections
            .iter_mut()
            .find(|s| norm(&s.title) == norm(title))
            .with_context(|| format!("entry \"{title}\" not found in {file}"))?;
        if target.hook == hook {
            return Ok(());
        }
        self.snapshot_batch(&file, ts, batch)?;
        target.hook = hook;
        write_atomic(&self.dir.join(&file), render_sections(&file, &sections).as_bytes())?;
        if !touched.contains(&file) {
            touched.push(file);
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments, reason = "explicit operation fields match DreamOp::AddPaths")]
    fn add_paths_inner(
        &self,
        file: &str,
        title: &str,
        paths: &[String],
        replace: bool,
        ts: i64,
        batch: &mut HistoryBatch,
        touched: &mut Vec<String>,
    ) -> Result<()> {
        let file = safe_file(Some(file), None);
        anyhow::ensure!(file != ARCHIVE_FILE, "cannot add_paths in {ARCHIVE_FILE}");
        anyhow::ensure!(!is_global_only_file(&file), "cannot attach paths= to global file {file}");
        let incoming = clean_paths(paths);
        if !replace {
            anyhow::ensure!(!incoming.is_empty(), "add_paths needs at least one valid path glob");
        }
        let mut sections = self.sections(&file);
        let target = sections
            .iter_mut()
            .find(|s| norm(&s.title) == norm(title))
            .with_context(|| format!("entry \"{title}\" not found in {file}"))?;
        let merged = if replace {
            incoming
        } else {
            let mut merged = target.paths.clone();
            for p in incoming {
                if !merged.contains(&p) {
                    merged.push(p);
                }
            }
            clean_paths(&merged)
        };
        if merged == target.paths {
            return Ok(());
        }
        self.snapshot_batch(&file, ts, batch)?;
        target.paths = merged;
        write_atomic(&self.dir.join(&file), render_sections(&file, &sections).as_bytes())?;
        if !touched.contains(&file) {
            touched.push(file);
        }
        Ok(())
    }

    fn demote_archive_inner(
        &self,
        file: &str,
        title: &str,
        reason: Option<&str>,
        ts: i64,
        batch: &mut HistoryBatch,
        touched: &mut Vec<String>,
    ) -> Result<()> {
        let file = safe_file(Some(file), None);
        anyhow::ensure!(file != ARCHIVE_FILE, "entry is already in {ARCHIVE_FILE}");
        let mut sections = self.sections(&file);
        let pos = sections
            .iter()
            .position(|s| norm(&s.title) == norm(title))
            .with_context(|| format!("entry \"{title}\" not found in {file}"))?;
        let mut moved = sections.remove(pos);
        if let Some(why) = reason.map(str::trim).filter(|r| !r.is_empty()) {
            let note = format!("\n\n_Archived from `{file}`: {}_", clip(why, 180));
            moved.content.push_str(&note);
        }
        let archive_path = self.dir.join(ARCHIVE_FILE);
        let archive_prev = fs::read(&archive_path).ok();
        self.snapshot_batch(ARCHIVE_FILE, ts, batch)?;
        self.snapshot_batch(&file, ts, batch)?;
        let mut archived = self.sections(ARCHIVE_FILE);
        if archived.iter().any(|s| norm(&s.title) == norm(&moved.title)) {
            let base = moved.title.clone();
            let mut n = 2usize;
            loop {
                let candidate = format!("{base} (archived {n})");
                if !archived.iter().any(|s| norm(&s.title) == norm(&candidate)) {
                    moved.title = candidate;
                    break;
                }
                n += 1;
            }
        }
        archived.push(moved);
        write_memory_file(&archive_path, render_sections(ARCHIVE_FILE, &archived).as_bytes())?;
        if let Err(err) = write_memory_file(&self.dir.join(&file), render_sections(&file, &sections).as_bytes()) {
            rollback_files(&[(archive_path, archive_prev)]);
            return Err(err);
        }
        if !touched.contains(&file) {
            touched.push(file);
        }
        if !touched.iter().any(|f| f == ARCHIVE_FILE) {
            touched.push(ARCHIVE_FILE.to_owned());
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments, reason = "explicit operation fields match DreamOp::MarkVerified")]
    fn mark_verified_inner(
        &self,
        file: &str,
        title: &str,
        verified: Option<&str>,
        hook: Option<&str>,
        content: Option<&str>,
        ts: i64,
        batch: &mut HistoryBatch,
        touched: &mut Vec<String>,
    ) -> Result<()> {
        let file = safe_file(Some(file), None);
        anyhow::ensure!(file != ARCHIVE_FILE, "cannot mark_verified in {ARCHIVE_FILE}");
        let mut sections = self.sections(&file);
        let target = sections
            .iter_mut()
            .find(|s| norm(&s.title) == norm(title))
            .with_context(|| format!("entry \"{title}\" not found in {file}"))?;
        let stamp = verified
            .map(|v| clean_meta_value(v, 80))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| format!("ts:{ts}"));
        self.snapshot_batch(&file, ts, batch)?;
        target.verified = Some(stamp);
        if let Some(h) = hook.map(|h| clean_meta_value(h, 140)).filter(|h| !h.is_empty()) {
            target.hook = h;
        }
        if let Some(c) = content.map(str::trim).filter(|c| !c.is_empty()) {
            target.content = c.to_owned();
        }
        write_atomic(&self.dir.join(&file), render_sections(&file, &sections).as_bytes())?;
        if !touched.contains(&file) {
            touched.push(file);
        }
        Ok(())
    }

    fn collect_merge_sources(
        &self,
        target_file: &str,
        target_norm: &str,
        source_titles: &[String],
        source_file_safe: Option<&str>,
    ) -> Result<MergeCollected> {
        let src_norms: HashSet<String> = source_titles.iter().map(|t| norm(t)).filter(|t| !t.is_empty()).collect();
        let search_files: Vec<String> = match source_file_safe {
            Some(sf) if sf != target_file => vec![target_file.to_owned(), sf.to_owned()],
            _ => vec![target_file.to_owned()],
        };
        let mut matched_any = false;
        let mut matched_sources: HashSet<String> = HashSet::new();
        let mut collected = MergeCollected {
            inherited_kind: None,
            inherited_paths: Vec::new(),
            inherited_rejected: Vec::new(),
            removals_by_file: BTreeMap::new(),
        };
        for f in &search_files {
            if f == ARCHIVE_FILE {
                continue;
            }
            let mut kept = Vec::new();
            let mut removed_here = false;
            for s in self.sections(f) {
                let sn = norm(&s.title);
                let is_target_here = f == target_file && sn == target_norm;
                let is_source = src_norms.contains(&sn);
                if is_target_here || is_source {
                    matched_any = true;
                    if is_source {
                        matched_sources.insert(sn);
                    }
                    collected.inherit_from(&s);
                    if is_target_here {
                        kept.push(s);
                    } else {
                        removed_here = true;
                    }
                } else {
                    kept.push(s);
                }
            }
            if removed_here {
                collected.removals_by_file.insert(f.clone(), kept);
            }
        }
        anyhow::ensure!(matched_any, "merge matched no existing target or source entries");
        let missing_sources: Vec<&str> = source_titles
            .iter()
            .filter(|t| {
                let n = norm(t);
                !n.is_empty() && n != target_norm && !matched_sources.contains(&n)
            })
            .map(String::as_str)
            .collect();
        anyhow::ensure!(missing_sources.is_empty(), "merge source_title(s) not found: {}", missing_sources.join(", "));
        Ok(collected)
    }

    fn commit_merge_writes(
        &self,
        target_file: &str,
        target_sections: &[Section],
        removals_by_file: BTreeMap<String, Vec<Section>>,
        ts: i64,
        batch: &mut HistoryBatch,
        touched: &mut Vec<String>,
    ) -> Result<()> {
        let target_path = self.dir.join(target_file);
        let target_prev = fs::read(&target_path).ok();
        self.snapshot_batch(target_file, ts, batch)?;
        write_memory_file(&target_path, render_sections(target_file, target_sections).as_bytes())?;
        let mut written: Vec<(PathBuf, Option<Vec<u8>>)> = vec![(target_path, target_prev)];

        for (f, kept) in &removals_by_file {
            let src_path = self.dir.join(f);
            let src_prev = fs::read(&src_path).ok();
            let res = self
                .snapshot_batch(f, ts, batch)
                .and_then(|()| write_memory_file(&src_path, render_sections(f, kept).as_bytes()));
            if let Err(err) = res {
                rollback_files(&written);
                return Err(err);
            }
            written.push((src_path, src_prev));
        }

        if !touched.iter().any(|t| t == target_file) {
            touched.push(target_file.to_owned());
        }
        for f in removals_by_file.into_keys() {
            if !touched.contains(&f) {
                touched.push(f);
            }
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments, reason = "explicit operation fields match DreamOp::Merge")]
    fn merge_entries_inner(
        &self,
        file: &str,
        target_title: &str,
        source_titles: &[String],
        source_file: Option<&str>,
        hook: Option<&str>,
        content: &str,
        kind: Option<MemoryKind>,
        paths: Option<&[String]>,
        rejected_alternatives: Option<&[String]>,
        ts: i64,
        batch: &mut HistoryBatch,
        touched: &mut Vec<String>,
    ) -> Result<()> {
        anyhow::ensure!(!target_title.trim().is_empty(), "merge needs target_title");
        anyhow::ensure!(!content.trim().is_empty(), "merge needs non-empty content");
        let target_file = safe_file(Some(file), kind.as_ref());
        anyhow::ensure!(target_file != ARCHIVE_FILE, "cannot merge into {ARCHIVE_FILE}");
        if is_global_only_file(&target_file) && paths.is_some_and(|p| !clean_paths(p).is_empty()) {
            anyhow::bail!("cannot attach paths= to global file {target_file}");
        }
        let target_norm = norm(target_title);
        if self.is_tombstoned(target_title) {
            anyhow::bail!("refusing to merge into tombstoned title \"{target_title}\"");
        }
        let src_norms: HashSet<String> = source_titles.iter().map(|t| norm(t)).filter(|t| !t.is_empty()).collect();
        let source_file_safe = source_file.map(|sf| safe_file(Some(sf), None));
        for other_file in self.active_files() {
            if other_file == target_file || other_file == ARCHIVE_FILE {
                continue;
            }
            let removed_from_other = source_file_safe.as_deref() == Some(other_file.as_str()) && src_norms.contains(&target_norm);
            if !removed_from_other && self.sections(&other_file).iter().any(|s| norm(&s.title) == target_norm) {
                anyhow::bail!("target_title \"{target_title}\" already exists in {other_file}; pass source_file and include it in source_titles to merge across files");
            }
        }

        let mut collected = self.collect_merge_sources(&target_file, &target_norm, source_titles, source_file_safe.as_deref())?;
        let mut target_sections = collected.removals_by_file.remove(&target_file).unwrap_or_else(|| self.sections(&target_file));
        let entry = Section {
            title: target_title.trim().replace('\n', " "),
            kind: kind.filter(|k| *k != MemoryKind::Unset).or(collected.inherited_kind).unwrap_or(MemoryKind::Reference),
            tier: MemoryTier::Active,
            hook: hook.map(|h| clean_meta_value(h, 140)).filter(|h| !h.is_empty()).unwrap_or_else(|| clip(content.trim().lines().next().unwrap_or(""), 100)),
            paths: if is_global_only_file(&target_file) { Vec::new() } else { clean_paths(paths.unwrap_or(&collected.inherited_paths)) },
            rejected_alternatives: clean_rejected(rejected_alternatives.unwrap_or(&collected.inherited_rejected)),
            source: None,
            source_turn: None,
            cue: None,
            evidence: None,
            confidence: None,
            verified: None,
            content: content.trim().to_owned(),
        };
        if let Some(first_idx) = target_sections.iter().position(|s| norm(&s.title) == target_norm) {
            target_sections[first_idx] = entry;
            let mut i = first_idx + 1;
            while i < target_sections.len() {
                if norm(&target_sections[i].title) == target_norm {
                    target_sections.remove(i);
                } else {
                    i += 1;
                }
            }
        } else {
            target_sections.push(entry);
        }
        self.commit_merge_writes(&target_file, &target_sections, collected.removals_by_file, ts, batch, touched)
    }

    /// Apply a batch of atomic dreaming operations into a caller-supplied [`HistoryBatch`] so
    /// multiple mutation steps in one dreaming pass share a single undo entry.
    ///
    /// Every file touched in the pass is snapshotted once into a single `.history/` batch entry
    /// (with `.absent` markers for newly created files like first-time `archive.md`) so one
    /// `UndoMemory` atomically restores every file to its pre-dreaming state. Invalid operations
    /// are recorded in [`DreamReport::errors`] without aborting valid operations.
    pub fn apply_dream_ops_in_batch(&self, ops: &[DreamOp], ts: i64, batch: &mut HistoryBatch) -> DreamReport {
        let mut report = DreamReport { requested: ops.len(), ..DreamReport::default() };
        for (idx, op) in ops.iter().take(MAX_DREAM_OPS).enumerate() {
            let res: Result<()> = match op {
                DreamOp::Merge { file, target_title, source_titles, source_file, hook, content, kind, paths, rejected_alternatives } => self.merge_entries_inner(
                    file,
                    target_title,
                    source_titles,
                    source_file.as_deref(),
                    hook.as_deref(),
                    content,
                    kind.clone(),
                    paths.as_deref(),
                    rejected_alternatives.as_deref(),
                    ts,
                    batch,
                    &mut report.files_touched,
                ),
                DreamOp::UpdateHook { file, title, hook } => self.update_hook_inner(file, title, hook, ts, batch, &mut report.files_touched),
                DreamOp::AddPaths { file, title, paths, replace } => {
                    self.add_paths_inner(file, title, paths, *replace, ts, batch, &mut report.files_touched)
                }
                DreamOp::DemoteArchive { file, title, reason } => self.demote_archive_inner(file, title, reason.as_deref(), ts, batch, &mut report.files_touched),
                DreamOp::MarkVerified { file, title, verified, hook, content } => {
                    self.mark_verified_inner(file, title, verified.as_deref(), hook.as_deref(), content.as_deref(), ts, batch, &mut report.files_touched)
                }
                DreamOp::Forget { file, title, .. } => {
                    let safe = file.as_deref().map(|f| safe_file(Some(f), None));
                    match self.forget_inner(safe.as_deref(), title, ts, false, batch, &mut report.files_touched) {
                        Ok(n) if n > 0 => Ok(()),
                        Ok(_) => Err(anyhow::anyhow!("entry \"{title}\" not found")),
                        Err(e) => Err(e),
                    }
                }
            };
            match res {
                Ok(()) => report.applied += 1,
                Err(e) => report.errors.push(format!("op[{idx}]: {e}")),
            }
        }
        if ops.len() > MAX_DREAM_OPS {
            report.errors.push(format!(
                "{} op(s) beyond MAX_DREAM_OPS ({MAX_DREAM_OPS}) ignored",
                ops.len() - MAX_DREAM_OPS
            ));
        }
        if report.applied > 0
            && let Err(e) = self.rebuild_index()
        {
            report.errors.push(format!("rebuild_index: {e}"));
        }
        report
    }

    pub fn append_curation_log(&self, entry: &CurationLogEntry) -> Result<()> {
        append_jsonl(&self.dir.join(CURATION_LOG), entry)
    }

    pub fn curation_log(&self) -> Vec<CurationLogEntry> {
        read_jsonl::<CurationLogEntry>(&self.dir.join(CURATION_LOG))
    }

    /// Run the deterministic, zero-token lint pass across active topic files against all configured
    /// repository roots. A `paths=` glob is live when it matches at least one existing file under
    /// **any** valid root in `repo_roots`.
    ///
    /// Checks:
    /// 1. `paths=` globs that match 0 existing files under `repo_roots` (when any valid root exists).
    /// 2. Sections referencing `t-NNNN` alongside `pending` where `t-NNNN` is in `resolved_threads`.
    /// 3. Duplicate normalized titles across different topic files.
    /// 4. Missing, malformed, or oversized (>140 chars) hooks.
    pub fn lint_repos(&self, repo_roots: &[PathBuf], resolved_threads: &HashSet<String>) -> Vec<MemoryLintFinding> {
        let mut findings = Vec::new();
        let valid_roots: Vec<&Path> = repo_roots.iter().map(PathBuf::as_path).filter(|p| p.is_dir()).collect();
        let mut repo_files: Vec<Option<RepoWalk>> = (0..valid_roots.len()).map(|_| None).collect();
        let mut seen_titles: HashMap<String, String> = HashMap::new();
        let mut reported_dups: HashSet<(String, String)> = HashSet::new();

        for file in self.active_files() {
            let text = self.read(&file);
            for sec in parse_raw_sections(&text) {
                lint_dead_paths(&file, &sec, &valid_roots, &mut repo_files, &mut findings);
                lint_stale_pending_threads(&file, &sec, resolved_threads, &mut findings);
                let key = norm(&sec.title);
                if !key.is_empty() {
                    if let Some(first_file) = seen_titles.get(&key) {
                        if first_file != &file && reported_dups.insert((file.clone(), key)) {
                            findings.push(MemoryLintFinding {
                                kind: MemoryLintKind::DuplicateTitle,
                                file: file.clone(),
                                title: sec.title.clone(),
                                detail: format!("duplicate title also exists in {first_file}"),
                            });
                        }
                    } else {
                        seen_titles.insert(key, file.clone());
                    }
                }
                if let Some(reason) = hook_lint_issue(&sec) {
                    findings.push(MemoryLintFinding { kind: MemoryLintKind::InvalidHook, file: file.clone(), title: sec.title.clone(), detail: reason });
                }
            }
        }
        findings
    }

    /// Collect all distinct `t-NNNN` thread ids referenced across active topic files.
    pub fn referenced_threads(&self) -> Vec<String> {
        let mut out = Vec::new();
        for file in self.active_files() {
            for tid in extract_thread_refs(&self.read(&file)) {
                if !out.contains(&tid) {
                    out.push(tid);
                }
            }
        }
        out.sort();
        out
    }

    /// Apply a batch of [`MemoryPatch`] operations into a shared [`HistoryBatch`].
    pub fn apply_patches_in_batch(&self, patches: &[MemoryPatch], ts: i64, batch: &mut HistoryBatch) -> Result<usize> {
        let mut by_file: std::collections::BTreeMap<String, Vec<(String, Vec<String>)>> = std::collections::BTreeMap::new();
        let known = self.active_files();
        for patch in patches {
            match patch {
                MemoryPatch::AddPaths { file, title, paths } => {
                    let safe = safe_file(Some(file), None);
                    if !known.contains(&safe) || !BACKFILL_FILES.contains(&safe.as_str()) {
                        continue;
                    }
                    let cleaned = clean_paths(paths);
                    if title.trim().is_empty() || cleaned.is_empty() {
                        continue;
                    }
                    by_file.entry(safe).or_default().push((norm(title), cleaned));
                }
            }
        }
        let mut updated = 0usize;
        for (file, ops) in by_file {
            let mut sections = self.sections(&file);
            let mut file_changed = false;
            for (target_norm, add_paths) in ops {
                if let Some(s) = sections.iter_mut().find(|s| norm(&s.title) == target_norm) {
                    let kind = effective_backfill_kind(&file, &s.kind);
                    if !should_auto_scope(&kind) {
                        continue;
                    }
                    let before = s.paths.clone();
                    let mut merged = s.paths.clone();
                    for p in add_paths {
                        if !merged.contains(&p) {
                            merged.push(p);
                        }
                    }
                    s.paths = clean_paths(&merged);
                    if s.paths != before {
                        file_changed = true;
                        updated += 1;
                    }
                }
            }
            if file_changed {
                self.snapshot_batch(&file, ts, batch)?;
                write_atomic(&self.dir.join(&file), render_sections(&file, &sections).as_bytes())?;
            }
        }
        if updated > 0 {
            self.rebuild_index()?;
        }
        Ok(updated)
    }
}

/// Extract distinct `t-NNNN` thread ids mentioned in text.
pub fn extract_thread_refs(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 5 < bytes.len() {
        if bytes[i] == b't'
            && bytes[i + 1] == b'-'
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        {
            let start = i + 2;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end - start >= 4 && (end == bytes.len() || !bytes[end].is_ascii_alphanumeric()) {
                let tid = text[i..end].to_owned();
                if !out.contains(&tid) {
                    out.push(tid);
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

static PENDING_WORD_RE: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| regex::Regex::new(r"(?i)\bpending\b").ok());
static THREAD_ID_RE: LazyLock<Option<regex::Regex>> =
    LazyLock::new(|| regex::Regex::new(r"\bt-\d{4,}\b").ok());

struct RawSection {
    title: String,
    has_meta: bool,
    unclosed_meta: bool,
    raw_hook: Option<String>,
    paths: Vec<String>,
    content: String,
}

fn parse_raw_sections(text: &str) -> Vec<RawSection> {
    let mut out: Vec<RawSection> = Vec::new();
    let mut cur: Option<RawSection> = None;
    for line in text.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            if let Some(s) = cur.take() {
                out.push(s);
            }
            cur = Some(RawSection {
                title: title.trim().to_owned(),
                has_meta: false,
                unclosed_meta: false,
                raw_hook: None,
                paths: Vec::new(),
                content: String::new(),
            });
        } else if let Some(s) = cur.as_mut() {
            let trimmed = line.trim();
            if trimmed.starts_with("<!-- loom:") {
                if let Some(meta) = trimmed.strip_prefix("<!-- loom:").and_then(|m| m.strip_suffix("-->")) {
                    s.has_meta = true;
                    for part in meta.split(';') {
                        if let Some((k, v)) = part.split_once('=') {
                            match k.trim() {
                                "hook" => s.raw_hook = Some(v.trim().to_owned()),
                                "paths" => s.paths = split_paths_meta(v),
                                _ => {}
                            }
                        }
                    }
                } else {
                    s.unclosed_meta = true;
                }
            } else {
                s.content.push_str(line);
                s.content.push('\n');
            }
        }
    }
    out.extend(cur);
    for s in &mut out {
        s.content = s.content.trim().to_owned();
    }
    out
}

fn hook_lint_issue(sec: &RawSection) -> Option<String> {
    if sec.unclosed_meta {
        return Some("malformed `<!-- loom:` metadata comment (missing `-->`)".to_owned());
    }
    // Legacy sections without a `<!-- loom: ... -->` comment are valid (`MemoryKind::Unset`).
    if !sec.has_meta {
        return None;
    }
    let Some(hook) = sec.raw_hook.as_deref().filter(|h| !h.is_empty()) else {
        return Some("missing or empty `hook=` in metadata".to_owned());
    };
    if hook.contains("-->") || hook.chars().any(char::is_control) {
        return Some("malformed hook contains disallowed characters".to_owned());
    }
    let len = hook.chars().count();
    if len > HOOK_MAX_CHARS {
        return Some(format!("hook exceeds {HOOK_MAX_CHARS} chars ({len} chars)"));
    }
    None
}

fn has_glob_meta(pattern: &str) -> bool {
    let trimmed = pattern.trim();
    trimmed.contains('*') || trimmed.contains('?') || trimmed.contains('{') || trimmed.ends_with('/')
}

const MAX_REPO_WALK_ENTRIES: usize = 50_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GlobMatchStatus {
    Matched,
    NoMatch,
    /// Walk was truncated or skipped a non-empty directory that could match the glob; never emit
    /// a false `DeadPath`.
    Inconclusive,
}

pub(super) struct RepoWalk {
    files: Vec<String>,
    truncated: bool,
    skipped_dirs: Vec<String>,
}

/// Extract the leading static directory prefix before the first glob metacharacter segment.
fn static_glob_prefix(pattern: &str) -> Option<String> {
    let norm = normalize_rel(pattern);
    let mut segs = Vec::new();
    for seg in norm.split('/').filter(|s| !s.is_empty()) {
        if seg.contains('*') || seg.contains('?') || seg.contains('{') || seg.contains('}') {
            break;
        }
        segs.push(seg);
    }
    if segs.is_empty() { None } else { Some(segs.join("/")) }
}

/// Walk only under `root.join(prefix)` for a glob with a static directory prefix, exiting on the
/// first matching file. Does not skip `vendor`, `build`, `dist`, `target`, or `.gitignore`d dirs
/// when the glob explicitly targets them.
fn check_prefixed_glob(glob: &str, root: &Path, prefix: &str, max_entries: usize) -> GlobMatchStatus {
    let start = root.join(prefix);
    if start.is_file() {
        return if glob_match(glob, prefix) { GlobMatchStatus::Matched } else { GlobMatchStatus::NoMatch };
    }
    if !start.is_dir() {
        return GlobMatchStatus::NoMatch;
    }
    let mut visited = 0usize;
    let mut stack = vec![start];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            visited += 1;
            if visited > max_entries {
                return GlobMatchStatus::Inconclusive;
            }
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() {
                if entry.file_name().to_str() == Some(".git") {
                    continue;
                }
                stack.push(path);
            } else if ft.is_file()
                && let Ok(rel) = path.strip_prefix(root)
            {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                if glob_match(glob, &rel_str) {
                    return GlobMatchStatus::Matched;
                }
            }
        }
    }
    GlobMatchStatus::NoMatch
}

fn collect_repo_files_bounded(root: &Path, max_entries: usize) -> RepoWalk {
    const SKIP_DIRS: [&str; 5] = [".git", "target", "node_modules", ".worktrees", ".scratch"];
    let mut files = Vec::new();
    let mut skipped_dirs = Vec::new();
    let mut visited = 0usize;
    let mut truncated = false;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if visited >= max_entries {
            truncated = true;
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            visited += 1;
            if visited > max_entries {
                truncated = true;
                break;
            }
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            let name_os = entry.file_name();
            let Some(name) = name_os.to_str() else { continue };
            let Ok(rel) = path.strip_prefix(root) else { continue };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if rel_str.is_empty() {
                continue;
            }
            if ft.is_dir() {
                if SKIP_DIRS.contains(&name) {
                    if name != ".git" {
                        skipped_dirs.push(rel_str);
                    }
                    continue;
                }
                stack.push(path);
            } else if ft.is_file() {
                files.push(rel_str);
            }
        }
    }
    RepoWalk { files, truncated, skipped_dirs }
}

pub(super) fn check_glob_against_roots(
    glob: &str,
    valid_roots: &[&Path],
    repo_walks: &mut [Option<RepoWalk>],
    max_entries: usize,
) -> GlobMatchStatus {
    if !has_glob_meta(glob) {
        let trimmed = glob.trim();
        if trimmed.is_empty() {
            return GlobMatchStatus::NoMatch;
        }
        if trimmed.starts_with('/') {
            return if Path::new(trimmed).exists() { GlobMatchStatus::Matched } else { GlobMatchStatus::NoMatch };
        }
        let norm_glob = normalize_rel(trimmed);
        if norm_glob.is_empty() {
            return GlobMatchStatus::NoMatch;
        }
        return if valid_roots.iter().any(|root| root.join(&norm_glob).exists()) {
            GlobMatchStatus::Matched
        } else {
            GlobMatchStatus::NoMatch
        };
    }

    // Fast path: if the glob has a static directory prefix (e.g. `crates/foo/**`, `vendor/**`),
    // walk only that subtree with early exit and without skipping it.
    let mut any_inconclusive = false;
    if let Some(prefix) = static_glob_prefix(glob) {
        for root in valid_roots {
            match check_prefixed_glob(glob, root, &prefix, max_entries) {
                GlobMatchStatus::Matched => return GlobMatchStatus::Matched,
                GlobMatchStatus::Inconclusive => any_inconclusive = true,
                GlobMatchStatus::NoMatch => {}
            }
        }
        return if any_inconclusive { GlobMatchStatus::Inconclusive } else { GlobMatchStatus::NoMatch };
    }

    // Unprefixed glob (e.g. `**/*.rs`, `*.toml`): use cached root walk and never emit DeadPath
    // if the walk was truncated or skipped a non-empty directory that could match the glob.
    for (i, root) in valid_roots.iter().enumerate() {
        let walk = repo_walks[i].get_or_insert_with(|| collect_repo_files_bounded(root, max_entries));
        if walk.files.iter().any(|p| glob_match(glob, p)) {
            return GlobMatchStatus::Matched;
        }
        if walk.truncated {
            any_inconclusive = true;
            continue;
        }
        for skipped in &walk.skipped_dirs {
            match check_prefixed_glob(glob, root, skipped, 256) {
                GlobMatchStatus::Matched => return GlobMatchStatus::Matched,
                GlobMatchStatus::Inconclusive => {
                    any_inconclusive = true;
                    break;
                }
                GlobMatchStatus::NoMatch => {}
            }
        }
    }
    if any_inconclusive { GlobMatchStatus::Inconclusive } else { GlobMatchStatus::NoMatch }
}

struct MergeCollected {
    inherited_kind: Option<MemoryKind>,
    inherited_paths: Vec<String>,
    inherited_rejected: Vec<String>,
    removals_by_file: BTreeMap<String, Vec<Section>>,
}

impl MergeCollected {
    fn inherit_from(&mut self, s: &Section) {
        if self.inherited_kind.is_none() && s.kind != MemoryKind::Unset {
            self.inherited_kind = Some(s.kind.clone());
        }
        for p in &s.paths {
            if !self.inherited_paths.contains(p) {
                self.inherited_paths.push(p.clone());
            }
        }
        for r in &s.rejected_alternatives {
            if !self.inherited_rejected.contains(r) {
                self.inherited_rejected.push(r.clone());
            }
        }
    }
}

fn lint_dead_paths(
    file: &str,
    sec: &RawSection,
    valid_roots: &[&Path],
    repo_files: &mut [Option<RepoWalk>],
    findings: &mut Vec<MemoryLintFinding>,
) {
    if valid_roots.is_empty() {
        return;
    }
    for glob in &sec.paths {
        if check_glob_against_roots(glob, valid_roots, repo_files, MAX_REPO_WALK_ENTRIES) == GlobMatchStatus::NoMatch {
            findings.push(MemoryLintFinding {
                kind: MemoryLintKind::DeadPath,
                file: file.to_owned(),
                title: sec.title.clone(),
                detail: format!("dead path glob `{glob}` matches 0 files"),
            });
        }
    }
}

fn lint_stale_pending_threads(
    file: &str,
    sec: &RawSection,
    resolved_threads: &HashSet<String>,
    findings: &mut Vec<MemoryLintFinding>,
) {
    if resolved_threads.is_empty() {
        return;
    }
    let combined = format!("{}\n{}\n{}", sec.title, sec.raw_hook.as_deref().unwrap_or(""), sec.content);
    let (Some(pending_re), Some(tid_re)) = (PENDING_WORD_RE.as_ref(), THREAD_ID_RE.as_ref()) else {
        return;
    };
    if !pending_re.is_match(&combined) {
        return;
    }
    let mut seen_tids: HashSet<&str> = HashSet::new();
    for m in tid_re.find_iter(&combined) {
        let tid = m.as_str();
        if resolved_threads.contains(tid) && seen_tids.insert(tid) {
            findings.push(MemoryLintFinding {
                kind: MemoryLintKind::StalePendingThread,
                file: file.to_owned(),
                title: sec.title.clone(),
                detail: format!("references resolved thread {tid} alongside `pending`"),
            });
        }
    }
}
