//! What each thread made, for the Overview's Files tab: a research thread's work folder, and a
//! code thread's changed and new files (never its whole checkout). Each file gets a title and a
//! short excerpt read from its first 8 KB, so `notes.md` shows as what it is. Pure functions over
//! paths; the app runs them off the UI thread. Shaped after a mission files tab.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::path::{Path, PathBuf};

/// The most files listed for one research work folder (kept newest-first).
pub const FILES_PER_THREAD: usize = 200;
/// Walk ceiling for one research work folder: max entries inspected and max directory depth.
const FOLDER_MAX_ENTRIES: usize = 10_000;
const FOLDER_MAX_DEPTH: usize = 16;
/// How much of a file is read for its title and excerpt.
const HEAD_BYTES: usize = 8 * 1024;
const EXCERPT_CHARS: usize = 280;
const SKIP_DIRS: [&str; 42] = [
    "node_modules", "target", "__pycache__", "venv", "virtualenv", "site-packages",
    "htmlcov", "pytest_cache", "mypy_cache", "ruff_cache", "parcel-cache", "storybook-static",
    "bower_components", "jspm_packages", "dist", "deriveddata", "xcuserdata",
    ".git", ".venv", ".build", ".next", ".nuxt", ".turbo", ".cache", ".parcel-cache", ".pytest_cache",
    ".mypy_cache", ".ruff_cache", ".tox", ".nox", ".gradle", ".swiftpm", ".worktrees", ".scratch",
    ".svelte-kit", ".output", ".vite", ".angular", ".terraform", ".direnv", ".yarn", ".pnpm-store",
];
const SKIP_DIR_PREFIXES: [&str; 4] = ["target-", "target_", "cargo-target", "cmake-build-"];
const SKIP_DIR_SUFFIXES: [&str; 8] = [".dsym", ".xcarchive", ".xcresult", ".app", ".framework", ".xcframework", ".egg-info", ".dist-info"];
const MAX_GITIGNORE_BYTES: u64 = 64 * 1024;
const RULE_NEG: u8 = 1;
const RULE_DIR: u8 = 2;
const RULE_ANCHOR: u8 = 4;

/// True when a directory name is a build, dependency, cache, or tool-generated folder.
pub fn is_excluded_dir_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    SKIP_DIRS.contains(&low.as_str()) || SKIP_DIR_PREFIXES.iter().any(|p| low.starts_with(p)) || SKIP_DIR_SUFFIXES.iter().any(|s| low.ends_with(s)) || (low.starts_with('.') && (low.contains("tmp") || low.contains("temp") || low.contains("cache")))
}

/// True when any directory component of `rel` belongs to an excluded build/cache/ignored directory.
pub fn is_excluded_rel_path(rel: &str) -> bool {
    let mut parts = rel.split(['/', '\\']).filter(|p| !p.is_empty()).peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_some() && is_excluded_dir_name(part) { return true; }
    }
    false
}

#[derive(Clone)]
struct IgnoreRule { base: PathBuf, pattern: String, flags: u8 }

fn load_gitignore(dir: &Path) -> Vec<IgnoreRule> {
    let path = dir.join(".gitignore");
    if std::fs::metadata(&path).map_or(true, |m| !m.is_file() || m.len() > MAX_GITIGNORE_BYTES) { return Vec::new(); }
    let Ok(raw) = std::fs::read_to_string(&path) else { return Vec::new() };
    raw.lines().filter_map(|line| {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') { return None; }
        let (neg, r) = t.strip_prefix('!').map_or((0, t), |r| (RULE_NEG, r));
        let (dir_f, r) = r.strip_suffix('/').map_or((0, r), |r| (RULE_DIR, r));
        let (anc, pat) = r.strip_prefix('/').map_or((if r.contains('/') { RULE_ANCHOR } else { 0 }, r), |r| (RULE_ANCHOR, r));
        (!pat.is_empty()).then(|| IgnoreRule { base: dir.to_path_buf(), pattern: pat.to_owned(), flags: neg | dir_f | anc })
    }).collect()
}

fn glob_match(pat: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pat.chars().collect(), text.chars().collect());
    let (mut pi, mut ti, mut sp, mut st) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) { pi += 1; ti += 1; }
        else if pi < p.len() && p[pi] == '*' { sp = Some(pi); pi += 1; st = ti; }
        else if let Some(s) = sp { pi = s + 1; st += 1; ti = st; }
        else { return false; }
    }
    p[pi..].iter().all(|&c| c == '*')
}

fn ignored_by_rules(rules: &[IgnoreRule], path: &Path, name: &str, is_dir: bool) -> bool {
    rules.iter().fold(false, |acc, r| {
        if (r.flags & RULE_DIR) != 0 && !is_dir { return acc; }
        let hit = if (r.flags & RULE_ANCHOR) != 0 {
            path.strip_prefix(&r.base).ok().is_some_and(|rel| glob_match(&r.pattern, &rel.to_string_lossy().replace('\\', "/")))
        } else { glob_match(&r.pattern, name) };
        if hit { (r.flags & RULE_NEG) == 0 } else { acc }
    })
}

/// How a code thread's file differs from its base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change { New, Changed, Deleted }

