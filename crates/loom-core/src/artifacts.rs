//! Per-turn verification artifact discovery and structured test-failure extraction for Review.
//!
//! Runs off the hub and UI threads inside `ReviewWorker`. Performs strictly read-only, bounded
//! filesystem inspection (`reports/`, `library/artifacts/<tid>/`, `$LOOM_OUTBOX`,
//! `transcript.jsonl`, `checks.json`) and never follows symlinks or escapes canonical roots.

use crate::checks::{Check, Status as CheckStatus};
use crate::logstream;
use crate::model::{Delivery, Item, ToolStatus, TranscriptItem};
use crate::report::Report;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Maximum visual artifacts returned per thread review.
pub const MAX_VISUALS: usize = 48;
/// Maximum byte size accepted for any single visual artifact (20 MiB).
pub const MAX_VISUAL_BYTES: u64 = 20 * 1024 * 1024;
/// Maximum structured test failures returned per thread review.
pub const MAX_FAILURES: usize = 32;
/// Maximum character length of a failure excerpt.
pub const MAX_EXCERPT_CHARS: usize = 1_200;

const VISUAL_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"];
const MAX_WALK_DEPTH: usize = 4;

/// One visual artifact (screenshot or SVG diagram) discovered for a thread review.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualArtifact {
    pub name: String,
    pub rel: String,
    pub abs: PathBuf,
    pub turn: u32,
    pub size: u64,
}

/// Visual artifacts grouped by the turn that produced them (`turn == 0` for unattributed files).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnArtifacts {
    pub turn: u32,
    pub items: Vec<VisualArtifact>,
}

/// One structured test or check failure extracted from command output or failed safeguards.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestFailure {
    pub turn: u32,
    pub suite: String,
    pub test_name: String,
    pub location: Option<String>,
    pub summary: String,
    pub excerpt: String,
    pub command: String,
    pub exit_code: Option<i32>,
}

/// Complete verification evidence bundle attached to `UiEvent::Review`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationBundle {
    pub turns: Vec<TurnArtifacts>,
    pub failures: Vec<TestFailure>,
}

impl VerificationBundle {
    pub fn is_empty(&self) -> bool {
        self.turns.is_empty() && self.failures.is_empty()
    }

    pub fn visual_count(&self) -> usize {
        self.turns.iter().map(|t| t.items.len()).sum()
    }
}

/// Discover visual artifacts and structured test failures for one thread off-thread.
pub fn collect_verification(thread_dir: &Path, outbox_dir: &Path, library_artifacts_dir: &Path) -> VerificationBundle {
    let turns = collect_visuals(thread_dir, outbox_dir, library_artifacts_dir);
    let failures = collect_failures(thread_dir);
    VerificationBundle { turns, failures }
}

fn is_visual_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VISUAL_EXTS.iter().any(|ext| ext.eq_ignore_ascii_case(e)))
}

fn safe_rel(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = PathBuf::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// Resolve `rel` inside `root` without following any symlink component and verifying the
/// canonicalized target stays inside `canon_root`.
fn resolve_regular_visual(root: &Path, canon_root: &Path, rel: &Path) -> Option<(PathBuf, u64)> {
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        let Component::Normal(part) = comp else { return None };
        cur.push(part);
        let meta = fs::symlink_metadata(&cur).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
    }
    let meta = fs::symlink_metadata(&cur).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_VISUAL_BYTES || !is_visual_ext(&cur) {
        return None;
    }
    let canon = fs::canonicalize(&cur).ok()?;
    if !canon.starts_with(canon_root) {
        return None;
    }
    Some((canon, meta.len()))
}

fn read_turn_reports(thread_dir: &Path) -> Vec<(u32, Report)> {
    let reports_dir = thread_dir.join("reports");
    let Ok(rd) = fs::read_dir(&reports_dir) else {
        return Vec::new();
    };
    let mut reports = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let Some(turn) = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(raw) = fs::read_to_string(&path) else { continue };
        let Ok(rep) = serde_json::from_str::<Report>(&raw) else { continue };
        reports.push((turn, rep));
    }
    // Newest turn first so a file referenced across multiple turns attributes to its newest turn.
    reports.sort_by_key(|a| std::cmp::Reverse(a.0));
    reports
}

fn walk_visuals(root: &Path, canon_root: &Path, rel: &Path, depth: usize, out: &mut Vec<(PathBuf, PathBuf, u64)>) {
    if depth > MAX_WALK_DEPTH || out.len() >= MAX_VISUALS * 2 {
        return;
    }
    let dir = if rel.as_os_str().is_empty() { root.to_path_buf() } else { root.join(rel) };
    let Ok(rd) = fs::read_dir(&dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let child_rel = if rel.as_os_str().is_empty() { PathBuf::from(&name) } else { rel.join(&name) };
        if ft.is_dir() {
            walk_visuals(root, canon_root, &child_rel, depth + 1, out);
        } else if ft.is_file()
            && let Some((abs, size)) = resolve_regular_visual(root, canon_root, &child_rel)
        {
            out.push((child_rel, abs, size));
            if out.len() >= MAX_VISUALS * 2 {
                break;
            }
        }
    }
}

fn collect_visuals(thread_dir: &Path, outbox_dir: &Path, library_artifacts_dir: &Path) -> Vec<TurnArtifacts> {
    let mut roots: Vec<(PathBuf, PathBuf)> = Vec::new();
    for dir in [library_artifacts_dir, outbox_dir] {
        if let Ok(canon) = fs::canonicalize(dir)
            && canon.is_dir()
        {
            roots.push((dir.to_path_buf(), canon));
        }
    }
    if roots.is_empty() {
        return Vec::new();
    }

    let mut by_turn: BTreeMap<u32, Vec<VisualArtifact>> = BTreeMap::new();
    let mut seen_abs: HashSet<PathBuf> = HashSet::new();
    let mut seen_rel: HashSet<String> = HashSet::new();
    let mut total = 0usize;

    // 1. Report-attributed artifacts per turn (newest turn first).
    'reports: for (turn, rep) in read_turn_reports(thread_dir) {
        for cand in rep.artifacts.iter().chain(rep.files.iter()) {
            let Some(rel) = safe_rel(cand) else { continue };
            for (root, canon) in &roots {
                if let Some((abs, size)) = resolve_regular_visual(root, canon, &rel) {
                    if !push_visual(&mut by_turn, &mut seen_abs, &mut seen_rel, &mut total, turn, &rel, abs, size) {
                        break 'reports;
                    }
                    break;
                }
            }
            if total >= MAX_VISUALS {
                break 'reports;
            }
        }
    }

    // 2. Unattributed visuals inside library/artifacts/<tid>/ and $LOOM_OUTBOX (turn = 0).
    if total < MAX_VISUALS {
        'walk: for (root, canon) in &roots {
            let mut walked = Vec::new();
            walk_visuals(root, canon, Path::new(""), 0, &mut walked);
            for (rel, abs, size) in walked {
                if !push_visual(&mut by_turn, &mut seen_abs, &mut seen_rel, &mut total, 0, &rel, abs, size) {
                    break 'walk;
                }
            }
        }
    }

    // Newest turn first (descending turn number; turn 0 unattributed sits last).
    by_turn.into_iter().rev().map(|(turn, items)| TurnArtifacts { turn, items }).collect()
}

#[expect(clippy::too_many_arguments, reason = "internal deduplicating accumulator for visual discovery")]
fn push_visual(
    by_turn: &mut BTreeMap<u32, Vec<VisualArtifact>>,
    seen_abs: &mut HashSet<PathBuf>,
    seen_rel: &mut HashSet<String>,
    total: &mut usize,
    turn: u32,
    rel_path: &Path,
    abs: PathBuf,
    size: u64,
) -> bool {
    if *total >= MAX_VISUALS {
        return false;
    }
    let rel_str = rel_path.to_string_lossy().into_owned();
    if !seen_abs.insert(abs.clone()) || !seen_rel.insert(rel_str.clone()) {
        return true;
    }
    let name = rel_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| rel_str.clone());
    by_turn.entry(turn).or_default().push(VisualArtifact { name, rel: rel_str, abs, turn, size });
    *total += 1;
    *total < MAX_VISUALS
}

fn prog_name(tok: &str) -> &str {
    tok.rsplit('/').next().unwrap_or(tok)
}

fn cmd_segments(cmd: &str) -> Vec<Vec<&str>> {
    fn flush<'a>(out: &mut Vec<Vec<&'a str>>, cur: &mut Vec<&'a str>) {
        let (mut s, len) = (0, cur.len());
        while s < len {
            if cur[s] == "env" {
                s += 1;
                while s < len {
                    let f = cur[s];
                    if f == "--" { s += 1; break; }
                    if matches!(f, "-u" | "--unset" | "-C" | "--chdir" | "-S" | "--split-string") { s += 2; }
                    else if matches!(f, "-i" | "--ignore-environment" | "-0" | "--null" | "-v" | "--debug") || f.starts_with("--unset=") || f.starts_with("--chdir=") || (f.contains('=') && !f.starts_with('-')) { s += 1; }
                    else { break; }
                }
            } else if cur[s].contains('=') && !cur[s].starts_with('-') { s += 1; } else { break; }
        }
        if s < len { out.push(cur[s..].to_vec()); } cur.clear();
    }
    let (mut out, mut cur, mut skip_next) = (Vec::new(), Vec::new(), false);
    for raw in cmd.split_whitespace() {
        if raw == "\\" { continue; }
        if matches!(raw, "&&" | "||" | ";" | "|" | "|&") {
            skip_next = false;
            flush(&mut out, &mut cur);
            continue;
        }
        let tok = raw.trim_end_matches(';');
        if skip_next {
            skip_next = false;
        } else if !tok.is_empty() {
            let rest = tok.trim_start_matches(|c: char| c.is_ascii_digit());
            if matches!(rest, ">" | ">>" | "<" | ">|" | "&>" | "&>>" | "<>" | ">&" | "<&") {
                skip_next = !raw.ends_with(';');
            } else if !(rest.starts_with('>') || rest.starts_with('<') || rest.starts_with("&>")) {
                cur.push(tok);
            }
        }
        if raw.ends_with(';') {
            skip_next = false;
            flush(&mut out, &mut cur);
        }
    }
    flush(&mut out, &mut cur);
    out
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum CargoExec { #[default] RunTests, CompileOnly, NonExec }

#[derive(Default)]
struct CargoTestScope<'a> {
    packages: Vec<&'a str>,
    excluded: Vec<&'a str>,
    workspace: bool,
    exact: bool,
    exec: CargoExec,
    targets: Vec<(&'a str, &'a str)>,
    filters: Vec<&'a str>,
}

