//! The skills a worker can load with a `/skill-name` message, for the composers' slash picker
//! and the coordinator's `<skill>` context.
//!
//! Three sources pi loads (its folder follows `PI_CODING_AGENT_DIR`), each read from the
//! `SKILL.md` frontmatter (`name`, `description`): `~/.agents/skills`, `~/.pi/agent/skills`, and
//! packages in `~/.pi/agent/settings.json`. One name from several sources is one entry.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    /// What follows the slash: `rex`, or `devtools:prep-pr` for a plugin skill.
    pub name: String,
    /// The frontmatter's one-line description (folded to one line).
    pub description: String,
    /// The providers whose workers load it: `"pi"`.
    pub providers: Vec<&'static str>,
}

impl Skill {
    pub fn loads_on(&self, provider: &str) -> bool {
        self.providers.contains(&provider)
    }
}

/// A folder of skills (one subfolder per skill, or a single skill folder with `SKILL.md`) and
/// the provider that reads it. `plugin` is the name prefix for a plugin's skills.
#[derive(Clone, Debug)]
pub(crate) struct Root {
    pub(crate) dir: PathBuf,
    provider: &'static str,
    plugin: Option<String>,
    exclude: Vec<String>,
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
}

/// Where pi keeps its files. `under` is the default layout below a home folder (deterministic,
/// for tests); `from_env` follows `PI_CODING_AGENT_DIR` like pi does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PiDirs {
    pub home: PathBuf,
    /// The agent folder: `PI_CODING_AGENT_DIR`, else `~/.pi/agent`.
    pub pi: PathBuf,
}

impl PiDirs {
    pub fn under(home: &Path) -> PiDirs {
        PiDirs { home: home.to_owned(), pi: home.join(".pi/agent") }
    }
    pub fn from_env() -> PiDirs {
        let home = home();
        let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        PiDirs { pi: env("PI_CODING_AGENT_DIR").unwrap_or_else(|| home.join(".pi/agent")), home }
    }
}

type Dirs = PiDirs;

/// Every skill folder, in precedence order (the first description wins).
fn roots(d: &Dirs) -> Vec<Root> { roots_at(&d.home.join(".agents/skills"), &d.pi, &d.home) }

fn roots_with_repos(d: &Dirs, repos: &[PathBuf]) -> Vec<Root> {
    let mut out: Vec<Root> = repos.iter().flat_map(|r| {
        std::iter::once(Root { dir: r.join(".claude/skills"), provider: "pi", plugin: None, exclude: Vec::new() })
            .chain(roots_at(&r.join(".agents/skills"), &r.join(".pi"), &d.home))
    }).collect();
    out.extend(roots(d));
    out
}

/// The skill folders of one scope: an `.agents/skills` folder, a pi folder (`<pi>/skills` and
/// the packages of `<pi>/settings.json`, whose relative paths resolve from `pi`), and the home
/// folder `~/` expands to. A repository's scope is `roots_at(repo/.agents/skills, repo/.pi, home)`.
pub(crate) fn roots_at(agents: &Path, pi: &Path, home: &Path) -> Vec<Root> {
    let mut out = vec![
        Root { dir: agents.to_owned(), provider: "pi", plugin: None, exclude: Vec::new() },
        Root { dir: pi.join("skills"), provider: "pi", plugin: None, exclude: Vec::new() },
    ];
    out.extend(pi_package_roots(pi, home));
    out
}

/// Resolve a `git:<spec>` package string to pi's local clone under `<pi>/git/<host>/<path>`.
fn pi_git_dir(pi_dir: &Path, spec: &str) -> Option<PathBuf> {
    let s = spec.trim().trim_end_matches('/');
    let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).or_else(|| s.strip_prefix("ssh://")).unwrap_or(s);
    let has_scheme = rest.len() != s.len();
    let (host, path) = match rest.find('/') {
        Some(slash) if !has_scheme => match rest[..slash].split_once(':') {
            Some((h, _)) => (h, &rest[h.len() + 1..]),
            None => (&rest[..slash], &rest[slash + 1..]),
        },
        Some(slash) => (&rest[..slash], &rest[slash + 1..]),
        None => rest.split_once(':')?,
    };
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = host.split(':').next().unwrap_or(host);
    let path = path.split('@').next().unwrap_or(path).trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!host.is_empty() && !path.is_empty()).then(|| pi_dir.join("git").join(host).join(path))
}

/// Resolve one entry of a `settings.json` `packages` array to its directory on disk. `pi` is the
/// folder that holds that `settings.json` (relative paths, `npm/` and `git/` live under it).
pub(crate) fn package_dir(pi: &Path, home: &Path, source: &str) -> Option<PathBuf> {
    let src = source.trim();
    if let Some(rest) = src.strip_prefix("npm:") {
        let pkg = if let Some(slash) = rest.strip_prefix('@').and_then(|_| rest.find('/')) {
            rest[slash..].find('@').map_or(rest, |i| &rest[..slash + i])
        } else {
            rest.split('@').next().unwrap_or(rest)
        };
        return (!pkg.is_empty()).then(|| pi.join("npm/node_modules").join(pkg));
    }
    if let Some(rest) = src.strip_prefix("git:") {
        return pi_git_dir(pi, rest);
    }
    if src.starts_with("https://") || src.starts_with("http://") || src.starts_with("ssh://") {
        return pi_git_dir(pi, src);
    }
    if let Some(tail) = src.strip_prefix("~/") {
        return Some(home.join(tail));
    }
    if src.is_empty() {
        return None;
    }
    let p = Path::new(src);
    Some(if p.is_absolute() { p.to_path_buf() } else { pi.join(p) })
}