impl Change {
    pub fn word(self) -> &'static str { match self { Change::New => "new", Change::Changed => "changed", Change::Deleted => "deleted" } }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileEntry {
    pub abs: PathBuf,
    /// Relative to the thread's folder.
    pub rel: String,
    pub name: String,
    /// The document's first heading or HTML title.
    pub title: Option<String>,
    /// Its first lines of prose (the row's tooltip).
    pub excerpt: Option<String>,
    pub size: u64,
    /// Unix seconds (0 when unknown, as for a deleted file).
    pub modified: i64,
    /// For a code thread: how it differs from the base. None for a work-folder file.
    pub change: Option<Change>,
}

impl FileEntry {
    /// What the row leads with: the title when the file has one, else its name.
    pub fn display_name(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.name)
    }
}

/// Titles and excerpts already read, by (path, modified), so a rescan reads only what changed.
pub type HeadCache = HashMap<(PathBuf, i64), (Option<String>, Option<String>)>;

fn modified(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

fn entry(root: &Path, abs: PathBuf, change: Option<Change>, cache: &mut HeadCache) -> Option<FileEntry> {
    let rel = abs.strip_prefix(root).ok()?.to_string_lossy().into_owned();
    let name = abs.file_name()?.to_string_lossy().into_owned();
    let (size, modified) = match std::fs::metadata(&abs) {
        Ok(m) if m.is_file() => (m.len(), modified(&m)),
        Ok(_) => return None,
        Err(_) => (0, 0),
    };
    let (title, excerpt) = if modified > 0 { cache.entry((abs.clone(), modified)).or_insert_with(|| head(&abs)).clone() } else { (None, None) };
    Some(FileEntry { abs, rel, name, title, excerpt, size, modified, change })
}

/// Newest first; ties by path, so the list never shuffles between scans.
fn newest_first(v: &mut [FileEntry]) {
    v.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.rel.cmp(&b.rel)));
}

/// Every file in a research work folder (hidden, build/cache, `.gitignore`, and nested `.git`
/// skipped; keeps the newest [`FILES_PER_THREAD`] files). Walks shallowest- and newest-dir-first,
/// bounded by `FOLDER_MAX_ENTRIES` and `FOLDER_MAX_DEPTH`. Never scans a git checkout root.
pub fn scan_folder(dir: &Path, cache: &mut HeadCache) -> Vec<FileEntry> { scan_folder_with_limits(dir, cache, FOLDER_MAX_ENTRIES, FOLDER_MAX_DEPTH) }

fn scan_folder_with_limits(dir: &Path, cache: &mut HeadCache, max_entries: usize, max_depth: usize) -> Vec<FileEntry> {
    if dir.join(".git").exists() { return Vec::new(); }
    let (mut queue, mut rule_sets, mut visited) = (BinaryHeap::new(), vec![Vec::new()], 0usize);
    let mut top: BinaryHeap<(Reverse<i64>, PathBuf)> = BinaryHeap::with_capacity(FILES_PER_THREAD + 1);
    queue.push((Reverse(0), 0, Reverse(dir.to_path_buf()), 0));
    while visited < max_entries && let Some((Reverse(depth), _, Reverse(d), r_idx)) = queue.pop() {
        let extra = load_gitignore(&d);
        let r_idx = if extra.is_empty() { r_idx } else { let mut n = rule_sets[r_idx].clone(); n.extend(extra); rule_sets.push(n); rule_sets.len() - 1 };
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for item in rd.take(max_entries - visited) {
            visited += 1;
            let Ok(e) = item else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') { continue; }
            let path = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() && depth < max_depth && !is_excluded_dir_name(&name) && !path.join(".git").exists() && !ignored_by_rules(&rule_sets[r_idx], &path, &name, true) =>
                    queue.push((Reverse(depth + 1), e.metadata().ok().map_or(0, |m| modified(&m)), Reverse(path), r_idx)),
                Ok(t) if t.is_file() && !ignored_by_rules(&rule_sets[r_idx], &path, &name, false) => {
                    let cand = (Reverse(e.metadata().ok().map_or(0, |m| modified(&m))), path);
                    if top.len() < FILES_PER_THREAD { top.push(cand); }
                    else if let Some(worst) = top.peek() && cand < *worst { top.pop(); top.push(cand); }
                }
                _ => {}
            }
        }
    }
    let mut out: Vec<FileEntry> = top.into_iter().filter_map(|(_, p)| entry(dir, p, None, cache)).collect();
    newest_first(&mut out);
    out
}

/// A code thread's files that differ from its base: every tracked changed/added/deleted file and
/// every untracked non-ignored file outside excluded build/cache directories (never truncated).
pub fn scan_worktree(worktree: &Path, base_oid: &str, cache: &mut HeadCache) -> Vec<FileEntry> {
    let run = |args: &[&str]| crate::git::git(worktree, args).ok().filter(|o| o.ok).map(|o| o.stdout).unwrap_or_default();
    let (diff_out, untracked_out) = std::thread::scope(|s| {
        let d = s.spawn(|| run(&["diff", "--name-status", "--no-renames", base_oid]));
        let u = run(&["ls-files", "--others", "--exclude-standard"]);
        (d.join().unwrap_or_default(), u)
    });
    let mut changes: Vec<(String, Change)> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for line in diff_out.lines() {
        let mut parts = line.splitn(2, '\t');
        let (Some(status), Some(path)) = (parts.next(), parts.next()) else { continue };
        let change = match status.chars().next() { Some('A') => Change::New, Some('D') => Change::Deleted, _ => Change::Changed };
        seen.insert(path.to_owned());
        changes.push((path.to_owned(), change));
    }
    for path in untracked_out.lines().filter(|l| !l.is_empty() && !is_excluded_rel_path(l) && !seen.contains(*l)) {
        changes.push((path.to_owned(), Change::New));
    }
    let mut out: Vec<FileEntry> = changes.into_iter().filter_map(|(rel, change)| entry(worktree, worktree.join(&rel), Some(change), cache)).collect();
    newest_first(&mut out);
    out
}

