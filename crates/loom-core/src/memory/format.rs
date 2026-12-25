//! Markdown/metadata parsing, cleaning, rendering, and index formatting for project memory.

use super::types::{
    Candidate, CandidateProvenance, CUE_MAX_CHARS, EVIDENCE_MAX_CHARS, MemoryConfidence, MemoryKind,
    MemoryTier, Section, HUBS_DIR, INDEX,
};
use crate::model::{clip, slugify};
use anyhow::Result;
use sha2::{Digest, Sha256};

pub(super) fn norm(title: &str) -> String {
    title.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Normalize a memory entry title for case/whitespace-insensitive identity matching.
pub fn norm_title(title: &str) -> String {
    norm(title)
}

/// Confine a model- or user-supplied file name to a bare `*.md` inside the memory folder.
pub fn safe_file(name: Option<&str>, kind: Option<&MemoryKind>) -> String {
    let fallback = kind.map_or("reference.md", MemoryKind::file);
    let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else { return fallback.into() };
    let base = name.rsplit('/').next().unwrap_or(name);
    let stem = base.strip_suffix(".md").unwrap_or(base);
    let slug = slugify(stem, 40);
    if slug == "untitled" || slug == "memory" { fallback.into() } else { format!("{slug}.md") }
}

/// Confine a hub note name to a bare `*.md` inside `memory/hubs/`.
pub fn safe_hub_file(name: &str) -> Result<String> {
    let trimmed = name.trim();
    anyhow::ensure!(!trimmed.is_empty(), "hub file needs a name");
    let base = trimmed.rsplit('/').next().unwrap_or(trimmed);
    let stem = base.strip_suffix(".md").unwrap_or(base);
    let slug = slugify(stem, 40);
    anyhow::ensure!(
        !slug.is_empty() && slug != "untitled" && slug != "memory" && slug != "index",
        "invalid hub file name: {name}"
    );
    Ok(format!("{slug}.md"))
}

pub(super) fn clean_paths(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in items {
        let mut s = raw.trim().replace("-->", "").replace([';', '\n', '\r'], " ").replace('\\', "/");
        while let Some(rest) = s.strip_prefix("./") {
            s = rest.to_owned();
        }
        let s = clip(s.trim(), 160);
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
            if out.len() >= 16 {
                break;
            }
        }
    }
    out
}

pub(super) fn clean_rejected(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in items {
        let s = raw.trim().replace("-->", "").replace([';', '\n', '\r'], ",").replace('|', "/");
        let s = clip(s.trim(), 160);
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
            if out.len() >= 8 {
                break;
            }
        }
    }
    out
}

