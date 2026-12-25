//! Index generation (`MEMORY.md`), brief budgeting, search, and scoped update blocks.

use super::format::{
    bullet_identity, clip_bytes, format_brief_footer, format_hub_index_line, format_index_line,
    norm, parse_hub_header, parse_searchable_sections,
};
use super::paths::section_matches_paths;
use super::types::{
    MemoryKind, MemoryTier, SearchHit, SearchSource, Section, Tombstone, ARCHIVE_DIR, ARCHIVE_FILE,
    HUBS_DIR, INDEX, SEARCH_MAX_LIMIT,
};
use super::Memory;
use crate::model::clip;
use crate::store::{read_jsonl, write_atomic};
use anyhow::Result;

pub(super) fn query_tokens(query: &str) -> Vec<String> {
    let mut raw: Vec<String> = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let has_long = raw.iter().any(|t| t.chars().count() >= 2);
    if has_long {
        raw.retain(|t| t.chars().count() >= 2);
    }
    let mut out = Vec::new();
    for tok in raw {
        if !out.contains(&tok) {
            out.push(tok);
            if out.len() >= 16 {
                break;
            }
        }
    }
    out
}

pub(super) fn contains_token(haystack_lower: &str, tok: &str) -> bool {
    if tok.chars().count() >= 3 {
        haystack_lower.contains(tok)
    } else {
        haystack_lower.split(|c: char| !c.is_alphanumeric()).any(|w| w == tok)
    }
}

pub(super) fn score_section(file: &str, s: &Section, query_lower: &str, tokens: &[String]) -> usize {
    let title_l = s.title.to_lowercase();
    let hook_l = s.hook.to_lowercase();
    let content_l = s.content.to_lowercase();
    let file_l = file.to_lowercase();
    let paths_l = s.paths.join(" ").to_lowercase();
    let rejected_l = s.rejected_alternatives.join(" ").to_lowercase();

    let mut score = 0usize;
    if title_l.contains(query_lower) {
        score += 50;
    }
    if hook_l.contains(query_lower) {
        score += 30;
    }
    if file_l.contains(query_lower) {
        score += 25;
    }
    if !paths_l.is_empty() && paths_l.contains(query_lower) {
        score += 20;
    }
    if !rejected_l.is_empty() && rejected_l.contains(query_lower) {
        score += 15;
    }
    if content_l.contains(query_lower) {
        score += 20;
    }

    let mut matched_tokens = 0usize;
    for tok in tokens {
        let mut hit = false;
        if contains_token(&title_l, tok) {
            score += 12;
            hit = true;
        }
        if contains_token(&hook_l, tok) {
            score += 8;
            hit = true;
        }
        if contains_token(&file_l, tok) {
            score += 6;
            hit = true;
        }
        if !paths_l.is_empty() && contains_token(&paths_l, tok) {
            score += 6;
            hit = true;
        }
        if !rejected_l.is_empty() && contains_token(&rejected_l, tok) {
            score += 5;
            hit = true;
        }
        if contains_token(&content_l, tok) {
            score += 4;
            hit = true;
        }
        if hit {
            matched_tokens += 1;
        }
    }

    if tokens.len() > 1 && matched_tokens == tokens.len() {
        score += 15;
    }
    score
}