/// A short label for the file's kind: its extension in capitals (at most 5 letters, "MD" for
/// Markdown), or nothing when it has none.
pub fn badge(name: &str) -> String {
    let ext = Path::new(name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "" => String::new(),
        "markdown" => "MD".to_owned(),
        e => e.to_ascii_uppercase().chars().take(5).collect(),
    }
}

/// The title and excerpt of a document: Markdown's first heading (front matter, code, tables and
/// leading "Label: value" lines skipped), HTML's `<title>`, or a plain text file's first lines.
/// Other kinds have none.
pub fn head(path: &Path) -> (Option<String>, Option<String>) {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "md" | "markdown" | "html" | "htm" | "txt" | "log" | "csv") {
        return (None, None);
    }
    let Ok(f) = std::fs::File::open(path) else {
        return (None, None);
    };
    let mut bytes = Vec::with_capacity(HEAD_BYTES);
    if std::io::Read::read_to_end(&mut std::io::Read::take(f, HEAD_BYTES as u64), &mut bytes).is_err() {
        return (None, None);
    }
    // A cut in the middle of a character drops up to three bytes until it reads.
    let text = loop {
        match std::str::from_utf8(&bytes) {
            Ok(s) => break s.to_owned(),
            Err(e) if bytes.len() - e.valid_up_to() <= 3 => bytes.truncate(e.valid_up_to()),
            Err(_) => return (None, None),
        }
    };
    match ext.as_str() {
        "md" | "markdown" => markdown_head(&text),
        "html" | "htm" => (html_title(&text), None),
        _ => (None, excerpt(text.lines().filter(|l| !l.trim().is_empty()).take(6).map(str::to_owned).collect())),
    }
}

fn excerpt(lines: Vec<String>) -> Option<String> {
    let joined = lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        return None;
    }
    Some(if joined.chars().count() > EXCERPT_CHARS { format!("{}…", joined.chars().take(EXCERPT_CHARS).collect::<String>().trim_end()) } else { joined })
}

fn strip_line_marks(line: &str, strip_heading: bool) -> String {
    let mut l = line.trim();
    if strip_heading {
        let hashes = l.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && l[hashes..].starts_with(' ') { l = l[hashes..].trim().trim_end_matches('#').trim(); }
    }
    for p in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ ", "> "] {
        if let Some(r) = l.strip_prefix(p) { l = r; break; }
    }
    let digits = l.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && l[digits..].starts_with(". ") { l = &l[digits + 2..]; }
    let (mut s, mut rest) = (String::with_capacity(l.len()), l);
    while let Some(open) = rest.find('[') {
        if strip_heading && rest[open..].starts_with("[[") && let Some(close) = rest[open + 2..].find("]]") {
            s.push_str(&rest[..open]); s.push_str(&rest[open + 2..open + 2 + close]);
            rest = &rest[open + 2 + close + 2..];
            continue;
        }
        let after = &rest[open + 1..];
        match after.find("](").and_then(|c| after[c + 2..].find(')').map(|e| (c, c + 2 + e))) {
            Some((c, e)) => { s.push_str(&rest[..open]); s.push_str(&after[..c]); rest = &after[e + 1..]; }
            None => { s.push_str(&rest[..open + 1]); rest = after; }
        }
    }
    s.push_str(rest);
    s.replace("**", "").replace("__", "").replace("~~", "").replace('`', "").replace("\\(", "(").replace("\\)", ")").trim().to_owned()
}

fn strip_marks(line: &str) -> String {
    let s = strip_line_marks(line, false);
    // A whole line in *…* or _…_ (a byline, a date) is not prose.
    if (s.starts_with('*') && s.ends_with('*') || s.starts_with('_') && s.ends_with('_')) && s.len() > 2 { return String::new(); }
    s
}

