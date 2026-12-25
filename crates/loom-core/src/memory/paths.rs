//! Path glob matching, path extraction, and backfill glob suggestions for project memory.

use super::format::clean_paths;
use super::types::{
    should_auto_scope, MemoryKind, Section, MAX_SUGGESTED_GLOBS, ROLLUP_GLOB_THRESHOLD,
};

pub(super) fn normalize_rel(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_owned();
    }
    s.trim_start_matches('/').to_owned()
}

/// Expand at most one brace alternation group `{a,b,c}` (bounded to 16 branches).
fn expand_braces(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else { return vec![pattern.to_owned()] };
    let Some(rel_close) = pattern[open + 1..].find('}') else { return vec![pattern.to_owned()] };
    let close = open + 1 + rel_close;
    let prefix = &pattern[..open];
    let suffix = &pattern[close + 1..];
    let alts: Vec<&str> = pattern[open + 1..close].split(',').take(16).collect();
    if alts.len() <= 1 {
        return vec![pattern.to_owned()];
    }
    alts.into_iter().map(|a| format!("{prefix}{}{suffix}", a.trim())).collect()
}

/// Match one path segment against a pattern segment supporting `*` and `?`.
fn segment_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn segments_match(p_segs: &[&str], t_segs: &[&str]) -> bool {
    let (pn, tn) = (p_segs.len(), t_segs.len());
    let mut dp = vec![vec![false; tn + 1]; pn + 1];
    dp[0][0] = true;
    for i in 1..=pn {
        if p_segs[i - 1] == "**" {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=pn {
        for j in 1..=tn {
            if p_segs[i - 1] == "**" {
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            } else if dp[i - 1][j - 1] && segment_match(p_segs[i - 1], t_segs[j - 1]) {
                dp[i][j] = true;
            }
        }
    }
    dp[pn][tn]
}

/// Match a path against a glob pattern (`*`, `?`, `**`, single `{a,b}`, and trailing `/` prefix).
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let raw_pat = pattern.trim();
    let raw_path = path.trim();
    if raw_pat.is_empty() || raw_path.is_empty() {
        return false;
    }
    let path_is_abs = raw_path.starts_with('/');
    let pat_is_abs = raw_pat.starts_with('/');
    let norm_path = normalize_rel(raw_path);
    if norm_path.is_empty() {
        return false;
    }
    let t_segs: Vec<&str> = norm_path.split('/').filter(|s| !s.is_empty()).collect();

    for expanded in expand_braces(raw_pat) {
        let mut norm_pat = normalize_rel(&expanded);
        if norm_pat.ends_with('/') {
            norm_pat.push_str("**");
        }
        if norm_pat.is_empty() {
            continue;
        }
        let p_segs: Vec<&str> = norm_pat.split('/').filter(|s| !s.is_empty()).collect();
        if segments_match(&p_segs, &t_segs) {
            return true;
        }
        // Allow repo-relative globs to match absolute paths that end with the repo-relative path.
        if path_is_abs && !pat_is_abs {
            let mut prefixed = Vec::with_capacity(p_segs.len() + 1);
            prefixed.push("**");
            prefixed.extend(p_segs.iter().copied());
            if segments_match(&prefixed, &t_segs) {
                return true;
            }
        }
    }
    false
}

pub(super) fn section_matches_paths(s: &Section, target_paths: &[String]) -> bool {
    if s.paths.is_empty() || target_paths.is_empty() {
        return false;
    }
    s.paths.iter().any(|glob| {
        target_paths.iter().any(|p| {
            if glob_match(glob, p) {
                return true;
            }
            // Directory target like `crates/loom-core/src/hub/` matches globs under that folder.
            if p.ends_with('/') {
                let norm_glob = normalize_rel(glob);
                let norm_dir = normalize_rel(p);
                return norm_glob.starts_with(&norm_dir) || glob_match(glob, &format!("{norm_dir}__file__"));
            }
            false
        })
    })
}

/// Extract candidate file and directory paths from thread titles, prompts, or messages.
pub fn extract_paths(text: &str) -> Vec<String> {
    fn trim_edges(s: &str) -> &str {
        s.trim_start_matches(['`', '\'', '"', '(', '[', '<', '{', ',', ';', '!', '?'])
            .trim_end_matches(['`', '\'', '"', ')', ']', '>', '}', ',', ';', '!', '?', '.', ':'])
    }
    let mut out = Vec::new();
    for raw in text.split_whitespace() {
        let mut tok = trim_edges(raw);
        if tok.is_empty() || tok.contains("://") || tok.contains('@') || tok.starts_with("loom-thread:") {
            continue;
        }
        // Strip trailing `:line` or `:line:col` suffixes (e.g. `hub/threads.rs:2811`).
        while let Some((head, tail)) = tok.rsplit_once(':') {
            if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
                tok = head;
            } else {
                break;
            }
        }
        tok = tok.trim_end_matches(['.', ':']);
        while let Some(rest) = tok.strip_prefix("./") {
            tok = rest;
        }
        if tok.is_empty() || tok.len() > 240 {
            continue;
        }
        let has_slash = tok.contains('/');
        let valid = if has_slash {
            let segs = tok.split('/').filter(|seg| !seg.is_empty() && seg.chars().any(|c| c.is_ascii_alphanumeric())).count();
            if tok.starts_with('/') { segs >= 2 } else { segs >= 1 }
        } else if let Some((stem, ext)) = tok.rsplit_once('.') {
            !stem.is_empty()
                && stem.chars().any(|c| c.is_ascii_alphabetic())
                && (1..=8).contains(&ext.len())
                && ext.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
        } else {
            false
        };
        if valid {
            let s = tok.to_owned();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

fn is_container_dir(seg: &str) -> bool {
    matches!(seg, "crates" | "packages" | "apps" | "libs" | "services")
}

fn is_noise_file(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    matches!(base, ".DS_Store" | "Cargo.lock" | "package-lock.json" | "pnpm-lock.yaml" | "yarn.lock")
}

fn is_known_repo_root(seg: &str) -> bool {
    matches!(
        seg,
        "crates" | "loomctl" | "scripts" | "docs" | "fixtures" | "tests" | "bin" | "src" | "assets" | ".claude" | ".github" | "packages" | "apps" | "libs" | "services"
    )
}

fn is_excluded_text_root(seg: &str) -> bool {
    matches!(seg, "target" | "debug" | "projects" | "threads" | "library" | "attachments" | "tmp" | "var" | "usr" | "opt" | "etc")
}

fn is_code_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "rs" | "py" | "sh" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "toml" | "json" | "md" | "tla" | "cfg" | "swift" | "go" | "c" | "h" | "html" | "css" | "yml" | "yaml" | "sql"
    )
}

fn collapse_subsumed_globs(globs: &mut Vec<String>) {
    globs.sort();
    globs.dedup();
    let snapshot = globs.clone();
    globs.retain(|g| {
        // Drop a wildcard-prefixed `**/dir/**` if a concrete `.../dir/**` is already present.
        if let Some(tail) = g.strip_prefix("**/")
            && snapshot.iter().any(|other| other != g && !other.starts_with("**/") && (other == tail || other.ends_with(&format!("/{tail}"))))
        {
            return false;
        }
        // Drop any glob already covered by a broader parent `dir/**` glob.
        !snapshot.iter().any(|other| {
            if other == g {
                return false;
            }
            if let Some(prefix) = other.strip_suffix("/**") {
                g.starts_with(&format!("{prefix}/"))
            } else {
                false
            }
        })
    });
}

fn dir_glob_depth(glob: &str) -> Option<(usize, usize)> {
    if glob.starts_with("**/") {
        return None;
    }
    let dir = glob.strip_suffix("/**")?;
    let segs: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        return None;
    }
    let min_depth = if is_container_dir(segs[0]) { 2 } else { 1 };
    Some((segs.len(), min_depth))
}