impl Memory {
    /// Regenerate `MEMORY.md` from optional subsystem hubs and active topic files (excluding
    /// `archive.md` and `tier=archive` entries). The index is never edited by hand.
    ///
    /// Entries marked `tier=archive` remain searchable on disk in their topic files and are
    /// excluded from `MEMORY.md`. Active entries are ordered for prompt-cache stability and
    /// recency: `preferences.md`, `requirements.md`, `tier=core`, and concise subsystem hubs stay
    /// pinned at the top in file order, followed by newest-first `pitfalls.md`, `decisions.md`,
    /// and other files.
    pub fn rebuild_index(&self) -> Result<()> {
        let mut prefs = Vec::new();
        let mut reqs = Vec::new();
        let mut core = Vec::new();
        let mut pitfalls = Vec::new();
        let mut decisions = Vec::new();
        let mut other = Vec::new();

        for (file, text) in self.bounded_hubs() {
            let (title, hook, paths) = parse_hub_header(&file, &text);
            core.push(format_hub_index_line(&file, &title, &hook, &paths, true));
        }
        for file in self.active_files() {
            let mut file_pitfalls = Vec::new();
            let mut file_decisions = Vec::new();
            let mut file_other = Vec::new();
            for s in self.sections(&file) {
                if s.tier == MemoryTier::Archive {
                    continue;
                }
                let line = format_index_line(&file, &s, true);
                match file.as_str() {
                    "preferences.md" => prefs.push(line),
                    "requirements.md" => reqs.push(line),
                    _ if s.tier == MemoryTier::Core => core.push(line),
                    "pitfalls.md" => file_pitfalls.push(line),
                    "decisions.md" => file_decisions.push(line),
                    _ => file_other.push(line),
                }
            }
            file_pitfalls.reverse();
            file_decisions.reverse();
            file_other.reverse();
            pitfalls.extend(file_pitfalls);
            decisions.extend(file_decisions);
            other.extend(file_other);
        }

        let mut out = String::from("# Project memory\n\n");
        for line in prefs.into_iter().chain(reqs) {
            out.push_str(&line);
            out.push('\n');
        }
        if !core.is_empty() {
            out.push_str("<!-- loom:core -->\n");
            for line in core {
                out.push_str(&line);
                out.push('\n');
            }
            out.push_str("<!-- /loom:core -->\n");
        }
        for line in pitfalls.into_iter().chain(decisions).chain(other) {
            out.push_str(&line);
            out.push('\n');
        }
        write_atomic(&self.dir.join(INDEX), out.as_bytes())
    }

    /// Build a worker-brief memory index bounded to `max_bytes` UTF-8 bytes with reserved bucket
    /// quotas:
    /// 1. Pinned cache-stable prefix: unscoped `preferences.md`, `requirements.md`, `tier=core`,
    ///    and unscoped subsystem hubs (file order).
    /// 2. Matching path-scoped entries (hubs and topic sections; core/prefs/reqs/hubs first, then
    ///    newest-first).
    /// 3. Recency-ordered (newest-first) global `pitfalls.md`, `decisions.md`, and other files.
    ///
    /// Entries with `tier=archive` are excluded without consuming budget, and path-scoped entries
    /// that do not match `target_paths` are omitted.
    fn collect_brief_buckets(&self, target_paths: &[String]) -> ([Vec<String>; 3], [Vec<String>; 4], usize) {
        let (mut prefs, mut reqs, mut core) = (Vec::new(), Vec::new(), Vec::new());
        let (mut matched_pinned, mut matched_recent) = (Vec::new(), Vec::new());
        let (mut pitfalls, mut decisions, mut other) = (Vec::new(), Vec::new(), Vec::new());
        let mut omitted_scoped = 0usize;

        for (file, text) in self.bounded_hubs() {
            let (title, hook, paths) = parse_hub_header(&file, &text);
            let line = format_hub_index_line(&file, &title, &hook, &paths, false);
            if paths.is_empty() {
                core.push(line);
            } else {
                let probe = Section { title, kind: MemoryKind::Reference, hook, tier: MemoryTier::Active, paths, rejected_alternatives: Vec::new(), source: None, source_turn: None, cue: None, evidence: None, confidence: None, verified: None, content: String::new() };
                if section_matches_paths(&probe, target_paths) {
                    matched_pinned.push(line);
                } else {
                    omitted_scoped += 1;
                }
            }
        }
        for file in self.active_files() {
            let (mut fm, mut fp, mut fd, mut fo) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for s in self.sections(&file) {
                if s.tier == MemoryTier::Archive {
                    continue;
                }
                if !s.paths.is_empty() {
                    if section_matches_paths(&s, target_paths) {
                        let line = format_index_line(&file, &s, false);
                        if s.tier == MemoryTier::Core || matches!(file.as_str(), "preferences.md" | "requirements.md") {
                            matched_pinned.push(line);
                        } else {
                            fm.push(line);
                        }
                    } else {
                        omitted_scoped += 1;
                    }
                    continue;
                }
                let line = format_index_line(&file, &s, false);
                match file.as_str() {
                    "preferences.md" => prefs.push(line),
                    "requirements.md" => reqs.push(line),
                    _ if s.tier == MemoryTier::Core => core.push(line),
                    "pitfalls.md" => fp.push(line),
                    "decisions.md" => fd.push(line),
                    _ => fo.push(line),
                }
            }
            fm.reverse();
            fp.reverse();
            fd.reverse();
            fo.reverse();
            matched_recent.extend(fm);
            pitfalls.extend(fp);
            decisions.extend(fd);
            other.extend(fo);
        }
        matched_pinned.extend(matched_recent);
        ([prefs, reqs, core], [matched_pinned, pitfalls, decisions, other], omitted_scoped)
    }