impl<'a> CargoTestScope<'a> {
    fn parse_seg(seg: &[&'a str]) -> Self {
        let mut s = Self::default();
        let mut i = if matches!(seg.get(1).copied(), Some("test" | "check" | "build" | "clippy")) { 2 } else { 1 };
        let mut after_sep = false;
        while i < seg.len() {
            let tok = seg[i];
            if tok == "--" { after_sep = true; i += 1; continue; }
            if after_sep && tok == "--exact" { s.exact = true; i += 1; continue; }
            if Self::consume_non_resolving(&mut s, seg, &mut i, after_sep) { continue; }
            if after_sep && matches!(tok, "--test-threads" | "--format" | "--color" | "--logfile") { i += 2; continue; }
            if !after_sep && Self::consume_flag(&mut s, seg, &mut i) { continue; }
            if !tok.starts_with('-') { s.filters.push(tok.trim_matches(['"', '\''])); }
            i += 1;
        }
        if prog_name(seg[0]) == "agent-cli" && s.packages.is_empty() { s.workspace = true; }
        s
    }

    fn consume_non_resolving(s: &mut Self, seg: &[&'a str], i: &mut usize, after_sep: bool) -> bool {
        let tok = seg[*i];
        if matches!(tok, "--list" | "--help" | "-h" | "--version" | "-V") { (s.exec, *i) = (CargoExec::NonExec, *i + 1); return true; }
        if matches!(tok, "--no-run" | "--ignored" | "--doc") || tok.starts_with("--skip=") {
            if s.exec != CargoExec::NonExec { s.exec = CargoExec::CompileOnly; }
            *i += 1; return true;
        }
        if tok == "--skip" {
            if s.exec != CargoExec::NonExec { s.exec = CargoExec::CompileOnly; }
            *i += if after_sep || seg.get(*i + 1).is_some_and(|v| !v.starts_with('-')) { 2 } else { 1 };
            return true;
        }
        false
    }

    fn consume_flag(s: &mut Self, tokens: &[&'a str], i: &mut usize) -> bool {
        let (tok, next) = (tokens[*i], tokens.get(*i + 1).copied());
        if matches!(tok, "--workspace" | "--all") { (s.workspace, *i) = (true, *i + 1); return true; }
        if matches!(tok, "--lib" | "--bins" | "--examples" | "--benches" | "--tests") { s.targets.push((tok, "")); *i += 1; return true; }
        if matches!(tok, "-p" | "--package" | "--pkg") && let Some(v) = next { s.packages.push(v); *i += 2; return true; }
        if let Some(v) = tok.strip_prefix("--package=").or_else(|| tok.strip_prefix("--pkg=")).filter(|v| !v.is_empty()) { s.packages.push(v); *i += 1; return true; }
        if tok == "--exclude" && let Some(v) = next { s.excluded.push(v); *i += 2; return true; }
        if let Some(v) = tok.strip_prefix("--exclude=").filter(|v| !v.is_empty()) { s.excluded.push(v); *i += 1; return true; }
        if matches!(tok, "--test" | "--bin" | "--example" | "--bench") && let Some(v) = next { s.targets.push((tok, v)); *i += 2; return true; }
        if let Some((flag, v)) = ["--test=", "--bin=", "--example=", "--bench="].iter().find_map(|p| tok.strip_prefix(p).map(|v| (p.trim_end_matches('='), v))) && !v.is_empty() {
            s.targets.push((flag, v)); *i += 1; return true;
        }
        if tok == "--filter" && let Some(v) = next { s.filters.push(v.trim_matches(['"', '\''])); *i += 2; return true; }
        if let Some(v) = tok.strip_prefix("--filter=").filter(|v| !v.is_empty()) { s.filters.push(v.trim_matches(['"', '\''])); *i += 1; return true; }
        if matches!(tok, "--manifest-path" | "--target" | "--features" | "-F" | "-j" | "--jobs" | "--profile" | "--color" | "--timeout") { *i += 2; return true; }
        false
    }

    fn packages_cover(&self, fail: Option<&Self>, location: Option<&str>) -> bool {
        let excluded = !self.excluded.is_empty() && (
            fail.is_some_and(|f| !f.packages.is_empty() && f.packages.iter().all(|p| self.excluded.contains(p)))
            || location.is_some_and(|loc| self.excluded.iter().any(|p| loc.contains(p)))
            || (fail.is_none_or(|f| f.packages.is_empty()) && location.is_none())
        );
        if excluded { return false; }
        self.workspace || (self.packages.is_empty() && fail.is_some_and(|f| f.packages.is_empty() && !f.workspace))
            || (!self.packages.is_empty() && (fail.is_some_and(|f| !f.packages.is_empty() && self.packages.iter().any(|p| f.packages.contains(p)))
                || (fail.is_none_or(|f| f.packages.is_empty()) && location.is_some_and(|loc| self.packages.iter().any(|p| loc.contains(p))))))
    }

    fn targets_cover(&self, fail: Option<&Self>) -> bool {
        self.targets.is_empty() || fail.is_some_and(|f| !f.targets.is_empty() && f.targets.iter().all(|t| self.targets.contains(t)))
    }

    fn filters_cover(&self, test_name: &str) -> bool {
        self.filters.is_empty() || self.filters.iter().any(|flt| flt.split('|').any(|part| !part.is_empty() && if self.exact { test_name == part } else { test_name.contains(part) }))
    }
}

fn is_cargo_test_seg(seg: &[&str]) -> bool { matches!(prog_name(seg[0]), "cargo" | "agent-cli") && seg.get(1) == Some(&"test") }
fn is_agent_cli_gate_seg(seg: &[&str]) -> bool { prog_name(seg[0]) == "agent-cli" && seg.get(1) == Some(&"gate") }
fn is_full_gate_seg(seg: &[&str]) -> bool { is_agent_cli_gate_seg(seg) && !seg.iter().any(|t| matches!(*t, "--only" | "--changed" | "--failed") || t.starts_with("--only=")) }
fn is_agent_cli_checks_seg(seg: &[&str]) -> bool { prog_name(seg[0]) == "agent-cli" && matches!(seg.get(1).copied(), Some("checks" | "gate")) && !seg.iter().any(|t| matches!(*t, "--only" | "--failed") || t.starts_with("--only=")) }
fn gate_only_resolves(seg: &[&str], test_name: &str) -> bool {
    is_agent_cli_gate_seg(seg) && seg.iter().enumerate().find_map(|(i, &t)| t.strip_prefix("--only=").or_else(|| (t == "--only").then(|| seg.get(i + 1).copied()).flatten()))
        .map(|r| r.trim_matches(['\'', '"'])).filter(|p| !p.is_empty()).is_some_and(|p| regex::Regex::new(p).map_or_else(|_| test_name.contains(p), |re| re.is_match(test_name)))
}
fn is_rust_build_seg(seg: &[&str]) -> bool {
    is_cargo_test_seg(seg) || prog_name(seg[0]) == "rustc"
        || (prog_name(seg[0]) == "cargo" && matches!(seg.get(1).copied(), Some("check" | "build" | "clippy")))
        || (prog_name(seg[0]) == "agent-cli" && matches!(seg.get(1).copied(), Some("build" | "checks" | "gate")))
}

fn is_pytest_seg(seg: &[&str]) -> bool {
    let p = prog_name(seg[0]);
    let invoked = matches!(p, "pytest" | "py.test")
        || (matches!(p, "python" | "python3") && seg.windows(2).any(|w| w == ["-m", "pytest"]))
        || (matches!(p, "uv" | "poetry" | "pipenv") && seg.get(1) == Some(&"run") && seg.get(2).is_some_and(|t| matches!(prog_name(t), "pytest" | "py.test")));
    invoked && !seg.iter().any(|t| matches!(*t, "--collect-only" | "--co" | "--help" | "-h" | "--version"))
}

fn is_js_test_seg(seg: &[&str]) -> bool {
    let p = prog_name(seg[0]);
    let invoked = matches!(p, "jest" | "vitest")
        || (matches!(p, "npx" | "pnpx" | "bunx") && seg.get(1).is_some_and(|t| matches!(prog_name(t), "jest" | "vitest")))
        || (matches!(p, "npm" | "pnpm" | "yarn" | "bun")
            && (matches!(seg.get(1).copied(), Some("test" | "jest" | "vitest"))
                || (seg.get(1) == Some(&"run") && matches!(seg.get(2).copied(), Some("test" | "jest" | "vitest")))));
    invoked && !seg.iter().any(|t| matches!(*t, "--listTests" | "--help" | "-h" | "--version"))
}

fn clear_explicit_passes(cmd: &str, clean: &str, by_key: &mut HashMap<(String, String), (usize, TestFailure)>) {
    if by_key.is_empty() { return; }
    let segs = cmd_segments(cmd);
    let allow_cargo = segs.iter().any(|s| is_agent_cli_gate_seg(s) || (is_cargo_test_seg(s) && CargoTestScope::parse_seg(s).exec != CargoExec::NonExec));
    let (allow_pytest, allow_js, allow_cli) = (segs.iter().any(|s| is_pytest_seg(s)), segs.iter().any(|s| is_js_test_seg(s)), segs.iter().any(|s| is_agent_cli_checks_seg(s)));
    if !allow_cargo && !allow_pytest && !allow_js && !allow_cli { return; }
    let remove_scoped = |map: &mut HashMap<(String, String), (usize, TestFailure)>, suite: &str, name: &str| {
        let key = (suite.to_owned(), name.to_owned());
        if map.get(&key).is_some_and(|(_, f)| explicit_pass_covers(&segs, suite, f)) { map.remove(&key); }
    };
    let mut passed_js_files: Vec<String> = Vec::new();
    for raw in clean.lines() {
        let t = raw.trim();
        if allow_cargo && let Some(rest) = t.strip_prefix("test ") && let Some(name) = rest.strip_suffix(" ... ok") {
            remove_scoped(by_key, "cargo", name.trim());
        } else if allow_pytest && let Some(target) = t.strip_prefix("PASSED ").or_else(|| t.strip_suffix(" PASSED")).map(str::trim).filter(|s| s.contains("::")) {
            by_key.remove(&("pytest".to_owned(), target.split_whitespace().next().unwrap_or(target).to_owned()));
        } else if allow_js && let Some(file) = t.strip_prefix("PASS ").and_then(|r| r.split_whitespace().next()).filter(|s| !s.is_empty()) {
            passed_js_files.push(file.to_owned());
        } else if allow_js && let Some(title) = t.strip_prefix("✓ ").or_else(|| t.strip_prefix("√ ")).map(str::trim).filter(|s| !s.is_empty()) {
            remove_scoped(by_key, "jest", title);
            remove_scoped(by_key, "vitest", title);
        } else if allow_cli && let Some(rest) = t.strip_prefix("check=") && (rest.contains("ok=True") || rest.contains("ok=true")) && let Some(name) = rest.split_whitespace().next().filter(|s| !s.is_empty()) {
            by_key.remove(&("agent-cli".to_owned(), name.to_owned()));
        }
    }
    if !passed_js_files.is_empty() {
        by_key.retain(|(suite, _), (_, f)| (suite != "jest" && suite != "vitest") || f.location.as_deref().is_none_or(|loc| !passed_js_files.iter().any(|file| loc == file || loc.starts_with(&format!("{file}:")))));
    }
}

fn cargo_seg_resolves(seg: &[&str], fail_scope: Option<&CargoTestScope<'_>>, suite: &str, failure: &TestFailure) -> bool {
    if is_full_gate_seg(seg) { return true; }
    let pass_scope = CargoTestScope::parse_seg(seg);
    if pass_scope.exec == CargoExec::NonExec || !pass_scope.packages_cover(fail_scope, failure.location.as_deref()) { return false; }
    if suite == "rustc" { return is_rust_build_seg(seg) && pass_scope.targets_cover(fail_scope); }
    is_cargo_test_seg(seg) && pass_scope.exec == CargoExec::RunTests && pass_scope.targets_cover(fail_scope) && pass_scope.filters_cover(&failure.test_name)
}

fn has_narrowing_flag(args: &[&str], flags: &[&str]) -> bool { args.iter().any(|t| flags.iter().any(|f| *t == *f || t.strip_prefix(f).is_some_and(|r| r.starts_with('=')))) }

fn positional_args<'a>(args: &[&'a str], value_flags: &[&str]) -> Vec<&'a str> {
    let (mut out, mut i) = (Vec::new(), 0);
    while i < args.len() {
        let tok = args[i];
        if tok == "--" { i += 1; continue; }
        if value_flags.contains(&tok) { i += 2; continue; }
        if !tok.starts_with('-') { out.push(tok.trim_matches(['"', '\''])); }
        i += 1;
    }
    out
}