/// Convert repo-relative file/directory paths (e.g. from `git::changed_files`) into compact,
/// directory-level globs (preferring `crates/loom-core/src/hub/**` over single-file globs).
pub fn suggest_path_globs(paths: &[String]) -> Vec<String> {
    let mut globs = Vec::new();
    for raw in paths {
        let mut s = raw.trim().replace('\\', "/");
        while let Some(rest) = s.strip_prefix("./") {
            s = rest.to_owned();
        }
        if s.is_empty() || s.starts_with('/') || s.starts_with('~') || s.contains("://") || s.contains('<') || s.contains('>') || s.contains("..") || is_noise_file(&s) {
            continue;
        }
        let glob = if s.ends_with("/**") {
            let trimmed = s.trim_end_matches("/**").trim_end_matches('/');
            if trimmed.is_empty() {
                continue;
            }
            format!("{trimmed}/**")
        } else if let Some(dir) = s.strip_suffix('/') {
            let trimmed = dir.trim_end_matches('/');
            if trimmed.is_empty() {
                continue;
            }
            format!("{trimmed}/**")
        } else if let Some((parent, leaf)) = s.rsplit_once('/') {
            let parent = parent.trim_end_matches('/');
            if parent.is_empty() {
                continue;
            }
            if is_container_dir(parent) && !leaf.contains('.') && !leaf.contains('*') {
                format!("{parent}/{leaf}/**")
            } else {
                format!("{parent}/**")
            }
        } else {
            // Root-level file with no parent directory: keep exact name, never emit `**`.
            s
        };
        if !globs.contains(&glob) {
            globs.push(glob);
        }
    }

    collapse_subsumed_globs(&mut globs);

    // Roll up deeper subdirectories when a change touches many folders in the same crate/tree.
    while globs.len() > ROLLUP_GLOB_THRESHOLD {
        let Some(max_depth) = globs.iter().filter_map(|g| dir_glob_depth(g)).filter(|(d, min)| d > min).map(|(d, _)| d).max() else {
            break;
        };
        for g in &mut globs {
            if let Some((d, min)) = dir_glob_depth(g)
                && d == max_depth
                && d > min
                && let Some(dir) = g.strip_suffix("/**")
                && let Some((parent, _)) = dir.rsplit_once('/')
            {
                *g = format!("{parent}/**");
            }
        }
        collapse_subsumed_globs(&mut globs);
    }

    globs.truncate(MAX_SUGGESTED_GLOBS);
    clean_paths(&globs)
}