    pub fn brief_index(&self, target_paths: &[String], max_bytes: usize) -> String {
        if max_bytes == 0 {
            return String::new();
        }
        let (pinned, rest, omitted_scoped) = self.collect_brief_buckets(target_paths);
        const PINNED_PCT: usize = 35;
        const PINNED_WEIGHTS: [usize; 3] = [40, 40, 20];
        const REST_WEIGHTS: [usize; 4] = [40, 27, 27, 6];

        let total_candidates: usize = pinned.iter().chain(&rest).map(Vec::len).sum();
        let header = "# Project memory\n\n";
        if total_candidates == 0 && omitted_scoped == 0 {
            return clip_bytes(header.trim_end(), max_bytes);
        }
        {
            let mut full = String::from(header);
            for line in pinned.iter().chain(&rest).flat_map(|b| b.iter()) {
                full.push_str(line);
                full.push('\n');
            }
            full.push_str(&format_brief_footer(total_candidates, omitted_scoped, 0));
            let trimmed = full.trim_end();
            if trimmed.len() <= max_bytes {
                return trimmed.to_owned();
            }
        }
        let header_bytes = header.len();
        let all_lines_bytes: usize = pinned.iter().chain(&rest).flat_map(|b| b.iter()).map(|l| l.len() + 1).sum();
        const FOOTER_RESERVE: usize = 140;
        let needs_footer_reserve = omitted_scoped > 0 || header_bytes + all_lines_bytes > max_bytes;
        let reserve = if needs_footer_reserve { FOOTER_RESERVE.min(max_bytes / 2) } else { 0 };
        let usable = max_bytes.saturating_sub(header_bytes + reserve);
        let (pinned_taken, rest_taken) = if all_lines_bytes <= usable {
            (pinned.iter().map(Vec::len).collect(), rest.iter().map(Vec::len).collect())
        } else {
            allocate_pinned_then_rest(&pinned, &PINNED_WEIGHTS, PINNED_PCT, &rest, &REST_WEIGHTS, usable, String::len)
        };
        let mut out = String::from(header);
        let (mut used, mut included) = (header_bytes, 0usize);
        for (bucket, &count) in pinned.iter().zip(&pinned_taken).chain(rest.iter().zip(&rest_taken)) {
            for line in bucket.iter().take(count) {
                out.push_str(line);
                out.push('\n');
                used += line.len() + 1;
                included += 1;
            }
        }
        let footer = format_brief_footer(included, omitted_scoped, total_candidates.saturating_sub(included));
        if !footer.is_empty() {
            let remaining = max_bytes.saturating_sub(used);
            if remaining > 0 {
                out.push_str(&clip_bytes(&footer, remaining));
            }
        }
        let trimmed = out.trim_end();
        if trimmed.len() > max_bytes { clip_bytes(trimmed, max_bytes) } else { trimmed.to_owned() }
    }

    /// Every `(file, normalized_title)` identity currently present across all bounded hubs and topic files.
    fn all_identities(&self) -> std::collections::HashSet<(String, String)> {
        let mut out = std::collections::HashSet::new();
        for (file, text) in self.bounded_hubs() {
            let (title, _, _) = parse_hub_header(&file, &text);
            out.insert((format!("{HUBS_DIR}/{file}"), norm(&title)));
        }
        for file in self.active_files() {
            for s in self.sections(&file) {
                out.insert((file.clone(), norm(&s.title)));
            }
        }
        out
    }