/// Strip inline Markdown syntax (`# `, bullets, `[label](url)`, `[[Pill]]`, `**`, backticks,
/// escaped parens) into single-line plain text for snippets and cards (F13).
pub fn strip_markdown_plain(raw: &str) -> String {
    raw.lines()
        .filter(|l| { let t = l.trim(); !t.is_empty() && !t.starts_with("```") && !t.starts_with("~~~") })
        .map(|l| strip_line_marks(l, true).split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// "Build: 1042", "Date: 6 Nov": a short label and a colon before the first prose.
fn is_metadata(line: &str) -> bool {
    let labels = line.split(". ").filter(|part| {
        let Some((head, _)) = part.trim_start_matches('*').split_once(": ") else { return false };
        let words: Vec<&str> = head.split(' ').collect();
        (1..=3).contains(&words.len()) && head.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && head.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ')
    });
    let n = labels.count();
    n >= 1 && (line.chars().count() <= 100 || n >= 2)
}

fn markdown_head(text: &str) -> (Option<String>, Option<String>) {
    let mut lines = text.lines().peekable();
    // YAML front matter.
    if lines.peek().is_some_and(|l| l.trim() == "---") {
        lines.next();
        for l in lines.by_ref() {
            if l.trim() == "---" {
                break;
            }
        }
    }
    let (mut title, mut prose, mut fence) = (None, Vec::new(), false);
    for raw in lines {
        let l = raw.trim();
        if l.starts_with("```") || l.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let hashes = l.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && l[hashes..].starts_with(' ') {
            if !prose.is_empty() {
                break;
            }
            if title.is_none() {
                let t = strip_marks(l[hashes..].trim().trim_end_matches('#').trim());
                title = (!t.is_empty()).then_some(t);
            }
            continue;
        }
        if l.is_empty() {
            if !prose.is_empty() {
                break;
            }
            continue;
        }
        if l.starts_with('|') || l.starts_with('<') || (l.len() >= 3 && l.chars().next().is_some_and(|first| "-*_=".contains(first) && l.chars().all(|c| c == first))) {
            continue;
        }
        if prose.is_empty() && is_metadata(&strip_marks(l)) {
            continue;
        }
        let s = strip_marks(l);
        if !s.is_empty() {
            prose.push(s);
        }
        if prose.iter().map(|p| p.chars().count()).sum::<usize>() >= EXCERPT_CHARS {
            break;
        }
    }
    (title, excerpt(prose))
}

fn html_title(text: &str) -> Option<String> {
    let low = text.to_ascii_lowercase();
    let start = low.find("<title>")? + 7;
    let end = start + low[start..].find("</title>")?;
    let t = text[start..end].replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&nbsp;", " ");
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    (!t.is_empty()).then_some(t)
}

/// Lower case, with the common accents folded ("Résumé" → "resume"), for search.
pub fn fold(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c.to_ascii_lowercase());
        } else {
            for lc in c.to_lowercase() {
                out.push(match lc {
                    'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
                    'ç' => 'c',
                    'è' | 'é' | 'ê' | 'ë' => 'e',
                    'ì' | 'í' | 'î' | 'ï' => 'i',
                    'ñ' => 'n',
                    'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
                    'ù' | 'ú' | 'û' | 'ü' => 'u',
                    'ý' | 'ÿ' => 'y',
                    c => c,
                });
            }
        }
    }
    out
}

/// Whether every word of the query is in the file's name, title or folder. An empty query
/// matches everything.
pub fn matches(e: &FileEntry, query: &str) -> bool {
    let hay = fold(&format!("{} {} {}", e.name, e.title.as_deref().unwrap_or(""), e.rel));
    fold(query).split_whitespace().all(|w| hay.contains(w))
}

/// How many rows a section shows before "Show all N": never folding away a single row.
pub fn shown(total: usize, limit: usize, open: bool) -> usize {
    if open || total <= limit + 1 { total } else { limit }
}

/// The largest file content search reads, and the most files it reads in one search.
pub const CONTENT_BYTES: u64 = 512 * 1024;
pub const CONTENT_FILES: usize = 400;

/// Search inside text files: for each file that holds every word of the query (any case, any
/// accent), the line where the first word first shows, cut to about 120 characters around it.
/// Binary files (a NUL in the first 8 KB), big files and files past the count limit are skipped.
pub fn content_hits(paths: &[PathBuf], query: &str) -> HashMap<PathBuf, String> {
    let words: Vec<String> = fold(query).split_whitespace().map(str::to_owned).collect();
    let mut out = HashMap::new();
    if words.is_empty() {
        return out;
    }
    for p in paths.iter().take(CONTENT_FILES) {
        if std::fs::metadata(p).map_or(true, |m| !m.is_file() || m.len() > CONTENT_BYTES) {
            continue;
        }
        let Ok(bytes) = std::fs::read(p) else { continue };
        if bytes.iter().take(HEAD_BYTES).any(|&b| b == 0) {
            continue;
        }
        let extracted = String::from_utf8_lossy(&bytes).into_owned();
        let folded = fold(&extracted);
        if !words.iter().all(|w| folded.contains(w.as_str())) {
            continue;
        }
        let hit_line = if extracted.is_ascii() {
            folded.find(words[0].as_str()).map(|pos| {
                let bytes = extracted.as_bytes();
                let start = bytes[..pos].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
                let mut end = bytes[pos..].iter().position(|&b| b == b'\n').map_or(bytes.len(), |i| pos + i);
                if end > start && bytes[end - 1] == b'\r' {
                    end -= 1;
                }
                &extracted[start..end]
            })
        } else {
            extracted.lines().find(|l| fold(l).contains(words[0].as_str()))
        };
        if let Some(line) = hit_line {
            out.insert(p.clone(), snippet(line, &words[0]));
        }
    }
    out
}

