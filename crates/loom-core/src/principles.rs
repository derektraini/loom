//! Per-project Lasting Principles shelf (`projects/<slug>/principles.json` + `principles/*.md`).
//!
//! Separates human-authored constitutional docs (`DESIGN.md`, `THREAT_MODEL.md`, product
//! principles) from short operational rules (`instructions.md`) and AI-curated mutable memory
//! (`memory/*.md`). Linked repo files point directly at the checkout (zero copy drift) and
//! detect edits via a cheap content hash. `compose_brief()` injects a bounded static-prefix
//! digest (`<= DIGEST_MAX_BYTES`, strictly before `# Loom thread`) so consecutive threads share
//! prompt-cache prefixes even when linking a 100 KB+ `DESIGN.md`.

use crate::model::{Repo, slugify};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// Hard ceiling (UTF-8 bytes) on the entire `## Lasting principles` block injected into
/// `compose_brief()`'s static prefix (Safeguard #3).
pub const DIGEST_MAX_BYTES: usize = 2_400;

/// Soft per-entry digest cap so no single doc crowds out sibling principles.
pub const ENTRY_DIGEST_MAX_BYTES: usize = 480;

/// Maximum number of principles registered per project.
pub const MAX_PRINCIPLES: usize = 16;

/// Well-known constitutional repo docs offered for 1-click linking and post-failure diagnosis.
pub const WELL_KNOWN_REPO_DOCS: &[(&str, &str)] = &[
    ("DESIGN.md", "Design Rules"),
    ("THREAT_MODEL.md", "Threat Model"),
    ("ARCHITECTURE.md", "Architecture Principles"),
    ("PRINCIPLES.md", "Product Principles"),
    ("SECURITY.md", "Security Rules"),
];

fn default_true() -> bool {
    true
}

/// Where a Lasting Principle's full document lives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrincipleSource {
    /// Live pointer into a configured project repository (no copy; detects changes via hash).
    RepoFile {
        /// Matches `Repo.name`.
        repo: String,
        /// Relative path inside the repository (e.g. `DESIGN.md`, `docs/THREAT_MODEL.md`).
        rel_path: String,
    },
    /// Project-local markdown document under `projects/<slug>/principles/<file>`.
    ProjectDoc {
        /// Validated single filename (e.g. `product.md`).
        file: String,
    },
}

/// One registered constitutional document in `projects/<slug>/principles.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrincipleEntry {
    pub id: String,
    pub title: String,
    pub source: PrincipleSource,
    #[serde(default = "default_true")]
    pub always_inject: bool,
    #[serde(default)]
    pub digest: String,
    /// When true, `RefreshAll` preserves the user's hand-edited digest text and only refreshes
    /// `full_bytes` / `content_hash` / `updated_at`.
    #[serde(default)]
    pub custom_digest: bool,
    #[serde(default)]
    pub full_bytes: u64,
    #[serde(default)]
    pub content_hash: String,
    #[serde(default)]
    pub updated_at: i64,
    /// Monotonic per-registry revision bumped on creation, relink, and any edit so Undo can
    /// detect changes or relinks even within the same wall-clock second (Safeguard #19).
    #[serde(default)]
    pub seq: u64,
}

/// Persisted per-project registry (`projects/<slug>/principles.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrinciplesRegistry {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub next_seq: u64,
    #[serde(default)]
    pub entries: Vec<PrincipleEntry>,
}

/// Live UI projection of one principle with resolved disk path, staleness, and size.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrincipleView {
    pub entry: PrincipleEntry,
    /// Resolved absolute filesystem path (empty if the repo was removed).
    pub abs_path: String,
    /// Short human path (`loom/DESIGN.md` or `principles/product.md`).
    pub display_path: String,
    /// True when the backing file does not exist on disk.
    pub missing: bool,
    /// True when the file on disk has changed since `entry.content_hash` was computed.
    pub stale: bool,
    /// Current byte size on disk (0 if missing).
    pub current_bytes: u64,
}