fn pytest_seg_resolves(seg: &[&str], failure: &TestFailure) -> bool {
    if !is_pytest_seg(seg) { return false; }
    let start = seg.iter().position(|t| matches!(prog_name(t), "pytest" | "py.test")).map_or(1, |idx| idx + 1);
    let args = &seg[start..];
    const NARROW: &[&str] = &["-k", "-m", "--deselect", "--ignore", "--ignore-glob", "--lf", "--last-failed", "--ff", "--failed-first", "--sw", "--stepwise", "-x", "--exitfirst", "--maxfail"];
    if has_narrowing_flag(args, NARROW) { return false; }
    let pos = positional_args(args, &["-o", "--rootdir", "--tb", "-c", "--confcutdir", "--basetemp", "-n", "--junitxml", "--cov", "--cov-report"]);
    let file = failure.test_name.split("::").next().unwrap_or("");
    pos.is_empty() || pos.iter().any(|tgt| tgt.contains(".py") && (failure.test_name.starts_with(tgt) || tgt == &file))
}

fn js_seg_covers(seg: &[&str], failure: &TestFailure, allow_name_filter: bool) -> bool {
    if !is_js_test_seg(seg) { return false; }
    let mut start = match prog_name(seg[0]) {
        "jest" | "vitest" => 1,
        "npx" | "pnpx" | "bunx" => 2,
        _ if seg.get(1) == Some(&"run") => 3,
        _ => 2,
    };
    if seg.get(start) == Some(&"run") { start += 1; }
    let args = &seg[start.min(seg.len())..];
    const PATH_NARROW: &[&str] = &["--testPathPattern", "--testPathIgnorePatterns", "-o", "--onlyChanged", "--changedSince", "--findRelatedTests", "--shard", "--runTestsByPath"];
    const NAME_NARROW: &[&str] = &["-t", "--testNamePattern", "--onlyFailures", "-f", "--bail"];
    if has_narrowing_flag(args, PATH_NARROW) || (!allow_name_filter && has_narrowing_flag(args, NAME_NARROW)) { return false; }
    let pos = positional_args(args, &["-c", "--config", "--reporter", "--reporters", "--root", "--maxWorkers", "-w", "--env", "--environment"]);
    pos.is_empty() || pos.iter().any(|tgt| (tgt.contains(".test.") || tgt.contains(".spec.")) && failure.location.as_deref().is_some_and(|loc| loc == *tgt || loc.starts_with(&format!("{tgt}:"))))
}

fn explicit_pass_covers(segs: &[Vec<&str>], suite: &str, failure: &TestFailure) -> bool {
    let fail_segs = cmd_segments(&failure.command);
    if exact_rerun_resolves(segs, &fail_segs, suite) { return true; }
    match suite {
        "cargo" => {
            let fail_scope = fail_segs.iter().find(|s| is_rust_build_seg(s)).map(|s| CargoTestScope::parse_seg(s));
            segs.iter().any(|seg| is_full_gate_seg(seg) || (is_cargo_test_seg(seg) && {
                let ps = CargoTestScope::parse_seg(seg);
                ps.exec != CargoExec::NonExec && ps.packages_cover(fail_scope.as_ref(), failure.location.as_deref()) && ps.targets_cover(fail_scope.as_ref())
            }))
        }
        "jest" | "vitest" => segs.iter().any(|seg| js_seg_covers(seg, failure, true)),
        _ => true,
    }
}

fn is_suite_runner_seg(suite: &str, seg: &[&str]) -> bool {
    match suite {
        "cargo" => is_agent_cli_gate_seg(seg) || (is_cargo_test_seg(seg) && CargoTestScope::parse_seg(seg).exec != CargoExec::NonExec),
        "rustc" => is_rust_build_seg(seg) && CargoTestScope::parse_seg(seg).exec != CargoExec::NonExec,
        "pytest" => is_pytest_seg(seg),
        "jest" | "vitest" => is_js_test_seg(seg),
        "agent-cli" => prog_name(seg[0]) == "agent-cli" && matches!(seg.get(1).copied(), Some("checks" | "gate" | "test" | "build")),
        _ => false,
    }
}

fn same_runner_seg(a: &[&str], b: &[&str]) -> bool {
    a.len() == b.len() && !a.is_empty() && prog_name(a[0]) == prog_name(b[0])
        && a[1..].iter().zip(&b[1..]).all(|(x, y)| x.trim_matches(['"', '\'']) == y.trim_matches(['"', '\'']))
}

fn exact_rerun_resolves(pass_segs: &[Vec<&str>], fail_segs: &[Vec<&str>], suite: &str) -> bool {
    let fail_runners: Vec<&[&str]> = fail_segs.iter().map(Vec::as_slice).filter(|s| is_suite_runner_seg(suite, s)).collect();
    if fail_runners.is_empty() { return false; }
    let pass_runners: Vec<&[&str]> = pass_segs.iter().map(Vec::as_slice).filter(|s| is_suite_runner_seg(suite, s)).collect();
    fail_runners.iter().all(|fr| pass_runners.iter().any(|pr| same_runner_seg(pr, fr)))
}

fn command_resolves_failure(pass_cmd: &str, suite: &str, failure: &TestFailure) -> bool {
    let (pass_segs, fail_segs) = (cmd_segments(pass_cmd), cmd_segments(&failure.command));
    if exact_rerun_resolves(&pass_segs, &fail_segs, suite) { return true; }
    let fail_scope = fail_segs.iter().find(|s| is_rust_build_seg(s)).map(|s| CargoTestScope::parse_seg(s));
    pass_segs.iter().any(|seg| match suite {
        "cargo" | "rustc" => cargo_seg_resolves(seg, fail_scope.as_ref(), suite, failure),
        "pytest" => pytest_seg_resolves(seg, failure),
        "jest" | "vitest" => js_seg_covers(seg, failure, false),
        "agent-cli" => is_agent_cli_checks_seg(seg) || gate_only_resolves(seg, &failure.test_name),
        _ => false,
    })
}

fn pipeline_hides_exit(cmd: &str) -> bool {
    let (mut sq, mut dq, bytes) = (false, false, cmd.as_bytes());
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\'' && !dq { sq = !sq; } else if b == b'"' && !sq { dq = !dq; }
        else if b == b'|' && !sq && !dq && bytes.get(i.wrapping_sub(1)) != Some(&b'|') && bytes.get(i + 1) != Some(&b'|') && bytes.get(i.wrapping_sub(1)) != Some(&b'>') { return true; }
    }
    false
}

fn has_failure_markers(clean: &str) -> bool {
    clean.lines().any(|l| {
        let t = l.trim();
        t.starts_with("error[") || t.starts_with("error:") || t.contains("... FAILED") || t.starts_with("FAILED ")
            || t.starts_with("FAIL ") || t.contains("panicked at ") || t.contains("ok=False") || t.contains("ok=false") || t.starts_with("test result: FAILED")
    })
}

fn pipeline_confirms_pass(clean: &str) -> bool {
    !has_failure_markers(clean) && clean.lines().any(|l| {
        let t = l.trim();
        t.starts_with("test result: ok") || t.starts_with("Finished ") || t.starts_with("ok=True") || t.starts_with("ok=true") || t.starts_with("PASS ") || t.contains(" passed")
    })
}

fn collect_transcript_failures(thread_dir: &Path, by_key: &mut HashMap<(String, String), (usize, TestFailure)>, order: &mut usize) {
    let Ok(raw) = fs::read(thread_dir.join("transcript.jsonl")) else { return };
    let items: Vec<TranscriptItem> = crate::store::read_rows_from_str(&crate::store::fold_transcript(&raw).0);
    let mut turn: u32 = 0;
    for item in items {
        match item.body {
            Item::User { status: Delivery::Sent | Delivery::Uncertain, .. } => turn = turn.saturating_add(1),
            Item::Tool(call) if logstream::is_command_tool(&call.tool) && !matches!(call.status, ToolStatus::Running | ToolStatus::Interrupted) => {
                let (counts, clean, piped) = (logstream::test_counts(&call.text), logstream::strip_ansi(&call.text), pipeline_hides_exit(&call.detail));
                let failed = call.status == ToolStatus::Error || call.exit_code.is_some_and(|c| c != 0) || counts.is_some_and(|c| c.failed > 0);
                clear_explicit_passes(&call.detail, &clean, by_key);
                if !failed && (!piped || pipeline_confirms_pass(&clean)) {
                    by_key.retain(|(suite, _), (_, f)| !command_resolves_failure(&call.detail, suite, f));
                } else if (failed || (piped && has_failure_markers(&clean))) && !call.text.is_empty() {
                    for f in parse_test_failures(turn.max(1), &call.detail, call.exit_code, &call.text) {
                        *order += 1;
                        by_key.insert((f.suite.clone(), f.test_name.clone()), (*order, f));
                    }
                }
            }
            Item::User { status: Delivery::Queued | Delivery::Pending | Delivery::Sending | Delivery::Failed | Delivery::Removed, .. } | Item::Tool(_) | Item::Assistant { .. } | Item::System { .. } | Item::Permission(_) | Item::Report(_) | Item::Handoff { .. } | Item::Local { .. } | Item::Unknown(_) => {}
        }
    }
}