/// Extract directory-level globs from referenced crate/file paths in a memory section's title and content.
pub fn extract_backfill_globs(title: &str, content: &str) -> Vec<String> {
    extract_backfill_globs_for_crates(title, content, &[])
}

/// Like [`extract_backfill_globs`], also resolving Rust crate paths (`loom_core::...`) for crates
/// present in `known_crates`.
pub fn extract_backfill_globs_for_crates(title: &str, content: &str, known_crates: &[String]) -> Vec<String> {
    let mut combined = String::with_capacity(title.len() + content.len() + 1);
    combined.push_str(title);
    combined.push('\n');
    combined.push_str(content);

    let mut raw_paths: Vec<String> = Vec::new();
    for tok in extract_paths(&combined) {
        if !tok.contains('/')
            || tok.starts_with('/')
            || tok.starts_with('~')
            || tok.starts_with('$')
            || tok.contains('<')
            || tok.contains('>')
            || tok.contains("..")
            || tok.contains(':')
            || tok.contains('=')
        {
            continue;
        }
        let first = tok.split('/').next().unwrap_or("");
        if first.is_empty() || is_excluded_text_root(first) {
            continue;
        }
        if first.starts_with('.') && !is_known_repo_root(first) {
            continue;
        }
        if is_known_repo_root(first) {
            let trimmed = tok.trim_end_matches('/');
            let last = trimmed.rsplit('/').next().unwrap_or("");
            if trimmed.ends_with("/**") || tok.ends_with('/') {
                raw_paths.push(tok);
            } else if last.contains('.') || first == "bin" {
                raw_paths.push(trimmed.to_owned());
            } else if trimmed.split('/').all(|seg| !seg.is_empty() && seg.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))) {
                // Directory reference like `crates/loom-core` or `crates/loom-core/src/hub`.
                raw_paths.push(format!("{trimmed}/"));
            }
        } else if let Some((parent, leaf)) = tok.rsplit_once('/')
            && let Some((stem, ext)) = leaf.rsplit_once('.')
            && !stem.is_empty()
            && is_code_extension(ext)
            && parent.split('/').all(|seg| !seg.is_empty() && seg.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_')))
        {
            // Partial repo path like `hub/threads.rs` or `view/settings.rs`.
            raw_paths.push(format!("**/{parent}/**"));
        }
    }

    if !known_crates.is_empty() {
        for raw in combined.split_whitespace() {
            let tok = raw
                .trim_start_matches(['`', '\'', '"', '(', '[', '<', '{', ',', ';'])
                .trim_end_matches(['`', '\'', '"', ')', ']', '>', '}', ',', ';', '.', ':']);
            // Only match explicit Rust module paths (`loom_core::checks`), never bare prose crate names.
            let Some((head, tail)) = tok.split_once("::") else { continue };
            if head.is_empty() || tail.is_empty() {
                continue;
            }
            let kebab = head.replace('_', "-");
            if known_crates.iter().any(|c| c == &kebab) {
                raw_paths.push(format!("crates/{kebab}/**"));
            }
        }
    }

    suggest_path_globs(&raw_paths)
}

/// Derive suggested path globs for a code worker thread's memory candidate when `paths` is empty.
/// Keeps `Preference` and `Requirement` global (empty) by default.
pub fn suggest_candidate_paths(kind: &MemoryKind, worktree_changed: &[String], title: &str, content: &str, fallback_paths: &[String]) -> Vec<String> {
    if !should_auto_scope(kind) {
        return Vec::new();
    }
    let from_diff = suggest_path_globs(worktree_changed);
    if !from_diff.is_empty() {
        return from_diff;
    }
    let from_text = extract_backfill_globs(title, content);
    if !from_text.is_empty() {
        return from_text;
    }
    let fallback_text = fallback_paths.join(" ");
    extract_backfill_globs("", &fallback_text)
}