/// Operations on a project's Lasting Principles registry grouped under `Command::Principles`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrinciplesOp {
    /// Link a live file inside a configured repository (idempotent by `(repo, rel_path)`).
    LinkRepoFile {
        repo: String,
        rel_path: String,
        title: Option<String>,
    },
    /// Create or update a project-local markdown doc under `projects/<slug>/principles/<file>`.
    SaveProjectDoc {
        file: String,
        title: String,
        content: String,
        always_inject: bool,
    },
    /// Toggle whether `id` is injected into every worker brief's static prefix.
    SetAlwaysInject {
        id: String,
        always_inject: bool,
    },
    /// Edit an entry's title and/or digest text.
    UpdateDigest {
        id: String,
        title: Option<String>,
        digest: String,
        custom: bool,
    },
    /// Remove an entry by id (never deletes a linked repo file; returns Undo snapshot via event).
    Remove {
        id: String,
    },
    /// Re-read every linked/local file and refresh hashes, sizes, and non-custom digests.
    RefreshAll,
    /// Surgically re-insert a single removed principle entry (and its local doc if any), refusing
    /// if the entry id or doc file already exists on disk (Safeguard #9).
    RestoreRemoved {
        entry: Box<PrincipleEntry>,
        index: usize,
        doc_content: Option<String>,
    },
}

/// Fast 64-bit FNV-1a hex hash for cheap linked-file drift detection.
pub fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// Validate a project-local principle filename (`principles/<file>`). Rejects traversal or slashes.
pub fn safe_doc_filename(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("Principle filename cannot be empty");
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") {
        bail!("Principle filename must be a plain file name");
    }
    let stem = trimmed.strip_suffix(".md").unwrap_or(trimmed);
    let clean = slugify(stem, 48);
    if clean.is_empty() {
        bail!("Principle filename must contain letters or numbers");
    }
    Ok(format!("{clean}.md"))
}

/// Validate and normalize a repo-relative path (`DESIGN.md`, `docs/THREAT_MODEL.md`).
pub fn safe_rel_path(raw: &str) -> Result<String> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        bail!("Relative path cannot be empty");
    }
    let path = Path::new(&trimmed);
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(s) => {
                let s = s.to_str().context("path must be valid UTF-8")?;
                if !s.is_empty() {
                    parts.push(s.to_owned());
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("Repo principle path must stay inside the repository");
            }
        }
    }
    if parts.is_empty() {
        bail!("Relative path cannot be empty");
    }
    Ok(parts.join("/"))
}

/// Resolve `rel_path` inside `repo_root`, canonicalizing both paths and verifying the resolved
/// target stays strictly inside `repo_root` (rejects symlink escapes and non-files).
pub fn resolve_contained_repo_file(repo_root: &Path, rel_path: &str) -> Result<PathBuf> {
    let clean_rel = safe_rel_path(rel_path)?;
    let canon_root = std::fs::canonicalize(repo_root)
        .with_context(|| format!("cannot canonicalize repository root {}", repo_root.display()))?;
    let joined = canon_root.join(&clean_rel);
    let canon_target = std::fs::canonicalize(&joined)
        .with_context(|| format!("cannot read {}", joined.display()))?;
    anyhow::ensure!(
        canon_target.starts_with(&canon_root),
        "linked principle path escapes repository root"
    );
    anyhow::ensure!(canon_target.is_file(), "linked principle path is not a regular file");
    Ok(canon_target)
}