/// Expand a manifest path or single-level glob (`./skills`, `./skills/atlas`, `*/skills`).
pub(crate) fn expand_pattern(pkg_dir: &Path, pat: &str) -> Vec<PathBuf> {
    let p = pat.trim().trim_start_matches("./").trim_end_matches('/');
    if p.is_empty() || p == "." {
        return vec![pkg_dir.to_path_buf()];
    }
    if let Some((pre, post)) = p.split_once('*') {
        let base = if pre.is_empty() { pkg_dir.to_path_buf() } else { pkg_dir.join(pre.trim_end_matches('/')) };
        let tail = post.trim_start_matches('/');
        let Ok(rd) = std::fs::read_dir(&base) else { return Vec::new() };
        let mut dirs: Vec<PathBuf> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name();
                if name.to_string_lossy().starts_with('.') {
                    return None;
                }
                let sub = e.path();
                if !sub.is_dir() {
                    return None;
                }
                let cand = if tail.is_empty() { sub } else { sub.join(tail) };
                cand.is_dir().then_some(cand)
            })
            .collect();
        dirs.sort();
        return dirs;
    }
    vec![pkg_dir.join(p)]
}

/// Read a JSON file, `None` when it is missing or not JSON.
pub(crate) fn read_json(p: &Path) -> Option<serde_json::Value> {
    std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
}

/// One entry of a `packages` array: its resolved directory and skills resource filter
/// (`None` when the key is absent: load all the package allows; `Some([])`: load none).
#[derive(Clone, Debug)]
struct PackageEntry {
    dir: Option<PathBuf>,
    skills: Option<Vec<String>>,
}

/// The `packages` of `<pi>/settings.json`, in order. Entries that are neither a string nor an
/// object with a `source` are left out.
fn package_entries(pi: &Path, home: &Path) -> Vec<PackageEntry> {
    let Some(settings) = read_json(&pi.join("settings.json")) else { return Vec::new() };
    let list = |o: &serde_json::Map<String, serde_json::Value>, k: &str| o.get(k).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect::<Vec<_>>());
    let mut out = Vec::new();
    for entry in settings.get("packages").and_then(|v| v.as_array()).into_iter().flatten() {
        let (source, skills) = match entry {
            serde_json::Value::String(s) => (s.clone(), None),
            serde_json::Value::Object(o) => {
                let Some(s) = o.get("source").and_then(|v| v.as_str()) else { continue };
                (s.to_owned(), list(o, "skills"))
            }
            serde_json::Value::Null
            | serde_json::Value::Bool(_)
            | serde_json::Value::Number(_)
            | serde_json::Value::Array(_) => continue,
        };
        let dir = package_dir(pi, home, &source);
        out.push(PackageEntry { dir, skills });
    }
    out
}

/// Split a filter list into (include patterns, excluded names): `!**/x` and `-x` exclude `x`,
/// `+x` is an exact include of an allowed path (already loaded), a plain entry is a pattern.
fn split_filters(items: &[String], patterns: &mut Vec<String>, exclude: &mut Vec<String>) {
    for f in items {
        if let Some(ex) = f.strip_prefix('!').or_else(|| f.strip_prefix('-')) {
            let name = ex.trim_start_matches("**/").trim_start_matches("./").trim_end_matches('/');
            let name = name.rsplit('/').next().unwrap_or(name);
            if !name.is_empty() {
                exclude.push(name.to_owned());
            }
        } else if !f.starts_with('+') {
            patterns.push(f.to_owned());
        }
    }
}

/// The skill folders declared by packages in `<pi>/settings.json`.
fn pi_package_roots(pi: &Path, home: &Path) -> Vec<Root> {
    let mut out = Vec::new();
    for e in package_entries(pi, home) {
        let Some(pkg_dir) = e.dir.clone() else { continue };
        if !pkg_dir.is_dir() {
            continue;
        }
        // `"skills": []` loads none of the package's skills.
        if e.skills.as_ref().is_some_and(|f| f.is_empty()) {
            continue;
        }
        let mut exclude: Vec<String> = Vec::new();
        let mut patterns: Vec<String> = Vec::new();
        split_filters(e.skills.as_deref().unwrap_or_default(), &mut patterns, &mut exclude);
        if patterns.is_empty() {
            match read_json(&pkg_dir.join("package.json")) {
                Some(manifest) => {
                    if let Some(pi) = manifest.get("pi") {
                        let items: Vec<String> = pi.get("skills").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                        split_filters(&items, &mut patterns, &mut exclude);
                    } else if pkg_dir.join("skills").is_dir() {
                        patterns.push("skills".into());
                    }
                }
                None if pkg_dir.join("skills").is_dir() => patterns.push("skills".into()),
                None => {}
            }
        }
        for pat in patterns {
            for dir in expand_pattern(&pkg_dir, &pat) {
                out.push(Root { dir, provider: "pi", plugin: None, exclude: exclude.clone() });
            }
        }
    }
    out
}