/// Split comma-separated globs without breaking brace groups like `crates/{a,b}/**`.
pub(super) fn split_paths_meta(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut depth = 0usize;
    for ch in raw.chars() {
        match ch {
            '{' => {
                depth += 1;
                cur.push(ch);
            }
            '}' => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if depth == 0 => {
                let s = cur.trim();
                if !s.is_empty() {
                    parts.push(s.to_owned());
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let s = cur.trim();
    if !s.is_empty() {
        parts.push(s.to_owned());
    }
    clean_paths(&parts)
}

pub(super) fn split_pipe_meta(raw: &str) -> Vec<String> {
    let parts: Vec<String> = raw.split('|').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
    clean_rejected(&parts)
}

pub(super) fn clean_meta_token(raw: Option<&str>) -> Option<String> {
    let raw = raw?.replace("<!--", "").replace("-->", "");
    let first = raw.split([';', '\n', '\r']).next()?.trim();
    let cleaned: String = first
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(40)
        .collect();
    if cleaned.chars().any(|c| c.is_ascii_alphanumeric()) {
        Some(cleaned)
    } else {
        None
    }
}

pub(super) fn clean_source(raw: Option<&str>) -> Option<String> {
    clean_meta_token(raw)
}

pub(super) fn clean_verified(raw: Option<&str>) -> Option<String> {
    clean_meta_token(raw)
}

pub(super) fn clean_cue(raw: Option<&str>) -> Option<String> {
    let s = clean_meta_value(raw?, CUE_MAX_CHARS);
    (!s.is_empty()).then_some(s)
}

pub(super) fn clean_evidence(raw: Option<&str>) -> Option<String> {
    let s = clean_meta_value(raw?, EVIDENCE_MAX_CHARS);
    (!s.is_empty()).then_some(s)
}

/// Infer provenance fields for a coordinator `remember` action by matching its normalized title
/// against the turn's inbox candidates. Uses `candidate.source` when set (falling back to
/// `candidate.thread`) and preserves `source_turn`, `cue`, `evidence`, `confidence`, and
/// `verified`. Unmatched titles return default (`None`) fields so a memory synthesized from
/// another thread's report in the same batch is never misattributed.
pub fn infer_candidate_provenance(title: &str, candidates: &[Candidate]) -> CandidateProvenance {
    let target = norm(title);
    let Some(c) = candidates.iter().find(|c| norm(&c.title) == target) else {
        return CandidateProvenance::default();
    };
    CandidateProvenance {
        source: clean_source(c.source.as_deref()).or_else(|| clean_source(Some(&c.thread))),
        source_turn: c.source_turn.filter(|&n| n > 0),
        cue: clean_cue(c.cue.as_deref()),
        evidence: clean_evidence(c.evidence.as_deref()),
        confidence: c.confidence,
        verified: clean_verified(c.verified.as_deref()),
    }
}

pub(super) fn clean_meta_value(raw: &str, max_chars: usize) -> String {
    let s = raw.trim().replace("-->", "").replace([';', '\n', '\r'], " ");
    clip(s.trim(), max_chars)
}

pub fn parse_sections(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    let mut cur: Option<Section> = None;
    for line in text.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            if let Some(s) = cur.take() {
                out.push(s);
            }
            cur = Some(Section {
                title: title.trim().to_owned(),
                kind: MemoryKind::Unset,
                hook: String::new(),
                tier: MemoryTier::Active,
                paths: Vec::new(),
                rejected_alternatives: Vec::new(),
                source: None,
                source_turn: None,
                cue: None,
                evidence: None,
                confidence: None,
                verified: None,
                content: String::new(),
            });
        } else if let Some(s) = cur.as_mut() {
            if let Some(meta) = line.trim().strip_prefix("<!-- loom:").and_then(|m| m.strip_suffix("-->")) {
                for part in meta.split(';') {
                    if let Some((k, v)) = part.split_once('=') {
                        match k.trim() {
                            "kind" => s.kind = MemoryKind::parse(v.trim()),
                            "hook" => s.hook = v.trim().to_owned(),
                            "tier" => s.tier = MemoryTier::parse(v),
                            "paths" => s.paths = split_paths_meta(v),
                            "rejected" | "rejected_alternatives" => s.rejected_alternatives = split_pipe_meta(v),
                            "source" | "source_thread" => s.source = clean_source(Some(v)),
                            "source_turn" => s.source_turn = v.trim().parse::<u32>().ok().filter(|&n| n > 0),
                            "cue" => s.cue = clean_cue(Some(v)),
                            "evidence" => s.evidence = clean_evidence(Some(v)),
                            "confidence" => s.confidence = MemoryConfidence::parse(v),
                            "verified" => s.verified = clean_verified(Some(v)),
                            _ => {}
                        }
                    }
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
        if s.hook.is_empty() {
            s.hook = clip(s.content.lines().next().unwrap_or(""), 100);
        }
    }
    out
}

pub(super) fn render_sections(file: &str, sections: &[Section]) -> String {
    let heading = file.strip_suffix(".md").unwrap_or(file);
    let mut chars = heading.chars();
    let mut out = format!("# {}{}\n", chars.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default(), chars.as_str());
    for s in sections {
        let hook = s.hook.replace("-->", "").replace(';', ",").replace('\n', " ");
        let mut meta = format!("kind={}; hook={}", s.kind.as_str(), hook);
        if s.tier != MemoryTier::Active {
            meta.push_str(&format!("; tier={}", s.tier.as_str()));
        }
        let paths = clean_paths(&s.paths);
        if !paths.is_empty() {
            meta.push_str(&format!("; paths={}", paths.join(", ")));
        }
        let rejected = clean_rejected(&s.rejected_alternatives);
        if !rejected.is_empty() {
            meta.push_str(&format!("; rejected={}", rejected.join(" | ")));
        }
        if let Some(source) = clean_source(s.source.as_deref()) {
            meta.push_str(&format!("; source={source}"));
        }
        if let Some(turn) = s.source_turn.filter(|&n| n > 0) {
            meta.push_str(&format!("; source_turn={turn}"));
        }
        if let Some(cue) = clean_cue(s.cue.as_deref()) {
            meta.push_str(&format!("; cue={cue}"));
        }
        if let Some(evidence) = clean_evidence(s.evidence.as_deref()) {
            meta.push_str(&format!("; evidence={evidence}"));
        }
        if let Some(confidence) = s.confidence {
            meta.push_str(&format!("; confidence={}", confidence.as_str()));
        }
        if let Some(verified) = clean_verified(s.verified.as_deref()) {
            meta.push_str(&format!("; verified={verified}"));
        }
        out.push_str(&format!("\n## {}\n<!-- loom: {meta} -->\n\n{}\n", s.title.trim(), s.content.trim()));
    }
    out
}

pub(super) fn format_index_line(file: &str, s: &Section, include_paths: bool) -> String {
    let mut line = format!("- [{}]({}#{}) — {}", s.title, file, slugify(&s.title, 60), s.hook);
    if !s.rejected_alternatives.is_empty() {
        let rej = clip(&s.rejected_alternatives.join("; "), 120);
        line.push_str(&format!(" (rejected: {rej})"));
    }
    if include_paths && !s.paths.is_empty() {
        let ps = clip(&s.paths.join(", "), 120);
        line.push_str(&format!(" [paths: {ps}]"));
    }
    line
}

/// Truncate `s` to at most `max_bytes` UTF-8 bytes on a char boundary, appending `…` when cut.
pub(super) fn clip_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    const ELLIPSIS: &str = "…";
    let limit = if max_bytes < ELLIPSIS.len() { max_bytes } else { max_bytes - ELLIPSIS.len() };
    let mut end = 0;
    for (i, ch) in s.char_indices() {
        if i + ch.len_utf8() > limit {
            break;
        }
        end = i + ch.len_utf8();
    }
    if max_bytes < ELLIPSIS.len() {
        s[..end].to_owned()
    } else {
        let mut out = String::with_capacity(end + ELLIPSIS.len());
        out.push_str(&s[..end]);
        out.push_str(ELLIPSIS);
        out
    }
}

pub(super) fn format_brief_footer(included: usize, omitted_scoped: usize, omitted_budget: usize) -> String {
    let total_omitted = omitted_scoped + omitted_budget;
    if total_omitted == 0 {
        return String::new();
    }
    let mut detail = Vec::new();
    if omitted_scoped > 0 {
        detail.push(format!("{omitted_scoped} path-scoped"));
    }
    if omitted_budget > 0 {
        detail.push(format!("{omitted_budget} over budget"));
    }
    let prefix = if included > 0 { "\n" } else { "" };
    format!(
        "{prefix}(+{total_omitted} more {} omitted: {}; open {INDEX} for the full index)",
        if total_omitted == 1 { "entry" } else { "entries" },
        detail.join(", ")
    )
}

pub(super) fn format_hub_index_line(file: &str, title: &str, hook: &str, paths: &[String], include_paths: bool) -> String {
    let mut line = format!("- [{title}]({HUBS_DIR}/{file}) — {hook}");
    if include_paths && !paths.is_empty() {
        let ps = clip(&paths.join(", "), 120);
        line.push_str(&format!(" [paths: {ps}]"));
    }
    line
}

pub(super) fn parse_hub_header(file: &str, text: &str) -> (String, String, Vec<String>) {
    let mut title = String::new();
    let mut hook = String::new();
    let mut paths = Vec::new();
    let mut first_body = String::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if title.is_empty()
            && let Some(h) = trimmed.strip_prefix("# ")
        {
            title = h.trim().to_owned();
            continue;
        }
        if let Some(meta) = trimmed.strip_prefix("<!-- loom:").and_then(|m| m.strip_suffix("-->")) {
            for part in meta.split(';') {
                if let Some((k, v)) = part.split_once('=') {
                    match k.trim() {
                        "hook" if hook.is_empty() => hook = clip(v.trim(), 140),
                        "paths" if paths.is_empty() => paths = split_paths_meta(v),
                        _ => {}
                    }
                }
            }
            continue;
        }
        if first_body.is_empty() && !trimmed.is_empty() && !trimmed.starts_with('#') && !trimmed.starts_with("<!--") {
            first_body = clip(trimmed, 120);
        }
    }

    if title.is_empty() {
        let stem = file.strip_suffix(".md").unwrap_or(file);
        title = stem
            .split(['-', '_'])
            .filter(|w| !w.is_empty())
            .map(|w| {
                let mut ch = w.chars();
                match ch.next() {
                    Some(c) => format!("{}{}", c.to_uppercase(), ch.as_str()),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    if hook.is_empty() {
        hook = if first_body.is_empty() { "subsystem hub".to_owned() } else { first_body };
    }
    (title, hook, paths)
}

fn hub_reference_section(title: String, hook: String, paths: Vec<String>, content: String) -> Section {
    Section {
        title,
        kind: MemoryKind::Reference,
        hook,
        tier: MemoryTier::Active,
        paths,
        rejected_alternatives: Vec::new(),
        source: None,
        source_turn: None,
        cue: None,
        evidence: None,
        confidence: None,
        verified: None,
        content,
    }
}

/// Parse a hub or archive markdown file into searchable sections. If the file uses `## Title`
/// sections, each is returned (plus any non-empty preamble before the first `##`); otherwise the
/// whole file is returned as a single section.
pub(super) fn parse_searchable_sections(file: &str, text: &str) -> Vec<Section> {
    let mut out = Vec::new();
    let (hub_title, hub_hook, hub_paths) = parse_hub_header(file, text);
    let mut preamble = String::new();
    let mut saw_h2 = false;
    for line in text.lines() {
        if line.starts_with("## ") {
            saw_h2 = true;
            break;
        }
        let trimmed = line.trim();
        if trimmed.starts_with("# ") || trimmed.starts_with("<!-- loom:") {
            continue;
        }
        preamble.push_str(line);
        preamble.push('\n');
    }
    let preamble = preamble.trim().to_owned();
    let parsed = parse_sections(text);
    if !saw_h2 || parsed.is_empty() {
        if !preamble.is_empty() || !text.trim().is_empty() {
            let content = if preamble.is_empty() { text.trim().to_owned() } else { preamble };
            out.push(hub_reference_section(hub_title, hub_hook, hub_paths, content));
        }
        return out;
    }
    if !preamble.is_empty() {
        out.push(hub_reference_section(hub_title, hub_hook, hub_paths.clone(), preamble));
    }
    for mut s in parsed {
        if s.paths.is_empty() && !hub_paths.is_empty() {
            s.paths = hub_paths.clone();
        }
        out.push(s);
    }
    out
}

/// Extract `(file, normalized_title)` from an index bullet `- [Title](file.md#slug) — ...`.
pub(super) fn bullet_identity(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("- [")?;
    let (title, after_title) = rest.split_once("](")?;
    let target = after_title.split(')').next()?;
    let file = target.split('#').next()?.trim();
    if title.trim().is_empty() || file.is_empty() {
        return None;
    }
    Some((file.to_owned(), norm(title)))
}

pub fn hash(s: &str) -> String {
    let d = Sha256::digest(s.as_bytes());
    d.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Added and removed index lines between two index texts, for `<memory_update>`.
pub fn index_diff(old: &str, new: &str) -> (Vec<String>, Vec<String>) {
    let lines = |s: &str| -> Vec<String> { s.lines().filter(|l| l.starts_with("- ")).map(str::to_owned).collect() };
    let (o, n) = (lines(old), lines(new));
    let added = n.iter().filter(|l| !o.contains(l)).cloned().collect();
    let removed = o.iter().filter(|l| !n.contains(l)).cloned().collect();
    (added, removed)
}

/// The block prepended to a running thread's next message when memory changed since it last looked.
pub fn update_block(old: &str, new: &str) -> Option<String> {
    let (added, removed) = index_diff(old, new);
    if added.is_empty() && removed.is_empty() {
        return None;
    }
    let mut out = String::from("<memory_update>\nProject memory changed since you last saw it.\n");
    for l in &added {
        out.push_str(&format!("added: {}\n", l.trim_start_matches("- ")));
    }
    for l in &removed {
        out.push_str(&format!("removed: {}\n", l.trim_start_matches("- ")));
    }
    out.push_str("</memory_update>\n\n");
    Some(out)
}