fn collect_check_failures(thread_dir: &Path, record: &mut impl FnMut(TestFailure)) {
    let Ok(raw) = fs::read_to_string(thread_dir.join("checks.json")) else { return };
    let Ok(checks) = serde_json::from_str::<Vec<Check>>(&raw) else { return };
    for check in checks.into_iter().filter(|c| c.status == CheckStatus::Failed) {
        let ev_text = check.evidence.as_ref().map_or("", |e| e.text.as_str());
        let ev_turn = check.evidence.as_ref().map_or(0, |e| e.turn);
        let parsed = parse_test_failures(ev_turn, &check.text, None, ev_text);
        if !parsed.is_empty() {
            parsed.into_iter().for_each(&mut *record);
            continue;
        }
        let summary = if ev_text.trim().is_empty() { "Safeguard failed".to_owned() } else { clip_chars(ev_text.trim(), 160) };
        let excerpt = clip_chars(if ev_text.trim().is_empty() { check.text.trim() } else { ev_text.trim() }, MAX_EXCERPT_CHARS);
        record(TestFailure {
            turn: ev_turn,
            suite: "safeguard".to_owned(),
            test_name: clip_chars(check.text.trim(), 120),
            location: None,
            summary,
            excerpt,
            command: String::new(),
            exit_code: None,
        });
    }
}

/// Cheap `(len, mtime)` metadata stamp for `transcript.jsonl` + `checks.json` cache invalidation.
pub type FailureStamp = ((u64, Option<std::time::SystemTime>), (u64, Option<std::time::SystemTime>));

pub fn failure_stamp(thread_dir: &Path) -> FailureStamp {
    let stat = |name| fs::metadata(thread_dir.join(name)).ok().map_or((0, None), |m| (m.len(), m.modified().ok()));
    (stat("transcript.jsonl"), stat("checks.json"))
}

/// Collect unresolved structured test/check failures for a thread at current HEAD.
///
/// Transcript failures cleared by a newer passing check/suite run are omitted; `Status::Failed`
/// safeguards from `checks.json` remain surfaced until resolved.
pub fn collect_failures(thread_dir: &Path) -> Vec<TestFailure> {
    let mut by_key: HashMap<(String, String), (usize, TestFailure)> = HashMap::new();
    let mut order = 0usize;
    collect_transcript_failures(thread_dir, &mut by_key, &mut order);
    let mut record = |f: TestFailure| {
        let key = (f.suite.clone(), f.test_name.clone());
        order += 1;
        by_key.insert(key, (order, f));
    };
    collect_check_failures(thread_dir, &mut record);
    let mut all: Vec<(usize, TestFailure)> = by_key.into_values().collect();
    all.sort_by(|a, b| b.1.turn.cmp(&a.1.turn).then_with(|| b.0.cmp(&a.0)));
    all.truncate(MAX_FAILURES);
    all.into_iter().map(|(_, f)| f).collect()
}

/// Extract bounded, ANSI-stripped structured test failures from command output.
///
/// Supports Cargo, Pytest, Jest/Vitest, and fallback `agent-cli` / `rustc` diagnostics.
pub fn parse_test_failures(turn: u32, command: &str, exit_code: Option<i32>, output: &str) -> Vec<TestFailure> {
    let clean = logstream::strip_ansi(output);
    let lines: Vec<&str> = clean.lines().collect();
    let mut out: Vec<TestFailure> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let cmd = command.trim().to_owned();

    let push_all = |items: Vec<TestFailure>, out: &mut Vec<TestFailure>, seen: &mut HashSet<(String, String)>| {
        for f in items {
            if out.len() >= MAX_FAILURES {
                break;
            }
            if seen.insert((f.suite.clone(), f.test_name.clone())) {
                out.push(f);
            }
        }
    };

    push_all(parse_cargo(&lines, turn, &cmd, exit_code), &mut out, &mut seen);
    push_all(parse_pytest(&lines, turn, &cmd, exit_code), &mut out, &mut seen);
    push_all(parse_jest_vitest(&lines, turn, &cmd, exit_code), &mut out, &mut seen);
    if out.is_empty() {
        push_all(parse_fallback(&lines, turn, &cmd, exit_code), &mut out, &mut seen);
    }
    out
}

fn collect_cargo_stdout_sections<'a>(lines: &[&'a str], failed_names: &mut Vec<String>) -> HashMap<String, Vec<&'a str>> {
    let mut sections: HashMap<String, Vec<&'a str>> = HashMap::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if let Some(rest) = t.strip_prefix("---- ")
            && let Some(name) = rest.strip_suffix(" stdout ----")
        {
            let name = name.trim().to_owned();
            let mut body = Vec::new();
            i += 1;
            while i < lines.len() {
                let lt = lines[i].trim();
                if (lt.starts_with("---- ") && lt.ends_with(" ----")) || lt == "failures:" || lt.starts_with("test result:") {
                    break;
                }
                body.push(lines[i]);
                i += 1;
            }
            while body.last().is_some_and(|l| l.trim().is_empty()) {
                body.pop();
            }
            if !failed_names.iter().any(|n| n == &name) {
                failed_names.push(name.clone());
            }
            sections.insert(name, body);
            continue;
        }
        i += 1;
    }
    sections
}

fn parse_cargo(lines: &[&str], turn: u32, command: &str, exit_code: Option<i32>) -> Vec<TestFailure> {
    let mut failed_names: Vec<String> = Vec::new();
    for line in lines {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("test ")
            && let Some(name) = rest.strip_suffix(" ... FAILED")
        {
            let name = name.trim();
            if !name.is_empty() && !failed_names.iter().any(|n| n == name) {
                failed_names.push(name.to_owned());
            }
        }
    }
    let sections = collect_cargo_stdout_sections(lines, &mut failed_names);
    failed_names
        .into_iter()
        .map(|name| {
            let body = sections.get(&name).map(Vec::as_slice).unwrap_or(&[]);
            let location = body.iter().find_map(|l| extract_cargo_location(l));
            let summary = cargo_summary(body).unwrap_or_else(|| "Test failed".to_owned());
            let excerpt = if body.is_empty() {
                format!("test {name} ... FAILED")
            } else {
                clip_chars(&body.join("\n"), MAX_EXCERPT_CHARS)
            };
            TestFailure { turn, suite: "cargo".to_owned(), test_name: name, location, summary, excerpt, command: command.to_owned(), exit_code }
        })
        .collect()
}

fn extract_cargo_location(line: &str) -> Option<String> {
    if let Some(idx) = line.find("panicked at ") {
        let rest = &line[idx + "panicked at ".len()..];
        let token = rest.split_whitespace().next().unwrap_or("").trim_end_matches(':');
        if looks_like_file_line(token) {
            return Some(strip_col(token));
        }
    }
    if let Some(idx) = line.find("', ") {
        let rest = &line[idx + 3..];
        let token = rest.split_whitespace().next().unwrap_or("").trim_end_matches(':');
        if looks_like_file_line(token) {
            return Some(strip_col(token));
        }
    }
    None
}

fn cargo_summary(body: &[&str]) -> Option<String> {
    for (idx, line) in body.iter().enumerate() {
        let t = line.trim();
        if t.contains("panicked at ") {
            if let Some(next) = body.get(idx + 1).map(|l| l.trim()).filter(|l| !l.is_empty() && !l.starts_with("note:")) {
                return Some(clip_chars(next, 160));
            }
            if let Some((_, after)) = t.split_once("panicked at '")
                && let Some((msg, _)) = after.split_once("', ")
            {
                return Some(clip_chars(msg, 160));
            }
            return Some(clip_chars(t, 160));
        }
    }
    body.iter().map(|l| l.trim()).find(|l| !l.is_empty() && !l.starts_with("note:")).map(|l| clip_chars(l, 160))
}

fn collect_pytest_blocks<'a>(lines: &[&'a str]) -> Vec<(String, Vec<&'a str>)> {
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if t.starts_with("___") && t.ends_with("___") && t.len() > 8 {
            let header = t.trim_matches('_').trim();
            if !header.is_empty() && !header.contains("===") {
                let mut body = Vec::new();
                i += 1;
                while i < lines.len() {
                    let lt = lines[i].trim();
                    if (lt.starts_with("___") && lt.ends_with("___")) || (lt.starts_with("===") && lt.ends_with("===")) {
                        break;
                    }
                    body.push(lines[i]);
                    i += 1;
                }
                blocks.push((header.to_owned(), body));
                continue;
            }
        }
        i += 1;
    }
    blocks
}

fn parse_pytest(lines: &[&str], turn: u32, command: &str, exit_code: Option<i32>) -> Vec<TestFailure> {
    let blocks = collect_pytest_blocks(lines);
    let mut out = Vec::new();
    for line in lines {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("FAILED ") else { continue };
        let (target, reason) = match rest.split_once(" - ") {
            Some((a, b)) => (a.trim(), Some(b.trim())),
            None => (rest.trim(), None),
        };
        if target.is_empty() || !target.contains("::") {
            continue;
        }
        let short = target.rsplit("::").next().unwrap_or(target);
        let matched = blocks
            .iter()
            .find(|(h, _)| h == short || target.ends_with(h.as_str()) || h.ends_with(short))
            .map(|(_, b)| b.as_slice());
        let e_lines: Vec<&str> = matched
            .map(|b| b.iter().copied().filter(|l| l.trim_start().starts_with("E ")).collect())
            .unwrap_or_else(|| if blocks.is_empty() { lines.iter().copied().filter(|l| l.trim_start().starts_with("E ")).collect() } else { Vec::new() });
        let location = matched
            .and_then(|b| {
                b.iter().rev().find_map(|l| {
                    let lt = l.trim();
                    let first = lt.split(':').take(2).collect::<Vec<_>>().join(":");
                    (lt.contains(".py:") && looks_like_file_line(&first)).then_some(first)
                })
            })
            .or_else(|| target.split("::").next().filter(|p| p.contains(".py")).map(str::to_owned));
        let summary = reason
            .filter(|r| !r.is_empty())
            .map(|r| clip_chars(r, 160))
            .or_else(|| e_lines.first().map(|l| clip_chars(l.trim_start().trim_start_matches("E ").trim(), 160)))
            .unwrap_or_else(|| "Assertion failed".to_owned());
        let excerpt = if let Some(b) = matched {
            let trimmed: Vec<&str> = b.iter().copied().filter(|l| !l.trim().is_empty()).collect();
            clip_chars(&trimmed.join("\n"), MAX_EXCERPT_CHARS)
        } else if !e_lines.is_empty() {
            clip_chars(&e_lines.join("\n"), MAX_EXCERPT_CHARS)
        } else {
            clip_chars(t, MAX_EXCERPT_CHARS)
        };
        out.push(TestFailure { turn, suite: "pytest".to_owned(), test_name: target.to_owned(), location, summary, excerpt, command: command.to_owned(), exit_code });
    }
    out
}