/// The `SKILL.md` files of one root: `(folder name, path)`, sorted.
pub(crate) fn skill_files(root: &Root) -> Vec<(String, PathBuf)> {
    let excluded = |name: &str| root.exclude.iter().any(|ex| ex == name);
    let direct = root.dir.join("SKILL.md");
    if direct.is_file() {
        let Some(name) = root.dir.file_name().map(|n| n.to_string_lossy().into_owned()) else { return Vec::new() };
        return if !name.starts_with('.') && !excluded(&name) { vec![(name, direct)] } else { Vec::new() };
    }
    let Ok(rd) = std::fs::read_dir(&root.dir) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let file = e.path().join("SKILL.md");
            (!name.starts_with('.') && !excluded(&name) && file.is_file()).then_some((name, file))
        })
        .collect();
    out.sort();
    out
}

fn parse_yaml_double_quoted(v: &str, rest: &str) -> String {
    let mut out = String::with_capacity(rest.len());
    let mut chars = rest.chars();
    let mut closed = false;
    while let Some(c) = chars.next() {
        if c == '"' {
            let rem = chars.as_str();
            let tail = rem.trim_start();
            closed = tail.is_empty() || (tail.len() < rem.len() && tail.starts_with('#'));
            break;
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(e @ ('"' | '\\' | '/')) => out.push(e),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    if closed { out } else { v.to_owned() }
}

fn parse_yaml_single_quoted(v: &str, rest: &str) -> String {
    let mut out = String::with_capacity(rest.len());
    let mut chars = rest.chars().peekable();
    let mut closed = false;
    while let Some(c) = chars.next() {
        if c == '\'' {
            if chars.peek() == Some(&'\'') {
                chars.next();
                out.push('\'');
                continue;
            }
            let rem: String = chars.collect();
            let tail = rem.trim_start();
            closed = tail.is_empty() || (tail.len() < rem.len() && tail.starts_with('#'));
            break;
        }
        out.push(c);
    }
    if closed { out } else { v.to_owned() }
}

/// `name` and `description` from a `SKILL.md`'s YAML frontmatter. Handles plain, quoted and
/// folded (`>` / `|`) values; anything else is left out. A block with no closing `---` is not
/// frontmatter.
pub fn frontmatter(text: &str) -> (Option<String>, Option<String>) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let mut body: Vec<&str> = Vec::new();
    let mut closed = false;
    for l in lines {
        if l.trim() == "---" {
            closed = true;
            break;
        }
        body.push(l);
    }
    if !closed {
        return (None, None);
    }
    let value = |key: &str| -> Option<String> {
        let i = body.iter().position(|l| l.strip_prefix(key).is_some_and(|r| r.starts_with(':')))?;
        let v = body[i][key.len() + 1..].trim();
        let v = if v.is_empty() || v.starts_with('>') || v.starts_with('|') {
            body[i + 1..].iter().take_while(|l| l.starts_with(' ') || l.starts_with('\t') || l.trim().is_empty()).map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ")
        } else if let Some(rest) = v.strip_prefix('"') {
            parse_yaml_double_quoted(v, rest)
        } else if let Some(rest) = v.strip_prefix('\'') {
            parse_yaml_single_quoted(v, rest)
        } else {
            v.to_owned()
        };
        (!v.is_empty()).then_some(v)
    };
    (value("name"), value("description"))
}

/// Whether `n` can follow a slash and be read back by `invocation`: no `/`, no spaces, and
/// only letters, digits and `- _ : .`. Skill names are Rune element keys (`slash-item:<name>`),
/// which are flat.
pub fn valid_name(n: &str) -> bool {
    !n.is_empty() && !n.contains('/') && n.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
}

/// Read every skill under `home` (the default layout below it). One name is one entry; a skill
/// folder linked into several roots (same real path) is one entry too, under its short name,
/// since workers resolve a unique plugin skill by its short name.
pub fn scan(home: &Path) -> Vec<Skill> {
    scan_roots(&roots(&Dirs::under(home)))
}

/// A skill's name (what follows the slash) and description, or `None` when its file cannot be
/// read or no usable name exists.
fn read_skill(root: &Root, folder: String, file: &Path) -> Option<(String, Option<String>)> {
    let text = std::fs::read_to_string(file).ok()?;
    let (name, description) = frontmatter(&text);
    // A frontmatter name that could not be typed after a slash falls back to the folder.
    let short = name.filter(|n| valid_name(n)).or_else(|| valid_name(&folder).then_some(folder))?;
    let name = match &root.plugin {
        Some(p) => format!("{p}:{short}"),
        None => short,
    };
    valid_name(&name).then_some((name, description))
}

fn scan_roots(roots: &[Root]) -> Vec<Skill> {
    let mut by_name: BTreeMap<String, (Skill, Vec<PathBuf>)> = BTreeMap::new();
    for root in roots {
        for (folder, file) in skill_files(root) {
            let Some((name, description)) = read_skill(root, folder, &file) else { continue };
            let real = std::fs::canonicalize(&file).unwrap_or(file);
            let e = by_name.entry(name.clone()).or_insert_with(|| (Skill { name, description: String::new(), providers: Vec::new() }, Vec::new()));
            if e.0.description.is_empty() {
                e.0.description = description.unwrap_or_default();
            }
            if !e.0.providers.contains(&root.provider) {
                e.0.providers.push(root.provider);
            }
            e.1.push(real);
        }
    }
    // A plugin skill also linked in as a plain skill of the same short name: fold the plugin
    // entry into the plain one.
    let plugin_names: Vec<String> = by_name.keys().filter(|n| n.contains(':')).cloned().collect();
    for pn in plugin_names {
        let short = pn.split_once(':').map(|(_, s)| s.to_owned()).unwrap_or_default();
        let same = by_name.get(&short).zip(by_name.get(&pn)).is_some_and(|(a, b)| a.1.iter().any(|p| b.1.contains(p)));
        if same && let Some((plug, _)) = by_name.remove(&pn) && let Some((plain, _)) = by_name.get_mut(&short) {
            for p in plug.providers {
                if !plain.providers.contains(&p) {
                    plain.providers.push(p);
                }
            }
            if plain.description.is_empty() {
                plain.description = plug.description;
            }
        }
    }
    let mut out: Vec<Skill> = by_name.into_values().map(|(mut s, _)| {
        s.providers.sort();
        s
    }).collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// A cheap fingerprint of every root and `SKILL.md` (path and modified time): it changes when a
/// skill is added, removed, linked or edited, or a plugin is installed or switched off.
fn signature_of(d: &Dirs, roots: &[Root]) -> u64 {
    let mut h = DefaultHasher::new();
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    mtime(&d.pi.join("settings.json")).hash(&mut h);
    for root in roots {
        root.dir.hash(&mut h);
        mtime(&root.dir).hash(&mut h);
        for (_, file) in skill_files(root) {
            file.hash(&mut h);
            mtime(&file).hash(&mut h);
        }
    }
    h.finish()
}

/// `signature_of` for the default layout below `home`.
pub fn signature(home: &Path) -> u64 {
    let d = Dirs::under(home);
    signature_of(&d, &roots(&d))
}

/// The skill list, kept until the folders change.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    sig: Option<u64>,
    /// Set by `pinned`: the list never re-reads the folders.
    fixed: bool,
    pub skills: Vec<Skill>,
}

impl Catalog {
    /// A list that stays as given (for tests and previews that must not read the user's folders).
    pub fn pinned(skills: Vec<Skill>) -> Catalog {
        Catalog { sig: None, fixed: true, skills }
    }
    fn refresh_dirs_with_repos(&mut self, d: &Dirs, repos: &[PathBuf]) -> bool {
        if self.fixed { return false; }
        let roots = roots_with_repos(d, repos);
        let sig = signature_of(d, &roots);
        if self.sig == Some(sig) { return false; }
        self.skills = scan_roots(&roots);
        self.sig = Some(sig);
        true
    }
    fn refresh_dirs(&mut self, d: &Dirs) -> bool { self.refresh_dirs_with_repos(d, &[]) }
    pub fn refresh_in(&mut self, home: &Path) -> bool { self.refresh_dirs(&Dirs::under(home)) }
    pub fn refresh_in_with_repos(&mut self, home: &Path, repos: &[PathBuf]) -> bool { self.refresh_dirs_with_repos(&Dirs::under(home), repos) }
    pub fn refresh(&mut self) -> bool { self.refresh_dirs(&Dirs::from_env()) }
    pub fn refresh_for_repos(&mut self, repos: &[PathBuf]) -> bool { self.refresh_dirs_with_repos(&Dirs::from_env(), repos) }
    pub fn get(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|s| s.name == name).or_else(|| {
            // A plugin skill by its short name, when only one plugin has it.
            let mut it = self.skills.iter().filter(|s| s.name.split_once(':').is_some_and(|(_, short)| short == name));
            let first = it.next();
            if it.next().is_some() { None } else { first }
        })
    }
}