/// Extract a word-boundary-snapped window of `chars` around `at`, with `…` where trimmed (F13).
pub fn word_boundary_window(chars: &[char], at: usize, before: usize, after: usize) -> String {
    let len = chars.len();
    if len == 0 { return String::new(); }
    let at = at.min(len);
    let (mut from, mut to) = (at.saturating_sub(before), (at + after).min(len));
    if from > 0 && from < len && !chars[from].is_whitespace() && !chars[from - 1].is_whitespace()
        && let Some(sp) = (from..(from + 20).min(at)).find(|&i| chars[i].is_whitespace())
    {
        from = (sp + 1).min(len);
    }
    if to < len && to > from && !chars[to].is_whitespace() && !chars[to - 1].is_whitespace()
        && let Some(sp) = (to.saturating_sub(20).max(at.saturating_add(1).min(len))..to).rev().find(|&i| chars[i].is_whitespace())
    {
        to = sp;
    }
    let mut s: String = chars[from..to].iter().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if from > 0 { s = format!("…{s}"); }
    if to < len { s.push('…'); }
    s
}

/// About 120 characters of `line` around the first place `word` (folded) shows, snapped to word
/// boundaries. Folding can change a line's length ("ß" folds to "ss" in some forms), so the place
/// is clamped to the line.
pub fn snippet(line: &str, word: &str) -> String {
    let chars: Vec<char> = line.trim().chars().collect();
    let folded: Vec<char> = fold(&chars.iter().collect::<String>()).chars().collect();
    let w: Vec<char> = word.chars().collect();
    let at = (0..folded.len().saturating_sub(w.len().saturating_sub(1))).find(|&i| folded[i..].starts_with(&w)).unwrap_or(0).min(chars.len());
    word_boundary_window(&chars, at, 40, 80)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("loom-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn markdown_titles_skip_front_matter_metadata_and_marks() {
        let md = "---\ntitle: x\n---\n# Style **rule** map\n\nThe reviewers agree on [four](https://x) of six criteria.\nTwo need another round.\n\n## Details\nmore";
        assert_eq!(markdown_head(md), (Some("Style rule map".into()), Some("The reviewers agree on four of six criteria. Two need another round.".into())));
        let md = "# Results\n\n```\n# not a heading\n```\n| a | b |\n---\n- First finding";
        assert_eq!(markdown_head(md).1.as_deref(), Some("First finding"));
        let md = "*Last updated: 2026-11-11*\nBuild: 1042\n# Search ranking rule map\nDate: 6 Nov\n\nSix reviewers now agree: the drop is real.";
        assert_eq!(markdown_head(md), (Some("Search ranking rule map".into()), Some("Six reviewers now agree: the drop is real.".into())));
        assert_eq!(markdown_head("Just a note.\n#hashtag is not a heading"), (None, Some("Just a note. #hashtag is not a heading".into())));
        assert!(is_metadata("Judge: LLM RubricJudge") && !is_metadata("Six reviewers now agree: the drop is real."));
    }

    #[test]
    fn html_titles_decode_and_badges_say_the_kind() {
        assert_eq!(html_title("<html><TITLE>\n  Tone &amp; length\n</TITLE>"), Some("Tone & length".into()));
        assert_eq!(html_title("<title> </title>"), None);
        assert_eq!((badge("notes.md"), badge("a.PNG"), badge("x.markdown"), badge("Makefile"), badge("a.jsonld12")), ("MD".into(), "PNG".into(), "MD".into(), String::new(), "JSONL".into()));
    }

    #[test]
    fn a_work_folder_lists_its_files_newest_first_with_titles() {
        let d = tmp("folder");
        std::fs::create_dir_all(d.join("shots/deep")).unwrap();
        std::fs::create_dir_all(d.join("node_modules")).unwrap();
        std::fs::write(d.join("report.md"), "# Q3 incidents\n\nFour incidents; two from rounding.").unwrap();
        std::fs::write(d.join("shots/deep/b.png"), [0u8; 3]).unwrap();
        std::fs::write(d.join(".hidden.txt"), "x").unwrap();
        std::fs::write(d.join("node_modules/pkg.js"), "x").unwrap();
        let mut cache = HeadCache::new();
        let files = scan_folder(&d, &mut cache);
        let mut rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        rels.sort();
        assert_eq!(rels, ["report.md", "shots/deep/b.png"]);
        let r = files.iter().find(|f| f.name == "report.md").unwrap();
        assert_eq!((r.display_name(), r.excerpt.as_deref()), ("Q3 incidents", Some("Four incidents; two from rounding.")));
        assert_eq!(cache.len(), 2, "heads are kept for the next scan");
        assert!(scan_folder(&d.join("missing"), &mut cache).is_empty());
    }

    #[test]
    fn a_worktree_lists_only_what_differs_from_its_base() {
        let d = tmp("worktree");
        crate::git::tests::init_repo(&d);
        std::fs::write(d.join("keep.txt"), "same\n").unwrap();
        std::fs::write(d.join("edit.md"), "# Old\n").unwrap();
        std::fs::write(d.join("gone.txt"), "bye\n").unwrap();
        std::fs::write(d.join(".gitignore"), "build/\n").unwrap();
        crate::git::git(&d, &["add", "-A"]).unwrap();
        crate::git::git(&d, &["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "base"]).unwrap();
        let base = crate::git::resolve_oid(&d, "HEAD").unwrap();
        std::fs::write(d.join("edit.md"), "# The new plan\n\nShip it.").unwrap();
        std::fs::remove_file(d.join("gone.txt")).unwrap();
        std::fs::write(d.join("fresh.rs"), "fn main() {}").unwrap();
        std::fs::create_dir_all(d.join("build")).unwrap();
        std::fs::write(d.join("build/out.bin"), "x").unwrap();
        let files = scan_worktree(&d, &base, &mut HeadCache::new());
        let mut got: Vec<(&str, Change)> = files.iter().map(|f| (f.rel.as_str(), f.change.unwrap())).collect();
        got.sort_by_key(|(r, _)| *r);
        assert_eq!(got, [("edit.md", Change::Changed), ("fresh.rs", Change::New), ("gone.txt", Change::Deleted)]);
        assert_eq!(files.iter().find(|f| f.rel == "edit.md").unwrap().display_name(), "The new plan");
        assert_eq!(files.iter().find(|f| f.rel == "gone.txt").unwrap().size, 0);
    }

    #[test]
    fn content_search_finds_every_word_inside_text_files_only() {
        let d = tmp("content");
        std::fs::write(d.join("a.md"), "# Notes\n\nThe rounding bug sits in the café total, after tax.\nMore.").unwrap();
        std::fs::write(d.join("b.txt"), "rounding only").unwrap();
        std::fs::write(d.join("c.bin"), [b'r', 0, b'o', b'u']).unwrap();
        std::fs::write(d.join("big.txt"), "rounding cafe ".repeat(60_000)).unwrap();
        let paths: Vec<PathBuf> = ["a.md", "b.txt", "c.bin", "big.txt", "missing.txt"].iter().map(|n| d.join(n)).collect();
        let hits = content_hits(&paths, "ROUNDING cafe");
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[&d.join("a.md")], "The rounding bug sits in the café total, after tax.");
        assert!(content_hits(&paths, "  ").is_empty());
        let long = format!("{} needle {}", "x ".repeat(60), "y ".repeat(80));
        let s = snippet(&long, "needle");
        assert!(s.starts_with('…') && s.ends_with('…') && s.contains("needle") && s.chars().count() <= 124, "{s}");
        // A word whose fold differs in length from the line never cuts out of bounds.
        let odd = format!("{}İ needle", "İ".repeat(200));
        assert!(snippet(&odd, "needle").chars().count() <= 124);
        assert_eq!(snippet("short", ""), "short");
    }

    #[test]
    fn search_is_every_word_any_case_any_accent() {
        let e = FileEntry { abs: "/x/judge/rubric/a.md".into(), rel: "judge/rubric/a.md".into(), name: "rubric-check.md".into(), title: Some("Judge coverage".into()), excerpt: None, size: 1, modified: 1, change: None };
        assert!(matches(&e, "JUDGE rubric") && matches(&e, "  ") && !matches(&e, "judge missing"));
        let r = FileEntry { name: "résumé.md".into(), rel: "résumé.md".into(), title: None, ..e.clone() };
        assert!(matches(&r, "resume"));
        assert_eq!((shown(20, 5, false), shown(20, 5, true), shown(6, 5, false)), (5, 20, 6));
    }

    #[test]
    fn f04_excludes_build_cache_and_gitignored_directories_in_folder_and_worktree_scans() {
        let d = tmp("f04-folder");
        std::fs::write(d.join(".gitignore"), "custom_gen/\n*.generated.bin\n").unwrap();
        for dir in ["src", "pkg/server", "env", "out"] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
        }
        std::fs::write(d.join("notes.md"), "# Summary\n").unwrap();
        std::fs::write(d.join("src/app.rs"), "fn main() {}\n").unwrap();
        std::fs::write(d.join("pkg/server/handler.go"), "package server\n").unwrap();
        std::fs::write(d.join("env/dev.toml"), "mode = \"dev\"\n").unwrap();
        std::fs::write(d.join("out/report.md"), "# Report\n").unwrap();
        for dir in ["DerivedData/Index", "target-bench", "MyApp.dSYM/Contents", "venv/lib", "custom_gen"] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
            std::fs::write(d.join(dir).join("junk.txt"), "noise").unwrap();
        }
        std::fs::write(d.join("blob.generated.bin"), "noise").unwrap();
        let files = scan_folder(&d, &mut HeadCache::new());
        let mut rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        rels.sort();
        assert_eq!(rels, ["env/dev.toml", "notes.md", "out/report.md", "pkg/server/handler.go", "src/app.rs"], "build/cache/gitignored dirs excluded while keeping pkg/env/out: {rels:?}");

        let wt = tmp("f04-worktree");
        crate::git::tests::init_repo(&wt);
        std::fs::create_dir_all(wt.join("pkg/server")).unwrap();
        std::fs::create_dir_all(wt.join("MyApp.xcodeproj")).unwrap();
        std::fs::create_dir_all(wt.join("dist")).unwrap();
        std::fs::write(wt.join("pkg/server/handler.go"), "package server\n").unwrap();
        std::fs::write(wt.join("MyApp.xcodeproj/project.pbxproj"), "old\n").unwrap();
        std::fs::write(wt.join("dist/tracked.txt"), "old\n").unwrap();
        crate::git::git(&wt, &["add", "-A"]).unwrap();
        crate::git::git(&wt, &["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "base"]).unwrap();
        let base = crate::git::resolve_oid(&wt, "HEAD").unwrap();
        // Tracked diff changes (even under pkg/, *.xcodeproj, or dist/) are ALWAYS kept.
        std::fs::write(wt.join("pkg/server/handler.go"), "package server // updated\n").unwrap();
        std::fs::write(wt.join("MyApp.xcodeproj/project.pbxproj"), "new\n").unwrap();
        std::fs::write(wt.join("dist/tracked.txt"), "new\n").unwrap();
        // Untracked legitimate source/config files (including .github, .cargo, src/caches) are kept.
        std::fs::create_dir_all(wt.join(".github/workflows")).unwrap();
        std::fs::create_dir_all(wt.join(".cargo")).unwrap();
        std::fs::create_dir_all(wt.join("src/caches")).unwrap();
        std::fs::write(wt.join(".github/workflows/ci.yml"), "name: ci\n").unwrap();
        std::fs::write(wt.join(".cargo/config.toml"), "[build]\n").unwrap();
        std::fs::write(wt.join("src/caches/lru.rs"), "pub struct Lru;\n").unwrap();
        // Untracked build/cache/dependency directories are excluded.
        for dir in ["DerivedData", "target-bench", ".scratch", ".cache"] {
            std::fs::create_dir_all(wt.join(dir)).unwrap();
            std::fs::write(wt.join(dir).join("artifact.dat"), "noise").unwrap();
        }
        let wt_files = scan_worktree(&wt, &base, &mut HeadCache::new());
        let mut wt_rels: Vec<&str> = wt_files.iter().map(|f| f.rel.as_str()).collect();
        wt_rels.sort();
        assert_eq!(
            wt_rels,
            [".cargo/config.toml", ".github/workflows/ci.yml", "MyApp.xcodeproj/project.pbxproj", "dist/tracked.txt", "pkg/server/handler.go", "src/caches/lru.rs"],
            "tracked git diff changes and plausible source/config dirs stay listed while untracked build/cache dirs are excluded: {wt_rels:?}"
        );
    }

    #[test]
    fn scan_folder_skips_build_cache_nested_git_repos_and_caps_per_thread() {
        let d = tmp("folder-exclusions");
        for dir in ["target/debug", "node_modules/pkg", ".build/arm64", ".tmp-run", "DerivedData/Build", "App.dSYM/Contents", "cloned-repo/.git", "notes"] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
        }
        std::fs::write(d.join("target/debug/bin"), "x").unwrap();
        std::fs::write(d.join("node_modules/pkg/index.js"), "x").unwrap();
        std::fs::write(d.join(".build/arm64/out"), "x").unwrap();
        std::fs::write(d.join(".tmp-run/scratch.txt"), "x").unwrap();
        std::fs::write(d.join("DerivedData/Build/a.o"), "x").unwrap();
        std::fs::write(d.join("App.dSYM/Contents/Info.plist"), "x").unwrap();
        std::fs::write(d.join("cloned-repo/Cargo.toml"), "x").unwrap();
        std::fs::write(d.join("notes/keep.md"), "# Keep\n").unwrap();

        let files = scan_folder(&d, &mut HeadCache::new());
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(rels, ["notes/keep.md"]);

        // A folder that is itself a git checkout is never scanned as a flat work folder.
        let repo = tmp("folder-git-root");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join("README.md"), "# Repo\n").unwrap();
        assert!(scan_folder(&repo, &mut HeadCache::new()).is_empty());

        // Per-thread cap keeps the newest FILES_PER_THREAD files rather than the first walked.
        let noisy = tmp("folder-cap");
        let old_time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let new_time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
        for i in 0..(FILES_PER_THREAD + 50) {
            let p = noisy.join(format!("a{i:04}.txt"));
            let f = std::fs::File::create(&p).unwrap();
            f.set_modified(old_time).unwrap();
        }
        let newest = noisy.join("zzz-latest.md");
        std::fs::write(&newest, "# Latest report\n").unwrap();
        std::fs::File::options().write(true).open(&newest).unwrap().set_modified(new_time).unwrap();
        let capped = scan_folder(&noisy, &mut HeadCache::new());
        assert_eq!(capped.len(), FILES_PER_THREAD);
        assert_eq!(capped[0].rel, "zzz-latest.md", "folder cap must keep the newest files, not the first walked");
    }

    #[test]
    fn scan_worktree_shows_every_tracked_and_untracked_file_even_above_folder_cap() {
        let d = tmp("worktree-large-diff");
        crate::git::tests::init_repo(&d);
        std::fs::write(d.join("base.txt"), "base\n").unwrap();
        crate::git::git(&d, &["add", "-A"]).unwrap();
        crate::git::git(&d, &["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "base"]).unwrap();
        let base = crate::git::resolve_oid(&d, "HEAD").unwrap();

        let tracked_changed = FILES_PER_THREAD + 25;
        for i in 0..tracked_changed {
            std::fs::write(d.join(format!("c{i:03}.rs")), format!("pub const N: usize = {i};\n")).unwrap();
        }
        crate::git::git(&d, &["add", "-A"]).unwrap();
        crate::git::git(&d, &["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "large refactor"]).unwrap();

        let untracked_new = FILES_PER_THREAD + 15;
        for i in 0..untracked_new {
            std::fs::write(d.join(format!("u{i:03}.rs")), format!("pub const U: usize = {i};\n")).unwrap();
        }

        let files = scan_worktree(&d, &base, &mut HeadCache::new());
        assert_eq!(
            files.len(),
            tracked_changed + untracked_new,
            "code threads must list every tracked changed and untracked non-ignored file without silent truncation"
        );
    }

    #[test]
    fn scan_worktree_excludes_build_and_hidden_temp_dirs_even_if_ungitignored() {
        let d = tmp("worktree-exclusions");
        crate::git::tests::init_repo(&d);
        std::fs::write(d.join("base.txt"), "base\n").unwrap();
        crate::git::git(&d, &["add", "-A"]).unwrap();
        crate::git::git(&d, &["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "base"]).unwrap();
        let base = crate::git::resolve_oid(&d, "HEAD").unwrap();

        for dir in ["target/debug", "node_modules/a", ".build/x", ".scratch", ".tmp-cache", ".github/workflows"] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
        }
        std::fs::write(d.join("target/debug/out"), "x").unwrap();
        std::fs::write(d.join("node_modules/a/b.js"), "x").unwrap();
        std::fs::write(d.join(".build/x/o"), "x").unwrap();
        std::fs::write(d.join(".scratch/shot.png"), "x").unwrap();
        std::fs::write(d.join(".tmp-cache/a.log"), "x").unwrap();
        std::fs::write(d.join(".github/workflows/ci.yml"), "name: CI\n").unwrap();
        std::fs::write(d.join("src.rs"), "fn main() {}\n").unwrap();

        let files = scan_worktree(&d, &base, &mut HeadCache::new());
        let mut rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        rels.sort();
        assert_eq!(rels, [".github/workflows/ci.yml", "src.rs"]);
    }

    #[test]
    fn scan_folder_bounds_entries_depth_and_prefers_newest_dirs() {
        let old_time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let new_time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);

        // Depth cap: files at <= max_depth are included; deeper directories are not entered.
        let deep = tmp("folder-depth-cap");
        std::fs::create_dir_all(deep.join("d1/d2/d3/d4")).unwrap();
        std::fs::write(deep.join("d1/d2/ok.md"), "# Shallow enough\n").unwrap();
        std::fs::write(deep.join("d1/d2/d3/too-deep.md"), "# Too deep\n").unwrap();
        let depth_files = scan_folder_with_limits(&deep, &mut HeadCache::new(), FOLDER_MAX_ENTRIES, 2);
        let depth_rels: Vec<&str> = depth_files.iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(depth_rels, ["d1/d2/ok.md"]);

        // Entry cap + newest-directory-first BFS: a huge old alphabetically-first folder cannot
        // starve a smaller recently-modified sibling folder or run past max_entries.
        let bounded = tmp("folder-entry-cap");
        let old_dir = bounded.join("aaa_archive");
        let new_dir = bounded.join("zzz_recent");
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::create_dir_all(&new_dir).unwrap();
        for i in 0..60 {
            let p = old_dir.join(format!("old_{i:03}.txt"));
            let f = std::fs::File::create(&p).unwrap();
            f.set_modified(old_time).unwrap();
        }
        for i in 0..3 {
            let p = new_dir.join(format!("fresh_{i}.md"));
            std::fs::write(&p, format!("# Fresh {i}\n")).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(new_time).unwrap();
        }
        // Set directory mtimes explicitly so zzz_recent is strictly newer than aaa_archive.
        std::fs::File::open(&old_dir).unwrap().set_modified(old_time).unwrap();
        std::fs::File::open(&new_dir).unwrap().set_modified(new_time).unwrap();

        let files = scan_folder_with_limits(&bounded, &mut HeadCache::new(), 25, FOLDER_MAX_DEPTH);
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert!(files.len() <= 25, "walk must stop at max_entries, got {}", files.len());
        assert_eq!(&rels[..3], ["zzz_recent/fresh_0.md", "zzz_recent/fresh_1.md", "zzz_recent/fresh_2.md"]);

        // Cross-directory walk above 2,000 old files still finds newest files within FOLDER_MAX_ENTRIES.
        let large = tmp("folder-large-newest");
        let bulk = large.join("aaa_bulk");
        let latest_dir = large.join("zzz_latest");
        std::fs::create_dir_all(&bulk).unwrap();
        std::fs::create_dir_all(&latest_dir).unwrap();
        for i in 0..2_100 {
            let p = bulk.join(format!("item_{i:04}.txt"));
            let f = std::fs::File::create(&p).unwrap();
            f.set_modified(old_time).unwrap();
        }
        let newest = latest_dir.join("report.md");
        std::fs::write(&newest, "# Latest report\n").unwrap();
        std::fs::File::options().write(true).open(&newest).unwrap().set_modified(new_time).unwrap();
        let large_files = scan_folder(&large, &mut HeadCache::new());
        assert_eq!(large_files.len(), FILES_PER_THREAD);
        assert_eq!(large_files[0].rel, "zzz_latest/report.md");
    }
}