fn parse_jest_vitest(lines: &[&str], turn: u32, command: &str, exit_code: Option<i32>) -> Vec<TestFailure> {
    let suite_name = if command.contains("vitest") || lines.iter().any(|l| l.contains("vitest") || l.contains("VITEST")) {
        "vitest"
    } else {
        "jest"
    };
    let mut current_file: Option<String> = None;
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if let Some(rest) = t.strip_prefix("FAIL ") {
            let file = rest.split_whitespace().next().unwrap_or("").trim();
            if !file.is_empty() {
                current_file = Some(file.to_owned());
            }
            i += 1;
            continue;
        }
        if let Some(title) = t.strip_prefix("● ").map(str::trim).filter(|s| !s.is_empty() && !s.starts_with("Test suite failed")) {
            let mut body: Vec<&str> = Vec::new();
            i += 1;
            while i < lines.len() {
                let lt = lines[i].trim();
                if lt.starts_with("● ") || lt.starts_with("FAIL ") || lt.starts_with("PASS ") || lt.starts_with("Test Suites:") {
                    break;
                }
                body.push(lines[i]);
                i += 1;
            }
            while body.last().is_some_and(|l| l.trim().is_empty()) {
                body.pop();
            }
            let location = body.iter().find_map(|l| extract_js_location(l)).or_else(|| current_file.clone());
            let summary = js_summary(&body).unwrap_or_else(|| "Test failed".to_owned());
            let excerpt = if body.is_empty() {
                format!("● {title}")
            } else {
                clip_chars(&body.join("\n"), MAX_EXCERPT_CHARS)
            };
            out.push(TestFailure {
                turn,
                suite: suite_name.to_owned(),
                test_name: title.to_owned(),
                location,
                summary,
                excerpt,
                command: command.to_owned(),
                exit_code,
            });
            continue;
        }
        i += 1;
    }
    out
}

fn extract_js_location(line: &str) -> Option<String> {
    let t = line.trim();
    if let Some(rest) = t.strip_prefix("at ") {
        let candidate = rest.rsplit('(').next().unwrap_or(rest).trim_end_matches(')').trim();
        if looks_like_file_line(candidate) {
            return Some(strip_col(candidate));
        }
    }
    None
}

fn js_summary(body: &[&str]) -> Option<String> {
    let expected = body.iter().map(|l| l.trim()).find(|l| l.starts_with("Expected"));
    let received = body.iter().map(|l| l.trim()).find(|l| l.starts_with("Received"));
    match (expected, received) {
        (Some(e), Some(r)) => Some(clip_chars(&format!("{e} · {r}"), 160)),
        (Some(e), None) => Some(clip_chars(e, 160)),
        _ => body.iter().map(|l| l.trim()).find(|l| !l.is_empty()).map(|l| clip_chars(l, 160)),
    }
}

fn parse_fallback(lines: &[&str], turn: u32, command: &str, exit_code: Option<i32>) -> Vec<TestFailure> {
    let mut out = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let t = line.trim();
        // `check=<name> ok=False detail=...`
        if let Some(rest) = t.strip_prefix("check=")
            && (rest.contains("ok=False") || rest.contains("ok=false"))
        {
            let name = rest.split_whitespace().next().unwrap_or("check").trim();
            let detail = rest.split_once("detail=").map(|(_, d)| d.trim()).unwrap_or(t);
            let excerpt = clip_chars(t, MAX_EXCERPT_CHARS);
            out.push(TestFailure {
                turn,
                suite: "agent-cli".to_owned(),
                test_name: name.to_owned(),
                location: None,
                summary: clip_chars(detail, 160),
                excerpt,
                command: command.to_owned(),
                exit_code,
            });
            continue;
        }
        // `error[E0308]: mismatched types`
        if let Some(rest) = t.strip_prefix("error[")
            && let Some((code, msg)) = rest.split_once("]:")
        {
            let msg = msg.trim();
            let mut body = vec![*line];
            let mut location = None;
            for next in lines.iter().skip(idx + 1).take(6) {
                let nt = next.trim();
                if nt.starts_with("error[") || nt.starts_with("warning:") {
                    break;
                }
                if location.is_none()
                    && let Some(loc) = nt.strip_prefix("-->").map(str::trim)
                    && looks_like_file_line(loc)
                {
                    location = Some(strip_col(loc));
                }
                body.push(*next);
            }
            out.push(TestFailure {
                turn,
                suite: "rustc".to_owned(),
                test_name: format!("error[{code}]"),
                location,
                summary: clip_chars(msg, 160),
                excerpt: clip_chars(&body.join("\n"), MAX_EXCERPT_CHARS),
                command: command.to_owned(),
                exit_code,
            });
        }
    }
    out
}

fn looks_like_file_line(token: &str) -> bool {
    let mut parts = token.split(':');
    let Some(path) = parts.next() else { return false };
    let Some(line) = parts.next() else { return false };
    !path.is_empty() && (path.contains('/') || path.contains('.')) && !line.is_empty() && line.chars().all(|c| c.is_ascii_digit())
}