/// The process-wide catalog the coordinator prompt reads (refreshed on each use).
pub fn lookup(name: &str) -> Option<Skill> { lookup_in(name, &[]) }

pub fn lookup_in(name: &str, repos: &[PathBuf]) -> Option<Skill> {
    static CATALOG: Mutex<Option<Catalog>> = Mutex::new(None);
    let mut c = CATALOG.lock().unwrap_or_else(|e| e.into_inner());
    let c = c.get_or_insert_with(Catalog::default);
    c.refresh_for_repos(repos);
    c.get(name).cloned()
}

/// A message that invokes a skill: `/name rest` gives `(name, rest)`. `None` when the message
/// does not start with a slash and a name (`/` alone, `/ x`, `//x`, or a path like `/Users/x`
/// that has a second slash).
pub fn invocation(text: &str) -> Option<(&str, &str)> {
    let rest = text.trim_start().strip_prefix('/')?;
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let name = &rest[..end];
    valid_name(name).then(|| (name, rest[end..].trim()))
}

/// A character a skill name can hold (see [`valid_name`]).
fn name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')
}

/// A slash that can start a skill name: `/`, or the full-width `／` an IME types.
fn is_slash(c: char) -> bool {
    matches!(c, '/' | '／')
}

/// The slash picker's query at byte `caret`: the slash's byte and the name typed after it up to
/// the caret (possibly empty). The slash must start the text or follow white space (a new line
/// too), so `foo/bar` and `https://x` do not count, and its word must hold no second slash, so a
/// path (`/Users/x/shot.png`, a pasted file, `//comment`) does not either. `None` once the caret
/// leaves the word (a space completes the name).
pub fn picker_at(text: &str, caret: usize) -> Option<(usize, &str)> {
    let mut end = caret.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let before = &text[..end];
    let start = before.char_indices().rev().take_while(|&(_, c)| name_char(c)).last().map_or(end, |(i, _)| i);
    let (slash, c) = before[..start].char_indices().next_back()?;
    if !is_slash(c) || !before[..slash].chars().next_back().is_none_or(char::is_whitespace) {
        return None;
    }
    let word_end = text[end..].find(char::is_whitespace).map_or(text.len(), |i| end + i);
    if text[end..word_end].contains(is_slash) || before[start..].chars().count() > 64 {
        return None;
    }
    Some((slash, &before[start..]))
}