/// Resolve and verify that `source` stays strictly inside its owning root (repository root for
/// `RepoFile`, `project_dir/principles` for `ProjectDoc`) after canonicalizing symlinks.
pub fn resolve_contained_source(source: &PrincipleSource, repos: &[Repo], project_dir: &Path) -> Result<PathBuf> {
    match source {
        PrincipleSource::RepoFile { repo, rel_path } => {
            let repo_meta = repos
                .iter()
                .find(|r| r.name == *repo)
                .ok_or_else(|| anyhow::anyhow!("repository `{repo}` is not in this project"))?;
            resolve_contained_repo_file(Path::new(&repo_meta.path), rel_path)
        }
        PrincipleSource::ProjectDoc { file } => {
            let clean = safe_doc_filename(file)?;
            let prin_dir = project_dir.join("principles");
            let canon_root = std::fs::canonicalize(&prin_dir)
                .with_context(|| format!("cannot canonicalize {}", prin_dir.display()))?;
            let joined = canon_root.join(&clean);
            let canon_target = std::fs::canonicalize(&joined)
                .with_context(|| format!("cannot read {}", joined.display()))?;
            anyhow::ensure!(
                canon_target.starts_with(&canon_root),
                "project principle path escapes principles directory"
            );
            anyhow::ensure!(canon_target.is_file(), "project principle path is not a regular file");
            Ok(canon_target)
        }
    }
}

/// Return true if `source`'s backing path exists on disk as a symlink/entry that escapes its root.
fn source_escapes_root(source: &PrincipleSource, repos: &[Repo], project_dir: &Path) -> bool {
    let (Some(raw_abs), _) = resolve_source_path(source, repos, project_dir) else { return false };
    raw_abs.symlink_metadata().is_ok() && resolve_contained_source(source, repos, project_dir).is_err()
}

/// Resolve a `PrincipleSource` to `(abs_path, display_path)`.
pub fn resolve_source_path(source: &PrincipleSource, repos: &[Repo], project_dir: &Path) -> (Option<PathBuf>, String) {
    match source {
        PrincipleSource::RepoFile { repo, rel_path } => {
            let display = format!("{repo}/{rel_path}");
            let abs = repos.iter().find(|r| r.name == *repo).map(|r| PathBuf::from(&r.path).join(rel_path));
            (abs, display)
        }
        PrincipleSource::ProjectDoc { file } => {
            let display = format!("principles/{file}");
            let abs = Some(project_dir.join("principles").join(file));
            (abs, display)
        }
    }
}

/// Resolve an absolute file chosen by the user into `(repo_name, rel_path)` if it lies inside one
/// of the project's configured repositories.
pub fn match_repo_file(abs_path: &Path, repos: &[Repo]) -> Option<(String, String)> {
    let canon_target = std::fs::canonicalize(abs_path).unwrap_or_else(|_| abs_path.to_path_buf());
    for repo in repos {
        let root = PathBuf::from(&repo.path);
        let canon_root = std::fs::canonicalize(&root).unwrap_or(root);
        if let Ok(rel) = canon_target.strip_prefix(&canon_root) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if let Ok(clean) = safe_rel_path(&rel_str) {
                return Some((repo.name.clone(), clean));
            }
        }
    }
    None
}

/// Suggest a clean title for a linked repo path (e.g. `DESIGN.md` -> `Design Rules`).
pub fn default_title_for_path(rel_path: &str) -> String {
    let file_name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    for &(known, title) in WELL_KNOWN_REPO_DOCS {
        if file_name.eq_ignore_ascii_case(known) {
            return title.to_owned();
        }
    }
    let stem = file_name.rsplit_once('.').map_or(file_name, |(s, _)| s);
    stem.split(['_', '-', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), ch.as_str().to_lowercase()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Discover well-known constitutional docs present in configured repos that are not yet linked.
/// Canonicalizes each candidate and skips symlinks escaping the repository root.
pub fn discover_repo_candidates(repos: &[Repo], registry: &PrinciplesRegistry) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for repo in repos {
        let root = Path::new(&repo.path);
        for &(rel, title) in WELL_KNOWN_REPO_DOCS {
            if resolve_contained_repo_file(root, rel).is_err() {
                continue;
            }
            let already = registry.entries.iter().any(|e| {
                matches!(&e.source, PrincipleSource::RepoFile { repo: r, rel_path: p } if r == &repo.name && p.eq_ignore_ascii_case(rel))
            });
            if !already {
                out.push((repo.name.clone(), rel.to_owned(), title.to_owned()));
            }
        }
    }
    out
}

/// Strip YAML frontmatter (`--- ... ---`) at the very top of a markdown file.
fn strip_frontmatter(md: &str) -> &str {
    let rest = md.strip_prefix("---\n").or_else(|| md.strip_prefix("---\r\n"));
    let Some(after_open) = rest else { return md };
    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        offset += line.len();
        if line.trim() == "---" {
            return &after_open[offset..];
        }
    }
    md
}