fn strip_col(token: &str) -> String {
    let mut parts = token.split(':');
    match (parts.next(), parts.next()) {
        (Some(file), Some(line)) => format!("{file}:{line}"),
        _ => token.to_owned(),
    }
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let clipped: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{clipped}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cargo_pytest_jest_and_fallback_failures() {
        let cargo_out = "\x1b[31mtest auth::tests::rejects_expired_token ... FAILED\x1b[0m\n\nfailures:\n\n---- auth::tests::rejects_expired_token stdout ----\nthread 'auth::tests::rejects_expired_token' panicked at crates/auth/src/lib.rs:42:9:\nassertion `left == right` failed\n  left: 200\n right: 401\nnote: run with `RUST_BACKTRACE=1`\n\ntest result: FAILED. 10 passed; 1 failed;\n";
        let cargo = parse_test_failures(2, "cargo test", Some(101), cargo_out);
        assert_eq!(cargo.len(), 1);
        assert_eq!(cargo[0].suite, "cargo");
        assert_eq!(cargo[0].test_name, "auth::tests::rejects_expired_token");
        assert_eq!(cargo[0].location.as_deref(), Some("crates/auth/src/lib.rs:42"));
        assert!(cargo[0].summary.contains("assertion `left == right` failed"), "summary: {}", cargo[0].summary);
        assert!(!cargo[0].excerpt.contains("\x1b["), "ANSI must be stripped");

        let pytest_out = "_____________ test_discount_rounding _____________\n\n    def test_discount_rounding():\n>       assert round_price(999) == 1000\nE       AssertionError: assert 998 == 1000\n\ntests/test_cart.py:18: AssertionError\n============= short test summary info =============\nFAILED tests/test_cart.py::test_discount_rounding - AssertionError: assert 998 == 1000\n";
        let pytest = parse_test_failures(3, "pytest", Some(1), pytest_out);
        assert_eq!(pytest.len(), 1);
        assert_eq!(pytest[0].suite, "pytest");
        assert_eq!(pytest[0].test_name, "tests/test_cart.py::test_discount_rounding");
        assert_eq!(pytest[0].location.as_deref(), Some("tests/test_cart.py:18"));
        assert!(pytest[0].summary.contains("998 == 1000"));

        let jest_out = "FAIL src/cart.test.ts\n  ● Cart › applies coupon\n\n    expect(received).toBe(expected)\n\n    Expected: 42\n    Received: 45\n\n      at Object.<anonymous> (src/cart.test.ts:27:19)\n\nTest Suites: 1 failed, 1 total\n";
        let jest = parse_test_failures(1, "npm test", Some(1), jest_out);
        assert_eq!(jest.len(), 1);
        assert_eq!(jest[0].suite, "jest");
        assert_eq!(jest[0].test_name, "Cart › applies coupon");
        assert_eq!(jest[0].location.as_deref(), Some("src/cart.test.ts:27"));
        assert!(jest[0].summary.contains("Expected: 42") && jest[0].summary.contains("Received: 45"));

        let cli_out = "check=surface_budget ok=False detail=crate loom-app exceeded ceiling\n";
        let cli = parse_test_failures(1, "./bin/agent-cli checks", Some(1), cli_out);
        assert_eq!(cli.len(), 1);
        assert_eq!(cli[0].suite, "agent-cli");
        assert_eq!(cli[0].test_name, "surface_budget");
        assert!(cli[0].summary.contains("exceeded ceiling"));

        let rustc_out = "error[E0308]: mismatched types\n  --> crates/loom-core/src/procs.rs:99:12\n   |\n99 |     let x: u32 = \"hi\";\n   |                  ^^^^ expected `u32`, found `&str`\n";
        let rustc = parse_test_failures(1, "cargo check", Some(101), rustc_out);
        assert_eq!(rustc.len(), 1);
        assert_eq!(rustc[0].suite, "rustc");
        assert_eq!(rustc[0].test_name, "error[E0308]");
        assert_eq!(rustc[0].location.as_deref(), Some("crates/loom-core/src/procs.rs:99"));

        // Excerpt cap is enforced.
        let huge = format!("test big ... FAILED\n---- big stdout ----\n{}\n", "x".repeat(MAX_EXCERPT_CHARS + 500));
        let capped = parse_test_failures(1, "cargo test", Some(101), &huge);
        assert_eq!(capped[0].excerpt.chars().count(), MAX_EXCERPT_CHARS);
    }

    fn seed_visual_fixtures(base: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let thread_dir = base.join("thread");
        let reports_dir = thread_dir.join("reports");
        let outbox = base.join("outbox");
        let lib_art = base.join("library_artifacts");
        let outside = base.join("outside");
        for d in [&reports_dir, &outbox, &lib_art, &outside] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(lib_art.join("turn1-dark.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        fs::write(outbox.join("turn2-diagram.svg"), b"<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        fs::write(outbox.join("unattributed.webp"), b"RIFF").unwrap();
        fs::write(outbox.join("notes.txt"), b"not an image").unwrap();
        fs::write(outside.join("secret.png"), b"\x89PNG").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("secret.png"), outbox.join("link-escape.png")).unwrap();
            std::os::unix::fs::symlink(lib_art.join("turn1-dark.png"), lib_art.join("link-inside.png")).unwrap();
        }
        let rep1 = Report {
            artifacts: vec!["turn1-dark.png".into(), "../outside/secret.png".into(), "/etc/passwd.png".into(), "link-escape.png".into(), "link-inside.png".into()],
            files: vec!["notes.txt".into()],
            ..Report::default()
        };
        let rep2 = Report { artifacts: vec!["turn2-diagram.svg".into()], ..Report::default() };
        fs::write(reports_dir.join("0001.md"), serde_json::to_string_pretty(&rep1).unwrap()).unwrap();
        fs::write(reports_dir.join("0002.md"), serde_json::to_string_pretty(&rep2).unwrap()).unwrap();
        (thread_dir, outbox, lib_art)
    }

    #[test]
    fn collects_per_turn_visuals_refuses_symlinks_and_escapes_and_reads_failures() {
        let base = std::env::temp_dir().join(format!("loom-artifacts-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (thread_dir, outbox, lib_art) = seed_visual_fixtures(&base);
        let tr = vec![
            TranscriptItem { n: 1, ts: 1, body: Item::User { text: "Run tests".into(), status: Delivery::Sent, steer: None } },
            TranscriptItem {
                n: 2,
                ts: 2,
                body: Item::Tool(crate::model::ToolCall {
                    tool: "Bash".into(),
                    id: "tc1".into(),
                    status: ToolStatus::Error,
                    detail: "cargo test -p loom-core".into(),
                    text: "test procs::tests::fails ... FAILED\n---- procs::tests::fails stdout ----\npanicked at crates/loom-core/src/procs.rs:10:5:\nboom\n".into(),
                    step: String::new(),
                    duration_ms: Some(120),
                    exit_code: Some(101),
                }),
            },
        ];
        crate::store::write_rows(&thread_dir.join("transcript.jsonl"), &tr).unwrap();

        let bundle = collect_verification(&thread_dir, &outbox, &lib_art);
        let turn_nums: Vec<u32> = bundle.turns.iter().map(|t| t.turn).collect();
        assert_eq!(turn_nums, vec![2, 1, 0], "turns: {:?}", bundle.turns);
        assert_eq!(bundle.turns[0].items.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), vec!["turn2-diagram.svg"]);
        assert_eq!(bundle.turns[1].items.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), vec!["turn1-dark.png"]);
        assert_eq!(bundle.turns[2].items.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), vec!["unattributed.webp"]);
        assert_eq!(bundle.visual_count(), 3, "symlinks, escapes, and non-visuals refused");
        assert_eq!(bundle.failures.len(), 1);
        assert_eq!(bundle.failures[0].turn, 1);
        assert_eq!(bundle.failures[0].test_name, "procs::tests::fails");
        assert_eq!(bundle.failures[0].location.as_deref(), Some("crates/loom-core/src/procs.rs:10"));
        let _ = fs::remove_dir_all(&base);
    }

    fn tr_user(n: u64, text: &str) -> TranscriptItem {
        TranscriptItem { n, ts: n as i64, body: Item::User { text: text.into(), status: Delivery::Sent, steer: None } }
    }

    fn tr_bash(n: u64, status: ToolStatus, detail: &str, exit_code: Option<i32>, text: &str) -> TranscriptItem {
        TranscriptItem {
            n,
            ts: n as i64,
            body: Item::Tool(crate::model::ToolCall {
                tool: "Bash".into(),
                id: format!("tc{n}"),
                status,
                detail: detail.into(),
                text: text.into(),
                step: String::new(),
                duration_ms: Some(50),
                exit_code,
            }),
        }
    }

    #[test]
    fn turn_2_passing_clears_turn_1_failure_and_preserves_unresolved_or_regressed_failures() {
        let base = std::env::temp_dir().join(format!("loom-artifacts-clear-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (thread_dir, outbox, lib_art) = (base.join("thread"), base.join("outbox"), base.join("lib_art"));
        for d in [&thread_dir, &outbox, &lib_art] {
            fs::create_dir_all(d).unwrap();
        }
        let tr_path = thread_dir.join("transcript.jsonl");
        let mut tr = vec![
            tr_user(1, "Run tests"),
            tr_bash(2, ToolStatus::Error, "cargo test -p loom-core", Some(101), "test procs::tests::fails ... FAILED\ntest procs::tests::other ... FAILED\n\n---- procs::tests::fails stdout ----\npanicked at crates/loom-core/src/procs.rs:10:5:\nboom\n---- procs::tests::other stdout ----\npanicked at crates/loom-core/src/procs.rs:20:5:\nstill broken\n\ntest result: FAILED. 10 passed; 2 failed;\n"),
            tr_bash(3, ToolStatus::Error, "./bin/agent-cli checks", Some(1), "check=surface_budget ok=False detail=exceeded ceiling\n"),
            tr_bash(4, ToolStatus::Error, "cargo check -p loom-core", Some(101), "error[E0308]: mismatched types\n  --> crates/loom-core/src/procs.rs:99:12\n"),
        ];
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert_eq!(collect_verification(&thread_dir, &outbox, &lib_art).failures.len(), 4);

        // Turn 2a: targeted pass clears ONLY `fails` + compile error; unrelated crate pass keeps `other`.
        tr.push(tr_user(5, "Fix failing test"));
        tr.push(tr_bash(6, ToolStatus::Ok, "cargo test -p loom-core procs::tests::fails", Some(0), "test procs::tests::fails ... ok\ntest result: ok. 1 passed; 0 failed;\n"));
        tr.push(tr_bash(7, ToolStatus::Ok, "cargo test -p other-crate", Some(0), "test unrelated::ok ... ok\ntest result: ok. 5 passed; 0 failed;\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let mid: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.test_name).collect();
        assert!(!mid.iter().any(|n| n == "procs::tests::fails" || n == "error[E0308]"), "resolved cleared: {mid:?}");
        assert!(mid.iter().any(|n| n == "procs::tests::other") && mid.iter().any(|n| n == "surface_budget"), "unresolved kept: {mid:?}");

        // Turn 2b: full suite + agent-cli checks pass clears remaining failures.
        tr.push(tr_bash(8, ToolStatus::Ok, "cargo test -p loom-core", Some(0), "test result: ok. 42 passed; 0 failed;\n"));
        tr.push(tr_bash(9, ToolStatus::Ok, "./bin/agent-cli checks", Some(0), "check=surface_budget ok=True detail=ok\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert!(collect_verification(&thread_dir, &outbox, &lib_art).failures.is_empty());

        // Turn 3: regression re-surfaces at turn 3.
        tr.push(tr_user(10, "Refactor"));
        tr.push(tr_bash(11, ToolStatus::Error, "cargo test -p loom-core", Some(101), "test procs::tests::fails ... FAILED\ntest result: FAILED. 41 passed; 1 failed;\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let reg = collect_verification(&thread_dir, &outbox, &lib_art);
        assert_eq!((reg.failures.len(), reg.failures[0].turn, reg.failures[0].test_name.as_str()), (1, 3, "procs::tests::fails"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn filtered_agent_cli_and_target_scoped_cargo_passes_do_not_clear_unrelated_failures() {
        let base = std::env::temp_dir().join(format!("loom-artifacts-scope-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (thread_dir, outbox, lib_art) = (base.join("thread"), base.join("outbox"), base.join("lib_art"));
        for d in [&thread_dir, &outbox, &lib_art] {
            fs::create_dir_all(d).unwrap();
        }
        let tr_path = thread_dir.join("transcript.jsonl");
        let mut tr = vec![
            tr_user(1, "Run tests"),
            tr_bash(2, ToolStatus::Error, "cargo test -p loom-core --lib", Some(101), "test autopilot::tests::x ... FAILED\ntest result: FAILED. 19 passed; 1 failed;\n"),
            tr_bash(3, ToolStatus::Error, "cargo test -p loom-core --test hub_autopilot", Some(101), "test hub_auto_case ... FAILED\ntest result: FAILED. 13 passed; 1 failed;\n"),
        ];
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert_eq!(collect_verification(&thread_dir, &outbox, &lib_art).failures.len(), 2);

        // Filtered `agent-cli test` on another module + `--lib` pass + different `--test` bin pass must keep both failures.
        tr.push(tr_user(2, "Run unrelated subset"));
        tr.push(tr_bash(4, ToolStatus::Ok, "./bin/agent-cli test -p loom-core --lib --filter artifacts::tests", Some(0), "ok=True\ncmd=cargo test -p loom-core --lib artifacts::tests\npassed=3\nfailed=0\n"));
        tr.push(tr_bash(5, ToolStatus::Ok, "./bin/agent-cli test -p loom-core --test hub_safety", Some(0), "ok=True\ncmd=cargo test -p loom-core --test hub_safety\npassed=8\nfailed=0\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let kept: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.test_name).collect();
        assert!(kept.iter().any(|n| n == "autopilot::tests::x"), "filtered agent-cli pass must NOT clear unrelated unit test: {kept:?}");
        assert!(kept.iter().any(|n| n == "hub_auto_case"), "different --test binary pass must NOT clear hub_autopilot failure: {kept:?}");

        // Plain `cargo test -p loom-core --lib` clears ONLY the `--lib` failure, NOT the `--test hub_autopilot` failure.
        tr.push(tr_bash(6, ToolStatus::Ok, "cargo test -p loom-core --lib", Some(0), "test result: ok. 20 passed; 0 failed;\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let after_lib: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.test_name).collect();
        assert_eq!(after_lib, vec!["hub_auto_case"], "--lib pass must NOT clear --test hub_autopilot failure");

        // Matching `--test hub_autopilot` pass clears the remaining failure.
        tr.push(tr_bash(7, ToolStatus::Ok, "./bin/agent-cli test -p loom-core --test hub_autopilot", Some(0), "ok=True\npassed=14\nfailed=0\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert!(collect_verification(&thread_dir, &outbox, &lib_art).failures.is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn non_resolving_cargo_flags_and_non_runner_commands_do_not_clear_failures() {
        let base = std::env::temp_dir().join(format!("loom-artifacts-nonres-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (thread_dir, outbox, lib_art) = (base.join("thread"), base.join("outbox"), base.join("lib_art"));
        for d in [&thread_dir, &outbox, &lib_art] {
            fs::create_dir_all(d).unwrap();
        }
        let tr_path = thread_dir.join("transcript.jsonl");
        let mut tr = vec![
            tr_user(1, "Run suites"),
            tr_bash(2, ToolStatus::Error, "cargo test -p loom-core", Some(101), "test auth::tests::rejects ... FAILED\ntest result: FAILED. 5 passed; 1 failed;\n"),
            tr_bash(3, ToolStatus::Error, "pytest", Some(1), "FAILED tests/test_cart.py::test_round - AssertionError: 1 == 2\n"),
            tr_bash(4, ToolStatus::Error, "npm test", Some(1), "FAIL src/cart.test.ts\n  ● Cart › coupon\n    Expected: 1\n    Received: 2\n"),
        ];
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert_eq!(collect_verification(&thread_dir, &outbox, &lib_art).failures.len(), 3);

        // Non-resolving cargo flags + non-runner file reads must NOT clear any failure.
        tr.push(tr_user(2, "Inspect configs and skip failing test"));
        tr.push(tr_bash(5, ToolStatus::Ok, "cargo test -p loom-core -- --skip auth::tests::rejects", Some(0), "test result: ok. 5 passed; 0 failed;\n"));
        tr.push(tr_bash(6, ToolStatus::Ok, "cargo test -p loom-core -- --ignored", Some(0), "test result: ok. 0 passed; 0 failed;\n"));
        tr.push(tr_bash(7, ToolStatus::Ok, "cargo test -p loom-core -- --list", Some(0), "auth::tests::rejects: test\n"));
        tr.push(tr_bash(8, ToolStatus::Ok, "cargo test -p loom-core --no-run", Some(0), "Finished test profile\n"));
        tr.push(tr_bash(9, ToolStatus::Ok, "cat pytest.ini", Some(0), "[pytest]\naddopts = -q\n"));
        tr.push(tr_bash(10, ToolStatus::Ok, "cat jest.config.js", Some(0), "module.exports = {};\n"));
        tr.push(tr_bash(11, ToolStatus::Ok, "grep PASS log.txt", Some(0), "PASS src/cart.test.ts\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let remaining: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.suite).collect();
        assert_eq!(remaining.len(), 3, "non-resolving commands must keep all 3 failures: {remaining:?}");

        // Real runner passes clear each respective suite.
        tr.push(tr_bash(12, ToolStatus::Ok, "cargo test -p loom-core", Some(0), "test result: ok. 6 passed; 0 failed;\n"));
        tr.push(tr_bash(13, ToolStatus::Ok, "pytest", Some(0), "=== 3 passed in 0.1s ===\n"));
        tr.push(tr_bash(14, ToolStatus::Ok, "npm test", Some(0), "PASS src/cart.test.ts\nTests: 2 passed, 2 total\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert!(collect_verification(&thread_dir, &outbox, &lib_art).failures.is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn shell_redirections_do_not_act_as_cargo_filters_when_clearing_failures() {
        let base = std::env::temp_dir().join(format!("loom-artifacts-redir-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (thread_dir, outbox, lib_art) = (base.join("thread"), base.join("outbox"), base.join("lib_art"));
        for d in [&thread_dir, &outbox, &lib_art] {
            fs::create_dir_all(d).unwrap();
        }
        let tr_path = thread_dir.join("transcript.jsonl");
        let mut tr = vec![
            tr_user(1, "Run tests"),
            tr_bash(2, ToolStatus::Error, "cargo test -p loom-core", Some(101), "test auth::tests::rejects ... FAILED\ntest result: FAILED. 5 passed; 1 failed;\n"),
        ];
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert_eq!(collect_verification(&thread_dir, &outbox, &lib_art).failures.len(), 1);

        // Passing rerun with `2>&1 | tail -20` must clear the earlier failure (not treat `2>&1` as a filter).
        tr.push(tr_user(2, "Fix and re-run with redirection"));
        tr.push(tr_bash(3, ToolStatus::Ok, "cargo test -p loom-core 2>&1 | tail -20", Some(0), "test result: ok. 6 passed; 0 failed;\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert!(collect_verification(&thread_dir, &outbox, &lib_art).failures.is_empty(), "2>&1 | tail -20 must clear failure");

        // Re-fail then clear with file redirection `> /tmp/out.log 2>&1` and input redirection `< /dev/null`.
        tr.push(tr_bash(4, ToolStatus::Error, "cargo test -p loom-core", Some(101), "test auth::tests::rejects ... FAILED\ntest result: FAILED. 5 passed; 1 failed;\n"));
        tr.push(tr_bash(5, ToolStatus::Ok, "cargo test -p loom-core > /tmp/out.log 2>&1 < /dev/null", Some(0), "test result: ok. 6 passed; 0 failed;\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert!(collect_verification(&thread_dir, &outbox, &lib_art).failures.is_empty(), "> /tmp/out.log 2>&1 < /dev/null must clear failure");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn unrecognised_narrowing_in_pytest_jest_and_cargo_does_not_clear_unrelated_failures() {
        let base = std::env::temp_dir().join(format!("loom-artifacts-narrow-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (thread_dir, outbox, lib_art) = (base.join("thread"), base.join("outbox"), base.join("lib_art"));
        for d in [&thread_dir, &outbox, &lib_art] {
            fs::create_dir_all(d).unwrap();
        }
        let tr_path = thread_dir.join("transcript.jsonl");
        let mut tr = vec![
            tr_user(1, "Run suites"),
            tr_bash(2, ToolStatus::Error, "cargo test -p loom-core", Some(101), "test auth::tests::rejects ... FAILED\ntest result: FAILED. 5 passed; 1 failed;\n"),
            tr_bash(3, ToolStatus::Error, "pytest", Some(1), "FAILED tests/integration/test_cart.py::test_round - AssertionError: 1 == 2\n"),
            tr_bash(4, ToolStatus::Error, "npm test", Some(1), "FAIL src/cart.test.ts\n  ● Cart › coupon\n    Expected: 1\n    Received: 2\n"),
        ];
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert_eq!(collect_verification(&thread_dir, &outbox, &lib_art).failures.len(), 3);

        tr.push(tr_user(2, "Run narrowed subsets"));
        for (n, cmd, out) in [
            (5, "pytest tests/unit", "=== 4 passed in 0.1s ===\n"),
            (6, "pytest --deselect tests/integration/test_cart.py::test_round", "=== 3 passed in 0.1s ===\n"),
            (7, "pytest --ignore=tests/integration/test_cart.py", "=== 3 passed in 0.1s ===\n"),
            (8, "pytest --lf", "=== 1 passed in 0.1s ===\n"),
            (9, "jest auth", "Tests: 2 passed, 2 total\n"),
            (10, "jest --testPathPattern auth", "Tests: 2 passed, 2 total\n"),
            (11, "vitest run src/auth", "Tests  2 passed (2)\n"),
            (12, "cargo test -p loom-core --bins", "test result: ok. 2 passed; 0 failed;\n"),
            (13, "cargo test -p loom-core --examples", "test result: ok. 1 passed; 0 failed;\n"),
            (14, "cargo test", "test result: ok. 5 passed; 0 failed;\n"),
        ] {
            tr.push(tr_bash(n, ToolStatus::Ok, cmd, Some(0), out));
        }
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let kept: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.suite).collect();
        assert_eq!(kept.len(), 3, "narrowed passes must keep all 3 unrelated failures: {kept:?}");

        // Full workspace/suite passes clear all 3.
        tr.push(tr_bash(15, ToolStatus::Ok, "cargo test --workspace", Some(0), "test result: ok. 10 passed; 0 failed;\n"));
        tr.push(tr_bash(16, ToolStatus::Ok, "pytest", Some(0), "=== 5 passed in 0.1s ===\n"));
        tr.push(tr_bash(17, ToolStatus::Ok, "npm test", Some(0), "Tests: 4 passed, 4 total\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert!(collect_verification(&thread_dir, &outbox, &lib_art).failures.is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn no_pkg_cargo_pass_clears_no_pkg_failure_including_cargo_check_rustc_error() {
        let base = std::env::temp_dir().join(format!("loom-artifacts-nopkg-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (thread_dir, outbox, lib_art) = (base.join("thread"), base.join("outbox"), base.join("lib_art"));
        for d in [&thread_dir, &outbox, &lib_art] {
            fs::create_dir_all(d).unwrap();
        }
        let tr_path = thread_dir.join("transcript.jsonl");
        let mut tr = vec![
            tr_user(1, "Check build"),
            tr_bash(
                2,
                ToolStatus::Error,
                "cargo check",
                Some(101),
                "error[E0308]: mismatched types\n  --> crates/loom-core/src/procs.rs:99:12\n   |\n99 |     let x: u32 = \"hi\";\n   |                  ^^^^ expected `u32`, found `&str`\n",
            ),
            tr_bash(
                3,
                ToolStatus::Error,
                "cargo test --workspace",
                Some(101),
                "test ws::tests::broken ... FAILED\ntest result: FAILED. 5 passed; 1 failed;\n",
            ),
        ];
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert_eq!(collect_verification(&thread_dir, &outbox, &lib_art).failures.len(), 2);

        // Passing `cargo check` (no `-p`) clears the no-`-p` `cargo check` rustc failure,
        // while keeping the `--workspace` failure intact.
        tr.push(tr_user(2, "Fix type error"));
        tr.push(tr_bash(4, ToolStatus::Ok, "cargo check", Some(0), "Finished `dev` profile [unoptimized + debuginfo] target(s)\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let remaining: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.test_name).collect();
        assert_eq!(remaining, vec!["ws::tests::broken"], "no-`-p` cargo check pass must clear no-`-p` rustc failure only");

        // Plain `cargo test` (no `-p`) must still NOT clear a `--workspace` failure.
        tr.push(tr_bash(5, ToolStatus::Ok, "cargo test", Some(0), "test result: ok. 5 passed; 0 failed;\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let still_kept: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.test_name).collect();
        assert_eq!(still_kept, vec!["ws::tests::broken"], "no-`-p` cargo test must not clear --workspace failure");

        // No-`-p` `cargo test` failing then passing clears itself.
        tr.push(tr_bash(6, ToolStatus::Error, "cargo test", Some(101), "test local::tests::flaky ... FAILED\ntest result: FAILED. 4 passed; 1 failed;\n"));
        tr.push(tr_bash(7, ToolStatus::Ok, "cargo test", Some(0), "test result: ok. 5 passed; 0 failed;\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let after_local: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.test_name).collect();
        assert_eq!(after_local, vec!["ws::tests::broken"], "no-`-p` cargo test pass must clear no-`-p` cargo test failure");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn exact_rerun_of_failing_command_clears_its_own_failure() {
        let base = std::env::temp_dir().join(format!("loom-artifacts-exact-rerun-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (thread_dir, outbox, lib_art) = (base.join("thread"), base.join("outbox"), base.join("lib_art"));
        for d in [&thread_dir, &outbox, &lib_art] {
            fs::create_dir_all(d).unwrap();
        }
        let tr_path = thread_dir.join("transcript.jsonl");
        let mut tr = vec![
            tr_user(1, "Run targeted gates and suites"),
            tr_bash(2, ToolStatus::Error, "./bin/agent-cli gate --changed 2>&1 | tail -30", Some(1), "test auth::tests::rejects ... FAILED
test result: FAILED. 5 passed; 1 failed;
"),
            tr_bash(3, ToolStatus::Error, "pytest tests/unit", Some(1), "FAILED tests/unit/test_cart.py::test_round - AssertionError: 1 == 2
"),
            tr_bash(4, ToolStatus::Error, "jest --testPathPattern auth", Some(1), "FAIL src/auth.test.ts
  ● Auth › rejects
    Expected: 401
    Received: 200
"),
        ];
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert_eq!(collect_verification(&thread_dir, &outbox, &lib_art).failures.len(), 3);

        // Sharing only the piped tail segment must NOT clear any failure.
        tr.push(tr_user(2, "Check unrelated piped output"));
        tr.push(tr_bash(5, ToolStatus::Ok, "echo ok 2>&1 | tail -30", Some(0), "ok
"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert_eq!(collect_verification(&thread_dir, &outbox, &lib_art).failures.len(), 3, "shared tail pipe must not clear failure");

        // Re-running the exact failing commands (even with different redirections/pipes) clears each failure.
        tr.push(tr_user(3, "Fix and re-run exact commands"));
        tr.push(tr_bash(6, ToolStatus::Ok, "./bin/agent-cli gate --changed", Some(0), "ok=True
pass=183
fail=0
"));
        tr.push(tr_bash(7, ToolStatus::Ok, "pytest tests/unit 2>&1 | tail -10", Some(0), "=== 4 passed in 0.1s ===
"));
        tr.push(tr_bash(8, ToolStatus::Ok, "jest --testPathPattern auth > /tmp/jest.log 2>&1", Some(0), "Tests: 2 passed, 2 total
"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert!(collect_verification(&thread_dir, &outbox, &lib_art).failures.is_empty(), "exact reruns must clear their own failures");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn explicit_ok_lines_respect_package_target_and_file_scope() {
        let base = std::env::temp_dir().join(format!("loom-artifacts-explicit-scope-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (thread_dir, outbox, lib_art) = (base.join("thread"), base.join("outbox"), base.join("lib_art"));
        for d in [&thread_dir, &outbox, &lib_art] {
            fs::create_dir_all(d).unwrap();
        }
        let tr_path = thread_dir.join("transcript.jsonl");
        let mut tr = vec![
            tr_user(1, "Run suites"),
            tr_bash(2, ToolStatus::Error, "cargo test -p loom-core", Some(101), "test tests::roundtrip ... FAILED\ntest result: FAILED. 5 passed; 1 failed;\n"),
            tr_bash(3, ToolStatus::Error, "cargo test -p loom-core --test hub_autopilot", Some(101), "test smoke ... FAILED\ntest result: FAILED. 3 passed; 1 failed;\n"),
            tr_bash(4, ToolStatus::Error, "npm test", Some(1), "FAIL src/cart.test.ts\n  ● applies coupon\n    at Object.<anonymous> (src/cart.test.ts:27:19)\n    Expected: 42\n    Received: 45\n"),
        ];
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert_eq!(collect_verification(&thread_dir, &outbox, &lib_art).failures.len(), 3);

        // Same-named passing tests in another package, another target binary, or another JS file must NOT clear failures.
        tr.push(tr_user(2, "Run unrelated packages/targets/files with colliding test names"));
        tr.push(tr_bash(5, ToolStatus::Ok, "cargo test -p loom-app", Some(0), "test tests::roundtrip ... ok\ntest result: ok. 1 passed; 0 failed;\n"));
        tr.push(tr_bash(6, ToolStatus::Ok, "cargo test -p loom-core --lib", Some(0), "test smoke ... ok\ntest result: ok. 1 passed; 0 failed;\n"));
        tr.push(tr_bash(7, ToolStatus::Ok, "jest src/auth.test.ts", Some(0), "PASS src/auth.test.ts\n  ✓ applies coupon\nTests: 1 passed, 1 total\n"));
        tr.push(tr_bash(8, ToolStatus::Ok, "jest --testPathPattern auth", Some(0), "  ✓ applies coupon\nTests: 1 passed, 1 total\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let kept: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.test_name).collect();
        assert_eq!(kept.len(), 3, "cross-package/target/file explicit passes must NOT clear failures: {kept:?}");

        // Matching package/target/file explicit passes DO clear each failure.
        tr.push(tr_user(3, "Run matching targets"));
        tr.push(tr_bash(9, ToolStatus::Ok, "cargo test -p loom-core tests::roundtrip", Some(0), "test tests::roundtrip ... ok\ntest result: ok. 1 passed; 0 failed;\n"));
        tr.push(tr_bash(10, ToolStatus::Ok, "cargo test -p loom-core --test hub_autopilot smoke", Some(0), "test smoke ... ok\ntest result: ok. 1 passed; 0 failed;\n"));
        tr.push(tr_bash(11, ToolStatus::Ok, "jest src/cart.test.ts -t \"applies coupon\"", Some(0), "  ✓ applies coupon\nTests: 1 passed, 1 total\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert!(collect_verification(&thread_dir, &outbox, &lib_art).failures.is_empty(), "matching scoped explicit passes must clear failures");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn failing_pipelines_and_cargo_exclude_or_exact_do_not_clear_unrelated_failures() {
        let base = std::env::temp_dir().join(format!("loom-artifacts-pipe-exclude-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (thread_dir, outbox, lib_art) = (base.join("thread"), base.join("outbox"), base.join("lib_art"));
        for d in [&thread_dir, &outbox, &lib_art] {
            fs::create_dir_all(d).unwrap();
        }
        let tr_path = thread_dir.join("transcript.jsonl");
        let mut tr = vec![
            tr_user(1, "Run checks and tests"),
            tr_bash(2, ToolStatus::Error, "cargo check -p loom-core", Some(101), "error[E0308]: mismatched types\n  --> crates/loom-core/src/procs.rs:99:12\n"),
            tr_bash(3, ToolStatus::Error, "cargo test -p loom-core", Some(101), "test foo::bar ... FAILED\ntest result: FAILED. 5 passed; 1 failed;\n"),
        ];
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert_eq!(collect_verification(&thread_dir, &outbox, &lib_art).failures.len(), 2);

        // 1. Piped commands without pipefail that exit 0 from head/grep MUST NOT clear failures.
        // 2. `--workspace --exclude loom-core` MUST NOT clear loom-core rustc errors.
        tr.push(tr_user(2, "Inspect errors through head/grep and run excluded/exact subsets"));
        tr.push(tr_bash(4, ToolStatus::Ok, "cargo check -p loom-core 2>&1 | head -40", Some(0), "error[E0308]: mismatched types\n  --> crates/loom-core/src/procs.rs:99:12\n"));
        tr.push(tr_bash(5, ToolStatus::Ok, "cargo test -p loom-core 2>&1 | grep -E '^test .*FAILED'", Some(0), "test foo::bar ... FAILED\n"));
        tr.push(tr_bash(6, ToolStatus::Ok, "cargo check --workspace --exclude loom-core", Some(0), "Finished `dev` profile target(s)\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let kept: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.test_name).collect();
        assert_eq!(kept.len(), 2, "piped failures and --exclude must keep both failures: {kept:?}");

        // 3. Clean piped summary (`Finished ...`) clears the rustc error; `foo -- --exact` MUST NOT clear `foo::bar`.
        tr.push(tr_bash(7, ToolStatus::Ok, "cargo check -p loom-core 2>&1 | tail -5", Some(0), "Finished `dev` profile [unoptimized + debuginfo] target(s)\n"));
        tr.push(tr_bash(8, ToolStatus::Ok, "cargo test -p loom-core foo -- --exact", Some(0), "test result: ok. 1 passed; 0 failed;\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let after_exact: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.test_name).collect();
        assert_eq!(after_exact, vec!["foo::bar"], "foo -- --exact must NOT clear foo::bar");

        // 4. Exact matching test name (`foo::bar -- --exact`) clears `foo::bar`.
        tr.push(tr_bash(9, ToolStatus::Ok, "cargo test -p loom-core foo::bar -- --exact", Some(0), "test foo::bar ... ok\ntest result: ok. 1 passed; 0 failed;\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert!(collect_verification(&thread_dir, &outbox, &lib_art).failures.is_empty(), "exact match must clear foo::bar");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn gate_multiline_env_and_only_clear_failures() {
        let base = std::env::temp_dir().join(format!("loom-artifacts-gate-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (thread_dir, outbox, lib_art) = (base.join("thread"), base.join("outbox"), base.join("lib_art"));
        for d in [&thread_dir, &outbox, &lib_art] {
            fs::create_dir_all(d).unwrap();
        }
        let tr_path = thread_dir.join("transcript.jsonl");

        // 1. Multiline `&& \` continuation before `./bin/agent-cli gate` clears prior failure.
        let mut tr = vec![
            tr_user(1, "Run gate"),
            tr_bash(2, ToolStatus::Error, "./bin/agent-cli gate", Some(1), "check=ALL.loom-core.lib ok=False detail=failed\n"),
            tr_bash(3, ToolStatus::Ok, "echo hi && \\\n  ./bin/agent-cli gate", Some(0), "ok=True\n"),
        ];
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert!(collect_verification(&thread_dir, &outbox, &lib_art).failures.is_empty(), "multiline && \\ gate must clear failure");

        // 2. `env -u ... ./bin/agent-cli gate` clears prior failure.
        tr.push(tr_bash(4, ToolStatus::Error, "./bin/agent-cli gate", Some(1), "check=ALL.loom-core.lib ok=False detail=failed\n"));
        tr.push(tr_bash(5, ToolStatus::Ok, "env -u GIT_CONFIG_GLOBAL -u GIT_CONFIG_NOSYSTEM ./bin/agent-cli gate", Some(0), "ok=True\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        assert!(collect_verification(&thread_dir, &outbox, &lib_art).failures.is_empty(), "env -u gate must clear failure");

        // 3. `./bin/agent-cli gate --only '^ALL\.loom-core\.lib$'` clears only matching check.
        tr.push(tr_bash(6, ToolStatus::Error, "./bin/agent-cli gate", Some(1), "check=ALL.loom-core.lib ok=False detail=failed\ncheck=ALL.loom-core.hub_safety ok=False detail=failed\n"));
        tr.push(tr_bash(7, ToolStatus::Ok, "./bin/agent-cli gate --only '^ALL\\.loom-core\\.lib$'", Some(0), "ok=True\n"));
        crate::store::write_rows(&tr_path, &tr).unwrap();
        let rem: Vec<String> = collect_verification(&thread_dir, &outbox, &lib_art).failures.into_iter().map(|f| f.test_name).collect();
        assert_eq!(rem, vec!["ALL.loom-core.hub_safety"], "gate --only must clear only matching failure");
        let _ = fs::remove_dir_all(&base);
    }
}