/// Every skill a message names: `/name` at the start or after white space, as a whole word
/// (trailing punctuation such as `.` or `,` is not part of it), and not a path (no second slash
/// in the word). Each is the slash's byte and the name, in order.
pub fn named(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut prev: Option<char> = None;
    for (i, c) in text.char_indices() {
        let lead_ok = prev.is_none_or(char::is_whitespace);
        prev = Some(c);
        if !is_slash(c) || !lead_ok {
            continue;
        }
        let from = i + c.len_utf8();
        let word_end = text[from..].find(char::is_whitespace).map_or(text.len(), |o| from + o);
        let word = &text[from..word_end];
        if word.contains(is_slash) {
            continue;
        }
        let name = word.trim_end_matches(|c: char| !c.is_alphanumeric());
        if valid_name(name) {
            out.push((i, name));
        }
    }
    out
}

/// Score one query word against one text, or `None` when its characters do not all appear in
/// order. Higher is better.
pub fn score_word(word: &str, text: &str) -> Option<i32> {
    let hay: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let needle: Vec<char> = word.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Some(0);
    }
    let mut best: Option<i32> = None;
    for start in 0..hay.len() {
        if hay[start] != needle[0] {
            continue;
        }
        let mut score = 0;
        let mut j = 0;
        let mut prev: Option<usize> = None;
        for (i, &c) in hay.iter().enumerate().skip(start) {
            if j < needle.len() && c == needle[j] {
                score += 1;
                if prev.is_some_and(|p| p + 1 == i) {
                    score += 4;
                }
                if i == 0 || !hay[i - 1].is_alphanumeric() {
                    score += 6;
                }
                prev = Some(i);
                j += 1;
            }
        }
        if j == needle.len() && prev.is_some_and(|p| p - start < 3 * needle.len() + 3) {
            score -= (start as i32 / 8).min(10);
            best = Some(best.map_or(score, |b: i32| b.max(score)));
        }
    }
    best
}