    /// Every entry across all bounded hubs and active topic files formatted the same way as [`Memory::brief_index`] lines.
    pub fn all_brief_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (file, text) in self.bounded_hubs() {
            let (title, hook, paths) = parse_hub_header(&file, &text);
            out.push(format_hub_index_line(&file, &title, &hook, &paths, false));
        }
        for file in self.active_files() {
            for s in self.sections(&file) {
                out.push(format_index_line(&file, &s, false));
            }
        }
        out
    }

    /// Case-insensitive substring and token search across all topic files, archived entries
    /// (`memory/archive/*.md`), and bounded subsystem hubs (`memory/hubs/*.md`). Skips tombstoned
    /// titles so explicitly forgotten entries never resurface. Returns the top matching sections
    /// sorted by relevance score.
    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        let q = query.trim().to_lowercase();
        if q.is_empty() || limit == 0 {
            return Vec::new();
        }
        let tokens = query_tokens(&q);
        let tombstones: std::collections::HashSet<String> = read_jsonl::<Tombstone>(&self.dir.join("tombstones.jsonl"))
            .into_iter()
            .map(|t| t.title)
            .collect();
        let mut hits = Vec::new();
        let mut push_matches = |file: String, source: SearchSource, sections: Vec<Section>| {
            collect_search_matches(&mut hits, &file, &source, sections, &tombstones, &q, &tokens);
        };
        for (file, text) in self.bounded_hubs() {
            push_matches(format!("{HUBS_DIR}/{file}"), SearchSource::Hub, parse_searchable_sections(&file, &text));
        }
        let mut live_topic_titles = std::collections::HashSet::new();
        for file in self.active_files() {
            let sections = self.sections(&file);
            for s in &sections {
                live_topic_titles.insert(norm(&s.title));
            }
            push_matches(file, SearchSource::Topic, sections);
        }
        let flat_archive: Vec<Section> = self
            .sections(ARCHIVE_FILE)
            .into_iter()
            .filter(|s| !live_topic_titles.contains(&norm(&s.title)))
            .collect();
        if !flat_archive.is_empty() {
            push_matches(ARCHIVE_FILE.to_owned(), SearchSource::Archive, flat_archive);
        }
        for file in self.archive_files() {
            let rel = format!("{ARCHIVE_DIR}/{file}");
            let text = self.read(&rel);
            let sections: Vec<Section> = parse_searchable_sections(&file, &text)
                .into_iter()
                .filter(|s| !live_topic_titles.contains(&norm(&s.title)))
                .collect();
            push_matches(rel, SearchSource::Archive, sections);
        }
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.source.rank().cmp(&b.source.rank()))
                .then_with(|| a.file.cmp(&b.file))
                .then_with(|| a.title.cmp(&b.title))
        });
        hits.truncate(limit.min(SEARCH_MAX_LIMIT));
        hits
    }

    /// Run [`Memory::search`] and render a bounded Markdown summary for the coordinator.
    pub fn format_search_results(&self, query: &str, limit: usize, max_chars: usize) -> String {
        let q = query.trim();
        let cap = limit.clamp(1, SEARCH_MAX_LIMIT);
        let hits = self.search(q, cap);
        if hits.is_empty() {
            return format!("No memory entries matched \"{}\".", clip(q, 120));
        }
        let total = hits.len();
        let mut out = format!("# Memory search: \"{}\"\n", clip(q, 120));
        for (shown, hit) in hits.iter().enumerate() {
            let kind_tag = if hit.kind == MemoryKind::Unset {
                String::new()
            } else {
                format!(" · {}", hit.kind.as_str())
            };
            let mut block = format!("\n## {} (`{}` · {}{kind_tag})\n", hit.title, hit.file, hit.source.as_str());
            if !hit.hook.is_empty() {
                block.push_str(&format!("Summary: {}\n", hit.hook));
            }
            if !hit.paths.is_empty() {
                block.push_str(&format!("Paths: {}\n", hit.paths.join(", ")));
            }
            if !hit.rejected_alternatives.is_empty() {
                block.push_str(&format!("Rejected: {}\n", hit.rejected_alternatives.join("; ")));
            }
            if !hit.content.is_empty() {
                block.push_str(&format!("\n{}\n", clip(&hit.content, 1_200)));
            }
            if shown > 0 && out.chars().count() + block.chars().count() + 60 > max_chars {
                let omitted = total - shown;
                out.push_str(&format!("\n(+{omitted} more match{} omitted; narrow the query)\n", if omitted == 1 { "" } else { "es" }));
                break;
            }
            out.push_str(&block);
        }
        clip(out.trim_end(), max_chars)
    }

    /// Compute a `<memory_update>` block for a running thread and the updated `memory_index.md`
    /// snapshot to persist.
    ///
    /// Unlike raw [`update_block`], `removed:` is matched by `(file, normalized title)` against the
    /// full project memory rather than by rendered line text:
    /// - Genuinely deleted entries emit `removed:`.
    /// - Edited entries that remain in `current` emit `removed: <old>` + `added: <new>`.
    /// - Entries that still exist in project memory but are outside `current` (whether unchanged or
    ///   edited in hook / `rejected_alternatives`) never emit `removed:` and stay in the persisted
    ///   snapshot so they never oscillate or falsely claim deletion.
    pub fn update_block_scoped(&self, seen: &str, current: &str) -> (Option<String>, String) {
        let bullet_lines = |s: &str| -> Vec<String> { s.lines().filter(|l| l.starts_with("- ")).map(str::to_owned).collect() };
        let seen_lines = bullet_lines(seen);
        let cur_lines = bullet_lines(current);
        let full_ids = self.all_identities();
        let full_lines = self.all_brief_lines();
        let cur_by_id: std::collections::HashMap<(String, String), &str> = cur_lines
            .iter()
            .filter_map(|l| bullet_identity(l).map(|id| (id, l.as_str())))
            .collect();

        let added: Vec<String> = cur_lines.iter().filter(|l| !seen_lines.contains(l)).cloned().collect();
        let mut removed: Vec<String> = Vec::new();
        let mut next_lines: Vec<String> = Vec::new();
        for l in seen_lines {
            let is_removed = match bullet_identity(&l) {
                Some(id) => {
                    if !full_ids.contains(&id) {
                        true
                    } else if let Some(&cur_line) = cur_by_id.get(&id) {
                        cur_line != l
                    } else {
                        false
                    }
                }
                None => !full_lines.contains(&l),
            };
            if is_removed {
                removed.push(l);
            } else {
                next_lines.push(l);
            }
        }
        for l in &added {
            if !next_lines.contains(l) {
                next_lines.push(l.clone());
            }
        }
        let mut next_seen = String::from("# Project memory\n\n");
        for l in &next_lines {
            next_seen.push_str(l);
            next_seen.push('\n');
        }

        if added.is_empty() && removed.is_empty() {
            return (None, next_seen);
        }
        let mut out = String::from("<memory_update>\nProject memory changed since you last saw it.\n");
        for l in &added {
            out.push_str(&format!("added: {}\n", l.trim_start_matches("- ")));
        }
        for l in &removed {
            out.push_str(&format!("removed: {}\n", l.trim_start_matches("- ")));
        }
        out.push_str("</memory_update>\n\n");
        (Some(out), next_seen)
    }
}