/// Clean markdown inline markup into plain compact text for a digest bullet.
fn clean_md_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            // Skip HTML comments like `<!-- ... -->`.
            let rest: String = chars.clone().take(3).collect();
            if rest == "!--" {
                let mut prev = ['\0', '\0'];
                for ch in chars.by_ref() {
                    if prev == ['-', '-'] && ch == '>' {
                        break;
                    }
                    prev[0] = prev[1];
                    prev[1] = ch;
                }
                continue;
            }
        }
        if c == '`' || c == '*' {
            continue;
        }
        if c == '[' {
            // Keep link text `[label](url)` -> `label`.
            let mut label = String::new();
            let mut closed = false;
            for ch in chars.by_ref() {
                if ch == ']' {
                    closed = true;
                    break;
                }
                if ch != '`' && ch != '*' {
                    label.push(ch);
                }
            }
            out.push_str(&label);
            if closed && chars.peek() == Some(&'(') {
                chars.next();
                for ch in chars.by_ref() {
                    if ch == ')' {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    let collapsed: Vec<&str> = out.split_whitespace().collect();
    collapsed.join(" ")
}

/// Truncate UTF-8 string cleanly at `max_bytes` on a char/word boundary, adding `…` if cut.
pub fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    if max_bytes <= 3 {
        let mut end = max_bytes.min(s.len());
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        return s[..end].to_owned();
    }
    let target = max_bytes - 3; // UTF-8 ellipsis is 3 bytes
    let mut end = target.min(s.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let slice = &s[..end];
    let cut = slice.rfind(|c: char| c.is_whitespace() || c == '·' || c == ',').filter(|&i| i >= end / 2).unwrap_or(end);
    format!("{}…", slice[..cut].trim_end_matches(|c: char| c.is_whitespace() || c == '·' || c == ',' || c == ':'))
}

struct DigestBuckets {
    named_rules: Vec<String>,
    bullets: Vec<String>,
    headings: Vec<String>,
    prose: Vec<String>,
}

fn collect_digest_buckets(body: &str) -> DigestBuckets {
    let mut b = DigestBuckets { named_rules: Vec::new(), bullets: Vec::new(), headings: Vec::new(), prose: Vec::new() };
    let mut in_fence = false;
    for raw in body.lines() {
        let line = raw.trim();
        if line.starts_with("```") { in_fence = !in_fence; continue; }
        if in_fence || line.is_empty() || line.starts_with("<!--") || line.starts_with('|') { continue; }
        if let Some(rule) = parse_named_rule(line) { b.named_rules.push(rule); continue; }
        if let Some(bullet) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            let cleaned = clean_md_inline(bullet);
            if cleaned.len() >= 12 {
                let short = cleaned.split(". ").next().unwrap_or(&cleaned).trim_end_matches('.');
                b.bullets.push(truncate_utf8(short, 110));
            }
            continue;
        }
        if let Some(h) = line.strip_prefix("## ").or_else(|| line.strip_prefix("### ")) {
            let cleaned = clean_md_inline(h);
            let low = cleaned.to_ascii_lowercase();
            if !cleaned.is_empty() && !matches!(low.as_str(), "overview" | "contents" | "table of contents" | "do's and don'ts" | "do:" | "don't:" | "named rules") {
                b.headings.push(truncate_utf8(&cleaned, 60));
            }
            continue;
        }
        if !line.starts_with('#') && b.prose.len() < 4 {
            let cleaned = clean_md_inline(line);
            if cleaned.len() >= 20 {
                let short = cleaned.split(". ").next().unwrap_or(&cleaned).trim_end_matches('.');
                b.prose.push(truncate_utf8(short, 120));
            }
        }
    }
    b
}

fn parse_named_rule(line: &str) -> Option<String> {
    let after = line.strip_prefix("**")?;
    let (bold, rest) = after.split_once("**")?;
    let title = clean_md_inline(bold).trim_end_matches(['.', ':']).to_owned();
    if title.is_empty() || title.len() > 72 { return None; }
    let low = title.to_ascii_lowercase();
    if !(low.contains("rule") || low.contains("guiding") || low.contains("invariant") || low.contains("principle") || low.contains("never") || low.contains("always")) {
        return None;
    }
    let tail = clean_md_inline(rest.trim_start_matches(['.', ':', ' ']));
    let first_sent = tail.split(". ").next().unwrap_or("").trim_end_matches('.');
    Some(if !first_sent.is_empty() && first_sent.len() <= 90 { format!("{title}: {first_sent}") } else { title })
}

/// Deterministically extract a compact, high-signal digest (`<= max_bytes` UTF-8 bytes) from a
/// markdown document of arbitrary size (including 100 KB+ docs like `DESIGN.md`) in < 2 ms.
pub fn extract_digest(markdown: &str, max_bytes: usize) -> String {
    let b = collect_digest_buckets(strip_frontmatter(markdown));
    let mut chosen: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut total = 0usize;
    fn push_list(items: Vec<String>, limit: usize, max_bytes: usize, chosen: &mut Vec<String>, seen: &mut HashSet<String>, total: &mut usize) {
        for item in items.into_iter().take(limit) {
            let key = item.to_ascii_lowercase();
            if item.is_empty() || !seen.insert(key) { continue; }
            let sep = if chosen.is_empty() { 0 } else { 5 };
            if *total + sep + item.len() > max_bytes { break; }
            *total += sep + item.len();
            chosen.push(item);
        }
    }
    push_list(b.named_rules, 6, max_bytes, &mut chosen, &mut seen, &mut total);
    if chosen.len() < 4 { push_list(b.bullets, 6, max_bytes, &mut chosen, &mut seen, &mut total); }
    if chosen.is_empty() { push_list(b.prose, 3, max_bytes, &mut chosen, &mut seen, &mut total); }
    if chosen.is_empty() { push_list(b.headings, 5, max_bytes, &mut chosen, &mut seen, &mut total); }
    truncate_utf8(&chosen.join(" · "), max_bytes)
}

/// Format a compact byte size (`"520 B"`, `"14.2 KB"`, `"102.8 KB"`).
pub fn human_bytes(n: u64) -> String {
    if n < 1_024 {
        format!("{n} B")
    } else if n < 1_024 * 1_024 {
        format!("{:.1} KB", n as f64 / 1_024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1_024.0 * 1_024.0))
    }
}

/// Build the static-prefix `## Lasting principles` markdown block injected into `compose_brief()`
/// strictly before `# Loom thread`. Enforces a hard `<= DIGEST_MAX_BYTES` (`2,400` B) ceiling
/// regardless of how many principles or how large the linked files are (Safeguard #3).
pub fn format_brief_section(registry: &PrinciplesRegistry, repos: &[Repo], project_dir: &Path) -> String {
    let active: Vec<&PrincipleEntry> = registry
        .entries
        .iter()
        .filter(|e| e.always_inject && !source_escapes_root(&e.source, repos, project_dir))
        .collect();
    if active.is_empty() {
        return String::new();
    }
    let header = "\n## Lasting principles\n\nConstitutional project docs (bounded digest; read the full file on demand before editing matching surfaces):\n\n";
    let mut out = String::from(header);
    let remaining_budget = DIGEST_MAX_BYTES.saturating_sub(header.len());
    let per_entry_cap = (remaining_budget / active.len()).clamp(96, ENTRY_DIGEST_MAX_BYTES + 120);

    for (idx, entry) in active.iter().enumerate() {
        let (_, display_path) = resolve_source_path(&entry.source, repos, project_dir);
        let size_note = if entry.full_bytes > 0 { format!(", {}", human_bytes(entry.full_bytes)) } else { String::new() };
        let title = truncate_utf8(entry.title.trim(), 60);
        let path_short = truncate_utf8(&display_path, 80);
        let prefix = format!("- **{title}** (`{path_short}`{size_note}): ");
        let digest_budget = per_entry_cap.saturating_sub(prefix.len() + 1).min(ENTRY_DIGEST_MAX_BYTES);
        let digest_body = if entry.digest.trim().is_empty() {
            "Read full file for rules.".to_owned()
        } else {
            truncate_utf8(entry.digest.trim(), digest_budget)
        };
        let line = format!("{prefix}{digest_body}\n");
        let left = DIGEST_MAX_BYTES.saturating_sub(out.len());
        if line.len() <= left {
            out.push_str(&line);
        } else {
            let omitted = active.len() - idx;
            let notice = format!("- (+{omitted} more in principles.json)\n");
            if out.len() + notice.len() <= DIGEST_MAX_BYTES {
                out.push_str(&notice);
            }
            break;
        }
    }

    if out.len() > DIGEST_MAX_BYTES {
        out = truncate_utf8(&out, DIGEST_MAX_BYTES - 1);
        out.push('\n');
    }
    debug_assert!(out.len() <= DIGEST_MAX_BYTES);
    out
}

/// Build live `PrincipleView` rows for the UI by inspecting disk metadata and content hashes.
/// Rejects symlinks escaping the repository or principles root (marking them `missing: true`
/// with an empty `abs_path` so UI cannot open or read outside files).
pub fn build_views(registry: &PrinciplesRegistry, repos: &[Repo], project_dir: &Path) -> Vec<PrincipleView> {
    registry
        .entries
        .iter()
        .map(|entry| {
            let (_, display_path) = resolve_source_path(&entry.source, repos, project_dir);
            match resolve_contained_source(&entry.source, repos, project_dir).and_then(|p| {
                let bytes = std::fs::read(&p)?;
                Ok((p, bytes))
            }) {
                Ok((canon_path, bytes)) => {
                    let current_bytes = bytes.len() as u64;
                    let hash = fnv1a_hex(&bytes);
                    let stale = !entry.content_hash.is_empty() && entry.content_hash != hash;
                    PrincipleView {
                        entry: entry.clone(),
                        abs_path: canon_path.to_string_lossy().into_owned(),
                        display_path,
                        missing: false,
                        stale,
                        current_bytes,
                    }
                }
                Err(_) => PrincipleView {
                    entry: entry.clone(),
                    abs_path: String::new(),
                    display_path,
                    missing: true,
                    stale: false,
                    current_bytes: 0,
                },
            }
        })
        .collect()
}

/// Refresh one entry's size, hash, and (unless `custom_digest`) extracted digest from disk.
/// Returns `true` only if the backing file exists strictly inside its owning root and was read.
pub fn refresh_entry_from_disk(entry: &mut PrincipleEntry, repos: &[Repo], project_dir: &Path, now: i64) -> bool {
    let Ok(canon) = resolve_contained_source(&entry.source, repos, project_dir) else {
        return false;
    };
    let Ok(bytes) = std::fs::read(&canon) else {
        return false;
    };
    entry.full_bytes = bytes.len() as u64;
    entry.content_hash = fnv1a_hex(&bytes);
    entry.updated_at = now;
    if !entry.custom_digest {
        let text = String::from_utf8_lossy(&bytes);
        entry.digest = extract_digest(&text, ENTRY_DIGEST_MAX_BYTES);
    }
    true
}

/// Generate a unique stable id for a new principle inside `registry`.
pub fn unique_id(registry: &PrinciplesRegistry, title: &str) -> String {
    let base = slugify(title, 36);
    let base = if base.is_empty() { "principle".to_owned() } else { base };
    if !registry.entries.iter().any(|e| e.id == base) {
        return base;
    }
    for n in 2..=99 {
        let cand = format!("{base}-{n}");
        if !registry.entries.iter().any(|e| e.id == cand) {
            return cand;
        }
    }
    format!("{base}-{}", crate::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_digest_handles_huge_100kb_doc_under_budget_fast() {
        let mut big = String::from("---\nname: Loom\n---\n\n# Design System: Loom\n\n");
        big.push_str("**The Five Inks Rule.** Only five state inks exist across Loom.\n");
        big.push_str("**The One Filled Button Rule.** At most one Contrast button per region.\n");
        big.push_str("- Mix 2 uses 28 pt semantic state_tile anchors with zero vertical edge bars.\n");
        for i in 0..2_000 {
            big.push_str(&format!("- Filler paragraph line {i} explaining typography and warm linen surfaces.\n"));
        }
        assert!(big.len() > 100_000, "doc should be > 100 KB, got {}", big.len());

        let t0 = std::time::Instant::now();
        let digest = extract_digest(&big, ENTRY_DIGEST_MAX_BYTES);
        assert!(t0.elapsed().as_millis() < 50, "digest extraction took {:?}", t0.elapsed());
        assert!(digest.len() <= ENTRY_DIGEST_MAX_BYTES);
        assert!(digest.contains("The Five Inks Rule"));
        assert!(digest.contains("The One Filled Button Rule"));
    }

    #[test]
    fn format_brief_section_enforces_hard_2400_byte_cap_with_16_entries() {
        let mut reg = PrinciplesRegistry { version: 1, next_seq: 0, entries: Vec::new() };
        for i in 0..MAX_PRINCIPLES {
            reg.entries.push(PrincipleEntry {
                id: format!("doc-{i}"),
                title: format!("Constitutional Document Number {i} With Long Title"),
                source: PrincipleSource::RepoFile { repo: "loom".into(), rel_path: format!("docs/principle_{i}.md") },
                always_inject: true,
                digest: "A".repeat(ENTRY_DIGEST_MAX_BYTES),
                custom_digest: false,
                full_bytes: 120_000,
                content_hash: "deadbeef".into(),
                updated_at: 1_000,
                seq: (i as u64) + 1,
            });
        }
        let repos = vec![Repo {
            name: "loom".into(),
            path: "/tmp/loom".into(),
            base: "main".into(),
            use_worktree: true,
            setup_cmd: String::new(),
            teardown_cmd: String::new(),
        }];
        let section = format_brief_section(&reg, &repos, Path::new("/tmp/proj"));
        assert!(section.starts_with("\n## Lasting principles\n"));
        assert!(section.len() <= DIGEST_MAX_BYTES, "section exceeded cap: {} > {}", section.len(), DIGEST_MAX_BYTES);
    }

    #[test]
    fn safe_paths_reject_traversal() {
        safe_doc_filename("../evil.md").unwrap_err();
        safe_doc_filename("sub/doc.md").unwrap_err();
        assert_eq!(safe_doc_filename("Product Principles").unwrap(), "product-principles.md");
        safe_rel_path("../secret.md").unwrap_err();
        safe_rel_path("/etc/passwd").unwrap_err();
        assert_eq!(safe_rel_path("./docs/DESIGN.md").unwrap(), "docs/DESIGN.md");
    }
}