/// Rank skills for a picker query: indexes, best first. A name that starts with the query wins,
/// then a name that contains it, then (from three letters) an in-order match on the short name,
/// then a description word that starts with it. An empty query keeps every skill in name order.
pub fn rank(query: &str, skills: &[Skill]) -> Vec<usize> {
    let q = query.to_lowercase();
    let mut hits: Vec<(i32, usize)> = skills
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let name = s.name.to_lowercase();
            let short = name.split_once(':').map_or(name.as_str(), |(_, s)| s);
            let score = if q.is_empty() {
                0
            } else if name.starts_with(&q) || short.starts_with(&q) {
                3000 - name.len() as i32
            } else if name.contains(&q) {
                2000 - name.len() as i32
            } else if q.len() < 3 {
                return None;
            } else if let Some(sc) = score_word(&q, short) {
                1000 + sc
            } else {
                // A whole word of the description, not scattered letters.
                s.description.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q)).then_some(0)?
            };
            Some((score, i))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, folder: &str, body: &str) {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join("SKILL.md"), body).unwrap();
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("loom-skills-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn frontmatter_reads_plain_quoted_and_folded_values() {
        assert_eq!(frontmatter("---\nname: rex\ndescription: Use rex.\n---\nbody"), (Some("rex".into()), Some("Use rex.".into())));
        assert_eq!(frontmatter("---\nname: \"a-b\"\ndescription: 'Quoted: yes'\n---"), (Some("a-b".into()), Some("Quoted: yes".into())));
        assert_eq!(frontmatter("---\nname: x\ndescription: >\n  Two\n  lines.\nother: 1\n---"), (Some("x".into()), Some("Two lines.".into())));
        assert_eq!(frontmatter("# no frontmatter\nname: x"), (None, None));
        assert_eq!(frontmatter("---\nnames: x\n---").0, None, "a longer key is not `name`");
    }

    #[test]
    fn scan_merges_the_pi_sources() {
        let h = tmp("scan");
        write(&h.join(".agents/skills"), "rex", "---\nname: rex\ndescription: Rex CLI.\n---");
        write(&h.join(".pi/agent/skills"), "rex", "---\nname: rex\ndescription: Other copy.\n---");
        write(&h.join(".agents/skills"), "only-pi", "---\ndescription: Pi only.\n---");
        write(&h.join(".claude/skills"), "claude-only", "---\nname: claude-only\n---");
        let s = scan(&h);
        let names: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["only-pi", "rex"], "claude's folders are not read: {s:?}");
        let rex = s.iter().find(|s| s.name == "rex").unwrap();
        assert_eq!((rex.description.as_str(), rex.providers.clone()), ("Rex CLI.", vec!["pi"]), "first source's description wins");

        // The catalog re-reads only when the folders change.
        let mut c = Catalog::default();
        assert!(c.refresh_in(&h));
        assert!(!c.refresh_in(&h), "unchanged folders are not re-read");
        write(&h.join(".agents/skills"), "new-one", "---\nname: new-one\ndescription: New.\n---");
        assert!(c.refresh_in(&h), "a new skill changes the signature");
        assert!(c.get("new-one").is_some());
        let _ = std::fs::remove_dir_all(&h);
    }


    #[test]
    fn frontmatter_needs_a_closing_line() {
        assert_eq!(frontmatter("---\nname: x\ndescription: y\nbody text with no end"), (None, None));
        assert_eq!(frontmatter("---\nname: x\n---\n"), (Some("x".into()), None));
        assert_eq!(frontmatter("---\nname: x\ndescription: \"Hello \\\"world\\\"\" # comment\n---").1.as_deref(), Some("Hello \"world\""));
        assert_eq!(frontmatter("---\nname: x\ndescription: 'It''s fine' # comment\n---").1.as_deref(), Some("It's fine"));
        assert_eq!(frontmatter("---\nname: x\ndescription: \"Keep # inside\"\n---").1.as_deref(), Some("Keep # inside"));
    }

    #[test]
    fn a_bad_frontmatter_name_falls_back_to_the_folder() {
        let h = tmp("badname");
        let s = h.join(".agents/skills");
        write(&s, "good-folder", "---\nname: a/b\ndescription: Slash in name.\n---");
        write(&s, "spacey", "---\nname: two words\ndescription: Space.\n---");
        write(&s, "bad folder", "---\nname: also bad/\n---");
        write(&s, "unclosed", "---\nname: nope\ndescription: never closed");
        let names: Vec<String> = scan(&h).into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["good-folder", "spacey", "unclosed"], "{names:?}");
        for n in &names {
            assert!(valid_name(n) && !n.contains('/'), "{n}");
        }
        let _ = std::fs::remove_dir_all(&h);
    }


    #[test]
    fn an_empty_description_is_filled_from_a_later_root() {
        let h = tmp("desc");
        write(&h.join(".agents/skills"), "rex", "---\nname: rex\n---");
        write(&h.join(".pi/agent/skills"), "rex", "---\nname: rex\ndescription: From pi.\n---");
        let s = scan(&h);
        assert_eq!((s[0].description.as_str(), s[0].providers.clone()), ("From pi.", vec!["pi"]));
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn config_dirs_can_live_outside_the_home_folder() {
        let h = tmp("dirs");
        let d = Dirs { home: h.join("home"), pi: h.join("pi-agent") };
        write(&d.home.join(".agents/skills"), "c", "---\nname: c\n---");
        write(&d.pi.join("skills"), "p", "---\nname: p\n---");
        write(&d.home.join(".pi/agent/skills"), "ignored", "---\nname: ignored\n---");
        let mut c = Catalog::default();
        assert!(c.refresh_dirs(&d));
        assert!(!c.refresh_dirs(&d));
        let names: Vec<&str> = c.skills.iter().filter(|s| s.loads_on("pi")).map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["c", "p"], "{names:?}");
        let mut pinned = Catalog::pinned(vec![Skill { name: "only".into(), description: String::new(), providers: vec!["pi"] }]);
        assert!(!pinned.refresh_dirs(&d) && pinned.skills.len() == 1, "a pinned list is never re-read");
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn invocation_and_picker_query_read_the_leading_slash_word() {
        assert_eq!(invocation("/rex open a tab"), Some(("rex", "open a tab")));
        assert_eq!(invocation("/devtools:prep-pr"), Some(("devtools:prep-pr", "")));
        assert_eq!(invocation("  /rex\nmore"), Some(("rex", "more")));
        for no in ["rex", "/", "/ rex", "//rex", "/Users/derek/x", "a /rex"] {
            assert_eq!(invocation(no), None, "{no}");
        }
        fn at(t: &str) -> Option<(usize, &str)> {
            picker_at(t, t.len())
        }
        assert_eq!(at("/"), Some((0, "")));
        assert_eq!(at("/pre"), Some((0, "pre")));
        assert_eq!(at("/devtools:pr"), Some((0, "devtools:pr")), "a plugin name");
        assert_eq!(at("/prep-pr "), None, "a space completes the name");
        assert_eq!(at("/var/folders/ab/loom-paste/Pasted image 1.png"), None, "a pasted path");
        assert_eq!(at("/Users/derek"), None);
        assert_eq!(at("//comment"), None);
        assert_eq!(at("see https://x"), None);
        assert_eq!(at("foo/bar"), None, "mid-word");
        assert_eq!(at("x /été"), Some((2, "été")), "a name may hold any letter");
    }

    #[test]
    fn the_picker_opens_after_white_space_anywhere_and_reads_up_to_the_caret() {
        fn at(t: &str) -> Option<(usize, &str)> {
            picker_at(t, t.len())
        }
        assert_eq!(at("hi /x"), Some((3, "x")));
        assert_eq!(at("line one\n/re"), Some((9, "re")), "after a new line");
        assert_eq!(at("a\t/"), Some((2, "")));
        assert_eq!(at("hi ／re"), Some((3, "re")), "a full-width slash");
        // The caret decides: in the middle of the word, the query is what comes before it.
        assert_eq!(picker_at("use /rex now", 6), Some((4, "r")));
        assert_eq!(picker_at("use /rex now", 4), None, "before the slash");
        assert_eq!(picker_at("use /rex now", 12), None, "the caret left the word");
        // A path is a path even while the caret sits in its first part.
        assert_eq!(picker_at("see /Users/x/shot.png", 7), None);
        assert_eq!(picker_at("//x", 1), None);
        assert_eq!(at("x /a/b"), None);
        assert_eq!(at(&format!("/{}", "a".repeat(65))), None, "too long to be a name");
        assert_eq!(picker_at("é /", 1), None, "not a char boundary: clamped, then no slash");
    }

    #[test]
    fn named_finds_every_skill_word_and_skips_paths_and_mid_word_slashes() {
        fn names(t: &str) -> Vec<&str> {
            named(t).into_iter().map(|(_, n)| n).collect()
        }
        assert_eq!(names("/rex open a tab"), ["rex"]);
        assert_eq!(names("Review the change, then /prep-pr for it."), ["prep-pr"]);
        assert_eq!(names("run /rex, then /devtools:prep-pr."), ["rex", "devtools:prep-pr"], "trailing punctuation is not the name");
        assert_eq!(names("first\n/rex"), ["rex"]);
        assert!(names("see /Users/x/shot.png and foo/bar and https://x.y and //c and / alone").is_empty());
        assert_eq!(named("a /b"), [(2, "b")]);
        assert_eq!(invocation("/Users/you/Desktop/shot.png what is this?"), None);
        assert_eq!(invocation("/var/folders/x/Pasted image 123.png"), None);
    }

    #[test]
    fn rank_puts_prefix_then_substring_then_fuzzy_first() {
        let sk = |n: &str, d: &str| Skill { name: n.into(), description: d.into(), providers: vec!["pi"] };
        let all = [sk("devtools:prep-pr", "Prepare a PR."), sk("rex", "Rex terminal."), sk("prompt-review", "x"), sk("swift:swift-testing", "Tests."), sk("pr", "y")];
        let names = |q: &str| rank(q, &all).into_iter().map(|i| all[i].name.as_str()).collect::<Vec<_>>();
        assert_eq!(names("").len(), 5);
        assert_eq!(names("pr")[..3], ["pr", "prompt-review", "devtools:prep-pr"], "prefix matches (short names too), shortest first");
        assert_eq!(names("rex"), ["rex"]);
        assert!(names("swt").contains(&"swift:swift-testing"), "in-order letters match");
        assert_eq!(names("terminal"), ["rex"], "description match");
        assert!(names("zzz").is_empty());
        assert!(!names("rex").contains(&"swift:swift-testing"), "no scattered letters across the plugin prefix");
        assert_eq!(names("sw"), ["swift:swift-testing"], "short queries match by prefix or substring only");
    }

    #[test]
    fn pi_packages_in_settings_load_skills_with_excludes() {
        let h = tmp("pi-pkg");
        // Local package with ./skills.
        let local_pkg = h.join("Developer/pstack");
        std::fs::create_dir_all(&local_pkg).unwrap();
        std::fs::write(local_pkg.join("package.json"), r#"{"name":"pstack","pi":{"skills":["./skills"]}}"#).unwrap();
        write(&local_pkg.join("skills"), "tdd", "---\nname: tdd\ndescription: Test first.\n---");
        // Single-skill package root (./skills/atlas).
        let atlas_pkg = h.join("Apps/atlas");
        std::fs::create_dir_all(&atlas_pkg).unwrap();
        std::fs::write(atlas_pkg.join("package.json"), r#"{"name":"atlas","pi":{"skills":["./skills/atlas"]}}"#).unwrap();
        write(&atlas_pkg.join("skills"), "atlas", "---\nname: atlas\ndescription: Atlas helper.\n---");
        // Git package with */skills glob and !**/excluded filter.
        let git_pkg = h.join(".pi/agent/git/github.com/example-org/SampleSkills");
        std::fs::create_dir_all(&git_pkg).unwrap();
        std::fs::write(git_pkg.join("package.json"), r#"{"name":"sample-skills","pi":{"skills":["*/skills"]}}"#).unwrap();
        write(&git_pkg.join("devtools/skills"), "prep-pr", "---\nname: prep-pr\ndescription: Prepare a PR.\n---");
        write(&git_pkg.join("devtools/skills"), "agent-voice", "---\nname: agent-voice\ndescription: Excluded.\n---");
        // npm package under .pi/agent/npm/node_modules/@example/pi-subagents.
        let npm_pkg = h.join(".pi/agent/npm/node_modules/@example/pi-subagents");
        std::fs::create_dir_all(&npm_pkg).unwrap();
        std::fs::write(npm_pkg.join("package.json"), r#"{"name":"@example/pi-subagents","pi":{"skills":["./skills"]}}"#).unwrap();
        write(&npm_pkg.join("skills"), "subagent", "---\nname: subagent\ndescription: Delegate.\n---");

        std::fs::create_dir_all(h.join(".pi/agent")).unwrap();
        std::fs::write(
            h.join(".pi/agent/settings.json"),
            serde_json::json!({
                "packages": [
                    "../../Developer/pstack",
                    "../../Apps/atlas",
                    "npm:@example/pi-subagents",
                    {
                        "source": "git:git@github.com:example-org/SampleSkills.git",
                        "skills": ["!**/agent-voice"]
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();

        let s = scan(&h);
        let names: Vec<&str> = s.iter().map(|sk| sk.name.as_str()).collect();
        assert_eq!(names, ["atlas", "prep-pr", "subagent", "tdd"], "{names:?}");
        assert!(s.iter().all(|sk| sk.loads_on("pi")), "{s:?}");
        assert_eq!(pi_git_dir(&h.join(".pi/agent"), "ssh://git@github.com:22/example-org/SampleSkills.git"), Some(git_pkg.clone()));
        assert_eq!(pi_git_dir(&h.join(".pi/agent"), "https://github.com:8443/example-org/SampleSkills.git"), Some(git_pkg));
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn an_empty_skills_filter_loads_none_of_a_package() {
        let h = tmp("pi-pkg-off");
        let pkg = h.join("pkgs/a");
        std::fs::create_dir_all(&pkg).unwrap();
        write(&pkg.join("skills"), "one", "---\nname: one\n---");
        write(&pkg.join("skills"), "two", "---\nname: two\n---");
        std::fs::create_dir_all(h.join(".pi/agent")).unwrap();
        let settings = |v: serde_json::Value| std::fs::write(h.join(".pi/agent/settings.json"), serde_json::json!({ "packages": [v] }).to_string()).unwrap();
        settings(serde_json::json!({ "source": "../../pkgs/a", "skills": [] }));
        assert!(scan(&h).is_empty(), "skills: [] loads none");
        settings(serde_json::json!({ "source": "../../pkgs/a", "skills": ["-skills/two"] }));
        assert_eq!(scan(&h).into_iter().map(|s| s.name).collect::<Vec<_>>(), ["one"], "-path excludes one");
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test]
    fn project_repo_claude_and_agents_skills_are_discovered_and_ranked() {
        let h = tmp("repo-skills");
        let home = h.join("home");
        let repo = h.join("repo");
        write(&home.join(".agents/skills"), "rex", "---\nname: rex\ndescription: User rex.\n---");
        write(&home.join(".claude/skills"), "user-claude-ignored", "---\nname: user-claude-ignored\n---");
        write(
            &repo.join(".claude/skills"),
            "release",
            "---\nname: release\ndescription: Cut and validate a Loom release.\n---",
        );
        write(
            &repo.join(".agents/skills"),
            "repo-agent",
            "---\nname: repo-agent\ndescription: Repo agent skill.\n---",
        );

        let mut c = Catalog::default();
        assert!(c.refresh_in_with_repos(&home, std::slice::from_ref(&repo)));
        assert!(!c.refresh_in_with_repos(&home, std::slice::from_ref(&repo)), "unchanged repo does not re-read");
        let names: Vec<&str> = c.skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["release", "repo-agent", "rex"], "{names:?}");
        assert!(c.get("release").is_some_and(|s| s.loads_on("pi")));
        let ranked = rank("rel", &c.skills);
        assert_eq!(ranked.first().map(|&i| c.skills[i].name.as_str()), Some("release"));

        // Switching to no repos drops repo-local skills and re-reads.
        assert!(c.refresh_in_with_repos(&home, &[]));
        assert!(c.get("release").is_none());
        let _ = std::fs::remove_dir_all(&h);
    }
}