/// Two-pass fair quota allocator for bounded memory index slices.
///
/// Pass 1 gives each bucket its reserved percentage (`weights`, summing to 100) of `usable`
/// (with a 1-entry floor for non-empty weighted buckets when `usable` is small so no single
/// bucket starves the rest). Pass 2 distributes any remaining budget in bucket priority order.
fn allocate_slice_quotas<T>(
    buckets: &[&[T]],
    weights: &[usize],
    usable: usize,
    measure: &impl Fn(&T) -> usize,
) -> Vec<usize> {
    let mut taken = vec![0usize; buckets.len()];
    let mut total_used = 0usize;

    // Pass 1: reserved quotas per bucket.
    for (b, bucket) in buckets.iter().enumerate() {
        let weight = weights.get(b).copied().unwrap_or(0);
        let quota = usable.saturating_mul(weight) / 100;
        let mut bucket_used = 0usize;
        while taken[b] < bucket.len() {
            let cost = measure(&bucket[taken[b]]) + 1;
            if bucket_used + cost <= quota && total_used + cost <= usable {
                bucket_used += cost;
                total_used += cost;
                taken[b] += 1;
            } else if taken[b] == 0 && weight > 0 && total_used + cost <= usable {
                total_used += cost;
                taken[b] += 1;
                break;
            } else {
                break;
            }
        }
    }

    // Pass 2: spillover in priority order.
    for (b, bucket) in buckets.iter().enumerate() {
        while taken[b] < bucket.len() {
            let cost = measure(&bucket[taken[b]]) + 1;
            if total_used + cost <= usable {
                total_used += cost;
                taken[b] += 1;
            } else {
                break;
            }
        }
    }

    taken
}

/// Three-phase quota allocator that isolates the pinned prefix (`preferences`, `requirements`,
/// `core`) from later buckets (`matched`, `pitfalls`, `decisions`, `other`) while reclaiming
/// unused budget when `rest` is sparse:
///
/// - Phase A allocates `pinned` strictly within `usable * pinned_pct / 100` (intra-pinned
///   spillover only).
/// - Phase B allocates `rest` across `usable - pinned_used`.
/// - Phase C runs only when every entry in `rest` fit (leaving unused budget) and distributes
///   that leftover budget fairly back to any remaining `pinned` entries so `preferences.md`,
///   `requirements.md`, and `core` are never dropped while budget sits idle. When `rest` is
///   saturated (typical over-budget case), Phase C does not run and the Phase A prefix stays
///   invariant to changes in `rest`.
pub(crate) fn allocate_pinned_then_rest<T>(
    pinned: &[Vec<T>],
    pinned_weights: &[usize],
    pinned_pct: usize,
    rest: &[Vec<T>],
    rest_weights: &[usize],
    usable: usize,
    measure: impl Fn(&T) -> usize,
) -> (Vec<usize>, Vec<usize>) {
    let pinned_slices: Vec<&[T]> = pinned.iter().map(Vec::as_slice).collect();
    let rest_slices: Vec<&[T]> = rest.iter().map(Vec::as_slice).collect();

    let pinned_cap = usable.saturating_mul(pinned_pct) / 100;
    let mut pinned_taken = allocate_slice_quotas(&pinned_slices, pinned_weights, pinned_cap, &measure);
    let pinned_used: usize = pinned
        .iter()
        .zip(&pinned_taken)
        .flat_map(|(b, &n)| b.iter().take(n))
        .map(|item| measure(item) + 1)
        .sum();
    let rest_usable = usable.saturating_sub(pinned_used);
    let rest_taken = allocate_slice_quotas(&rest_slices, rest_weights, rest_usable, &measure);

    let rest_exhausted = rest.iter().zip(&rest_taken).all(|(b, &n)| n == b.len());
    if rest_exhausted {
        let rest_used: usize = rest
            .iter()
            .zip(&rest_taken)
            .flat_map(|(b, &n)| b.iter().take(n))
            .map(|item| measure(item) + 1)
            .sum();
        let leftover = usable.saturating_sub(pinned_used + rest_used);
        if leftover > 0 {
            let rem_slices: Vec<&[T]> = pinned.iter().zip(&pinned_taken).map(|(b, &n)| &b[n..]).collect();
            let extra = allocate_slice_quotas(&rem_slices, pinned_weights, leftover, &measure);
            for (t, e) in pinned_taken.iter_mut().zip(extra) {
                *t += e;
            }
        }
    }

    (pinned_taken, rest_taken)
}

fn collect_search_matches(
    hits: &mut Vec<SearchHit>,
    file: &str,
    source: &SearchSource,
    sections: Vec<Section>,
    tombstones: &std::collections::HashSet<String>,
    q: &str,
    tokens: &[String],
) {
    for s in sections {
        if tombstones.contains(&norm(&s.title)) {
            continue;
        }
        let score = score_section(file, &s, q, tokens);
        if score > 0 {
            hits.push(SearchHit {
                file: file.to_owned(),
                source: source.clone(),
                title: s.title,
                kind: s.kind,
                hook: s.hook,
                paths: s.paths,
                rejected_alternatives: s.rejected_alternatives,
                content: s.content,
                score,
            });
        }
    }
}
