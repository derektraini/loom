//! The coordinator's living plan: one plain-words Markdown document per project, which the
//! coordinator rewrites whole (`update_plan`) and the app draws as a document with progress,
//! "changes since you looked", and a live state beside each step that names a thread.
//!
//! Everything here is pure: the hub stores the text and its timestamp, the app parses it. The
//! grammar follows a mission plan (headings, `- [ ]` steps, prose), with Loom's `@t-0007`
//! thread links in place of task URLs.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// The longest plan the hub keeps, as for project instructions.
pub const PLAN_LIMIT: usize = 16_000;

/// User-initiated deterministic and coordinator-assisted operations on `plan.md`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum PlanOp {
    EditGoal(String),
    RefreshGoal,
    ToggleStep(String),
    AddStep(String),
    AddLooseThread { title: String, provenance: Option<String> },
    StartStep(String),
    PromoteLooseThread(String),
    ResolveLooseThread { step_id: String, reason: Option<String> },
    ScanLooseThreads,
    Restore { markdown: String, expected_revision: u64 },
}

/// When the hub last changed the plan, and how often it has. Loom's own clock, never the
/// coordinator's "Last updated" words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanMeta {
    /// Unix seconds; 0 = never written.
    pub updated_at: i64,
    pub revision: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanDocument {
    /// The first level-1 heading when nothing came before it. Parsed, not drawn: the sheet
    /// already names the project.
    pub title: Option<String>,
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    /// None for content before the first heading (it never folds and has no heading row).
    pub heading: Option<String>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Prose(String),
    Checklist(Vec<Step>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub done: bool,
    /// The step's words, after its label.
    pub text: String,
    /// A short leading label such as "Later" ("Later: shorter replies").
    pub label: Option<String>,
    /// Stable within one version of the plan: the text, with `#n` on the n-th repeat.
    pub id: String,
    /// The first thread the step names (`@t-0007`).
    pub thread: Option<String>,
    /// Optional provenance tail (`| <provenance>`) on `## Loose threads` items.
    pub provenance: Option<String>,
}

impl Step {
    /// What "seen" remembers: the step and whether it was done.
    pub fn seen_key(&self) -> String { format!("{}|{}", if self.done { "x" } else { "o" }, self.id) }
    /// Whether this step carries the `"Later"` label (`Later: ...`).
    pub fn is_later(&self) -> bool { self.label.as_deref().is_some_and(|l| l.eq_ignore_ascii_case("later")) }
    /// Completed steps always count; open `"Later"` ideas do not.
    pub fn counts_in_progress(&self) -> bool { self.done || !self.is_later() }
    /// The words to show: the part before a trailing " — @t-0007", else the whole text.
    pub fn shown_text(&self) -> &str {
        match (&self.thread, self.text.rfind(" — ")) {
            (Some(t), Some(i)) if self.text[i..].contains(&format!("@{t}")) => self.text[..i].trim_end(),
            _ => &self.text,
        }
    }
}

impl Section {
    pub fn is_goal(&self) -> bool { self.heading.as_deref().is_some_and(|h| h.eq_ignore_ascii_case("goal")) }
    pub fn is_todo(&self) -> bool { self.heading.as_deref().is_some_and(|h| h.eq_ignore_ascii_case("to do") || h.eq_ignore_ascii_case("todo")) }
    pub fn is_loose_threads(&self) -> bool { self.heading.as_deref().is_some_and(|h| h.eq_ignore_ascii_case("loose threads")) }
    pub fn is_done(&self) -> bool { self.heading.as_deref().is_some_and(|h| h.eq_ignore_ascii_case("done")) }
    pub fn is_decisions(&self) -> bool { self.heading.as_deref().is_some_and(|h| h.eq_ignore_ascii_case("decisions")) }

    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        self.blocks.iter().flat_map(|b| match b { Block::Checklist(s) => s.as_slice(), Block::Prose(_) => &[] })
    }

    fn prose_lines(&self) -> impl Iterator<Item = &str> {
        self.blocks.iter().flat_map(|b| match b { Block::Prose(p) => p.lines().collect::<Vec<_>>(), Block::Checklist(_) => Vec::new() })
    }

    /// The number after the heading: its steps, else its bulleted prose lines, else none.
    pub fn count(&self) -> Option<usize> {
        let steps = self.steps().count();
        if steps > 0 { return Some(steps); }
        let bullets = self.prose_lines().filter(|l| is_bullet(l)).count();
        (bullets > 0).then_some(bullets)
    }

    /// Whether the section starts folded: `Goal`, `Decisions`, and any all-done `Done` or
    /// checklist section (or long prose-only section) fold by default unless changed since last look.
    pub fn folds_by_default(&self) -> bool {
        let Some(h) = &self.heading else { return false };
        if h.eq_ignore_ascii_case("to do") || h.eq_ignore_ascii_case("todo") || h.eq_ignore_ascii_case("loose threads") { return false; }
        if h.eq_ignore_ascii_case("goal") || h.eq_ignore_ascii_case("decisions") { return true; }
        let (n, done) = self.steps().fold((0, 0), |(n, d), s| (n + 1, d + usize::from(s.done)));
        if h.eq_ignore_ascii_case("done") || n > 0 { return n == done; }
        self.prose_lines().filter(|l| !l.trim().is_empty()).count() > 8
    }
}

fn is_bullet(line: &str) -> bool {
    let l = line.trim_start();
    l.starts_with("- ") || l.starts_with("* ") || l.starts_with("+ ")
}

/// `- [ ] text`, `* [x] text`, `+ [X] text` → (done, text).
fn parse_step(line: &str) -> Option<(bool, &str)> {
    let rest = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).or_else(|| line.strip_prefix("+ "))?;
    let (done, rest) = if let Some(r) = rest.strip_prefix("[ ] ") {
        (false, r)
    } else {
        let r = rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] "))?;
        (true, r)
    };
    let text = rest.trim();
    (!text.is_empty()).then_some((done, text))
}

/// Split an optional `| <provenance>` tail on a `## Loose threads` item.
fn split_provenance(text: &str) -> (&str, Option<String>) {
    if let Some((head, tail)) = text.split_once('|') {
        let h = head.trim();
        let t = tail.trim();
        if !h.is_empty() && !t.is_empty() {
            return (h, Some(t.to_owned()));
        }
    }
    (text, None)
}

struct ParsedStep {
    done: bool,
    label: Option<String>,
    text: String,
    id: String,
    provenance: Option<String>,
}

/// Compute parsed step fields and stable repeat-counted `id` for a checklist line using the same
/// repeat counter as [`PlanDocument::parse`].
fn parse_step_with_id(line: &str, in_loose: bool, repeats: &mut BTreeMap<String, usize>) -> Option<ParsedStep> {
    let (done, raw) = parse_step(line)?;
    let (body, provenance) = if in_loose { split_provenance(raw) } else { (raw, None) };
    let (label, text) = match split_label(body) {
        Some((l, t)) => (Some(l), t),
        None => (None, body.to_owned()),
    };
    let n = repeats.entry(text.clone()).or_insert(0);
    let id = if *n == 0 { text.clone() } else { format!("{text}#{n}") };
    *n += 1;
    Some(ParsedStep { done, label, text, id, provenance })
}

/// "Later: shorter replies" → ("Later", "Shorter replies"). The head is one or two capitalised
/// words of letters, at most 16 characters, and something must follow the colon.
pub fn split_label(text: &str) -> Option<(String, String)> {
    let (head, rest) = text.split_once(':')?;
    let rest = rest.trim();
    let words = head.split_whitespace().count();
    let ok = (1..=2).contains(&words)
        && head.chars().count() <= 16
        && head.chars().next().is_some_and(char::is_uppercase)
        && head.chars().all(|c| c.is_alphabetic() || c == ' ')
        && !rest.is_empty();
    if !ok {
        return None;
    }
    let mut chars = rest.chars();
    let first = chars.next()?;
    Some((head.trim().to_owned(), first.to_uppercase().chain(chars).collect()))
}

/// The first `@t-…` thread id in a text.
pub fn first_thread(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(i) = text[from..].find("@t-") {
        let start = from + i + 1;
        let mut end = start + 2;
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric()) {
            end += 1;
        }
        let before_ok = from + i == 0 || !bytes[from + i - 1].is_ascii_alphanumeric();
        if end > start + 2 && before_ok {
            return Some(text[start..end].to_owned());
        }
        from = start;
    }
    None
}

fn is_last_updated(line: &str) -> bool {
    line.trim_matches(|c| c == '*' || c == '_' || c == ' ').to_ascii_lowercase().starts_with("last updated")
}

/// The plan as the hub stores it: trimmed, without the coordinator's own "Last updated" lines
/// outside code (the hub's stamp replaces them).
pub fn normalize(markdown: &str) -> String {
    let mut in_fence = false;
    let mut out: Vec<&str> = Vec::new();
    for raw in markdown.lines() {
        let line = raw.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            in_fence = !in_fence;
        } else if !in_fence && is_last_updated(line) {
            continue;
        }
        out.push(raw.trim_end());
    }
    out.join("\n").trim().to_owned()
}

fn heading(line: &str) -> Option<(usize, String)> {
    let level = line.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&level) || !line[level..].starts_with(' ') {
        return None;
    }
    let text = line[level..].trim_matches(|c| c == ' ' || c == '#').to_owned();
    (!text.is_empty()).then_some((level, text))
}

fn flush_prose(prose: &mut Vec<&str>, cur: &mut Section) {
    let text = prose.join("\n").trim().to_owned();
    prose.clear();
    if !text.is_empty() {
        cur.blocks.push(Block::Prose(text));
    }
}

fn flush_list(list: &mut Option<Vec<Step>>, cur: &mut Section) {
    if let Some(steps) = list.take().filter(|s| !s.is_empty()) {
        cur.blocks.push(Block::Checklist(steps));
    }
}

impl PlanDocument {
    pub fn parse(markdown: &str) -> PlanDocument {
        let mut doc = PlanDocument::default();
        let mut cur = Section::default();
        let mut prose: Vec<&str> = Vec::new();
        let mut list: Option<Vec<Step>> = None;
        let mut in_fence = false;
        let mut repeats: BTreeMap<String, usize> = BTreeMap::new();
        let mut anything = false;

        for raw in markdown.lines() {
            let line = raw.trim_matches(|c| c == ' ' || c == '\t');
            if line.starts_with("```") || line.starts_with("~~~") {
                in_fence = !in_fence;
                flush_list(&mut list, &mut cur);
                prose.push(raw);
                anything = true;
                continue;
            }
            if in_fence {
                prose.push(raw);
                continue;
            }
            if is_last_updated(line) {
                continue;
            }
            if let Some((level, text)) = heading(line) {
                if level == 1 && doc.title.is_none() && !anything && doc.sections.is_empty() {
                    doc.title = Some(text);
                    continue;
                }
                flush_list(&mut list, &mut cur);
                flush_prose(&mut prose, &mut cur);
                if cur.heading.is_some() || !cur.blocks.is_empty() {
                    doc.sections.push(std::mem::take(&mut cur));
                }
                cur.heading = Some(text);
                anything = true;
                continue;
            }
            if let Some(p) = parse_step_with_id(line, cur.is_loose_threads(), &mut repeats) {
                flush_prose(&mut prose, &mut cur);
                let thread = first_thread(&p.text);
                list.get_or_insert_with(Vec::new).push(Step { done: p.done, text: p.text, label: p.label, id: p.id, thread, provenance: p.provenance });
                anything = true;
                continue;
            }
            if line.is_empty() {
                if list.is_none() {
                    prose.push(raw);
                }
                continue;
            }
            flush_list(&mut list, &mut cur);
            prose.push(raw);
            anything = true;
        }
        flush_list(&mut list, &mut cur);
        flush_prose(&mut prose, &mut cur);
        if cur.heading.is_some() || !cur.blocks.is_empty() {
            doc.sections.push(cur);
        }
        doc
    }

    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        self.sections.iter().flat_map(Section::steps)
    }

    /// (done, total) across planned sections. Completed steps always count (even if originally
    /// labelled `"Later"`), while open ideas marked `"Later"` and items under `## Loose threads`
    /// are not planned work yet, so they do not count.
    pub fn progress(&self) -> (usize, usize) {
        self.sections
            .iter()
            .filter(|sec| !sec.is_loose_threads())
            .flat_map(Section::steps)
            .filter(|s| s.counts_in_progress())
            .fold((0, 0), |(d, n), s| (d + usize::from(s.done), n + 1))
    }

    /// The plain prose under `## Goal`, if present.
    pub fn goal_text(&self) -> Option<String> {
        let sec = self.sections.iter().find(|s| s.is_goal())?;
        let parts: Vec<&str> = sec
            .blocks
            .iter()
            .filter_map(|b| {
                if let Block::Prose(p) = b && !p.trim().is_empty() {
                    Some(p.trim())
                } else {
                    None
                }
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    /// Stable hash key for the `## Goal` prose (`g|<16 hex>`), stored alongside step keys in
    /// `seen_keys` so Goal edits since the user last looked unfold `## Goal`.
    pub fn goal_seen_key(&self) -> Option<String> {
        use sha2::{Digest, Sha256};
        let goal = self.goal_text()?;
        let digest = Sha256::digest(goal.as_bytes());
        let mut hex = String::with_capacity(18);
        hex.push_str("g|");
        for b in &digest[..8] {
            let _ = std::fmt::Write::write_fmt(&mut hex, format_args!("{b:02x}"));
        }
        Some(hex)
    }

    /// Every step's seen key plus the Goal hash key (when present), for the "since you looked" store.
    pub fn seen_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.steps().map(Step::seen_key).collect();
        if let Some(g) = self.goal_seen_key() {
            keys.push(g);
        }
        keys.sort();
        keys
    }

    /// What each thread got done, in the plan's words: the step that names it (a done step
    /// beats an open one; among equals the first wins), cut to its first sentence.
    pub fn outcomes(&self) -> BTreeMap<String, String> {
        let mut best: BTreeMap<String, (bool, String)> = BTreeMap::new();
        for s in self.steps() {
            let Some(t) = &s.thread else { continue };
            let Some(line) = first_sentence(s.shown_text()) else { continue };
            match best.get(t) {
                Some((done, _)) if *done || !s.done => {}
                _ => {
                    best.insert(t.clone(), (s.done, line));
                }
            }
        }
        best.into_iter().map(|(t, (_, l))| (t, l)).collect()
    }
}

/// What changed since the user last looked at a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    New,
    DoneSinceLooked,
}

impl Mark {
    pub fn words(self) -> &'static str {
        match self {
            Mark::New => "New",
            Mark::DoneSinceLooked => "Done since you looked",
        }
    }
}

/// One mark per step (in `doc.steps()` order) against what the user saw last. A first look
/// (`seen` is None) marks nothing.
pub fn marks(doc: &PlanDocument, seen: Option<&HashSet<String>>) -> Vec<Option<Mark>> {
    let Some(seen) = seen else { return doc.steps().map(|_| None).collect() };
    doc.steps()
        .map(|s| {
            if seen.contains(&s.seen_key()) {
                None
            } else if s.done && seen.contains(&format!("o|{}", s.id)) {
                Some(Mark::DoneSinceLooked)
            } else {
                Some(Mark::New)
            }
        })
        .collect()
}

/// Whether `## Goal` prose changed since the user last looked (`seen`). A first look (`None`) or a
/// legacy saved baseline with no `g|…` entry returns `false` so upgrading never pops Goal open.
pub fn goal_changed(doc: &PlanDocument, seen: Option<&HashSet<String>>) -> bool {
    let Some(seen) = seen else { return false };
    let Some(cur) = doc.goal_seen_key() else { return false };
    seen.iter().any(|k| k.starts_with("g|")) && !seen.contains(&cur)
}

/// "Updated 12 minutes ago · 2 changes since you looked". None before the plan is written.
pub fn freshness(meta: PlanMeta, now: i64, changes: usize) -> Option<String> {
    if meta.updated_at <= 0 {
        return None;
    }
    let minutes = (now - meta.updated_at).max(0) / 60;
    let age = match minutes {
        0 => "just now".to_owned(),
        1 => "1 minute ago".to_owned(),
        2..=59 => format!("{minutes} minutes ago"),
        60..=119 => "1 hour ago".to_owned(),
        120..=1439 => format!("{} hours ago", minutes / 60),
        1440..=2879 => "yesterday".to_owned(),
        _ => format!("{} days ago", minutes / 1440),
    };
    let change = match changes {
        0 => String::new(),
        1 => " · 1 change since you looked".to_owned(),
        n => format!(" · {n} changes since you looked"),
    };
    Some(format!("Updated {age}{change}"))
}

/// A commit hash: 7 to 40 hex characters with at least one digit (so "facade" is a word).
fn is_hash(word: &str) -> bool {
    let w = word.trim_matches(|c: char| c == '(' || c == ')' || c == ',' || c == '.');
    (7..=40).contains(&w.len()) && w.chars().all(|c| c.is_ascii_hexdigit()) && w.chars().any(|c| c.is_ascii_digit())
}

/// The first sentence of a plan step or a report, in plain words: links become their words,
/// Markdown emphasis and code marks go, commit hashes go (with "as", "at", "in", "on", "to",
/// "is" or "commit" before them), and it is cut at 90 characters on a word.
pub fn first_sentence(text: &str) -> Option<String> {
    // [words](url) → words
    let mut s = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        match after.find("](").and_then(|close| after[close + 2..].find(')').map(|end| (close, close + 2 + end))) {
            Some((close, end)) => {
                s.push_str(&rest[..open]);
                s.push_str(&after[..close]);
                rest = &after[end + 1..];
            }
            None => {
                s.push_str(&rest[..open + 1]);
                rest = after;
            }
        }
    }
    s.push_str(rest);
    let s = s.replace("**", "").replace("__", "").replace('`', "");
    // Drop hashes, and a joining word before each.
    let mut words: Vec<String> = Vec::new();
    for w in s.split_whitespace() {
        if is_hash(w) {
            while words.last().is_some_and(|p| ["as", "at", "in", "on", "to", "is", "commit"].contains(&p.to_ascii_lowercase().as_str())) {
                words.pop();
            }
            // Keep a sentence end the hash carried ("as 66192548a." → ".").
            if let (Some(mark), Some(last)) = (w.chars().last().filter(|c| matches!(c, '.' | ',')), words.last_mut()) {
                last.push(mark);
            }
            continue;
        }
        words.push(w.to_owned());
    }
    let s = words.join(" ");
    // Cut after the first sentence end followed by a space or the end.
    let chars: Vec<char> = s.chars().collect();
    let mut end = chars.len();
    for (i, c) in chars.iter().enumerate() {
        if matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|n| n.is_whitespace()) {
            end = i + 1;
            break;
        }
    }
    let mut out: String = chars[..end].iter().collect();
    if out.chars().count() > 90 {
        let cut: String = out.chars().take(90).collect();
        let cut = match cut.rfind(' ') {
            Some(i) => cut[..i].to_owned(),
            None => cut,
        };
        out = format!("{}…", cut.trim_end_matches([' ', ',', ';', ':', '—', '-']));
    }
    let out = out.trim().to_owned();
    (!out.is_empty()).then_some(out)
}

/// Mark any open checklist item referencing `@<tid>` as done (`- [x]`) and move it under
/// `## Done`. Returns `None` when the plan already has no open item for `tid` (or if the result
/// would exceed `PLAN_LIMIT`).
pub fn mark_thread_done(markdown: &str, tid: &str) -> Option<String> {
    let tid = tid.trim();
    if tid.is_empty() || markdown.trim().is_empty() {
        return None;
    }
    let mut in_fence = false;
    let mut kept: Vec<String> = Vec::new();
    let mut moved: Vec<String> = Vec::new();

    for raw in markdown.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            kept.push(raw.to_owned());
            continue;
        }
        if !in_fence
            && let Some((false, text)) = parse_step(trimmed)
            && first_thread(text).as_deref() == Some(tid)
        {
            moved.push(format!("- [x] {text}"));
            continue;
        }
        kept.push(raw.to_owned());
    }

    if moved.is_empty() {
        return None;
    }

    // Insert newly completed items at the top of `## Done` (creating it before `## Decisions`
    // or at the end when missing).
    let done_idx = kept.iter().position(|l| {
        heading(l.trim()).is_some_and(|(lvl, h)| lvl == 2 && h.eq_ignore_ascii_case("done"))
    });
    if let Some(idx) = done_idx {
        let mut insert_at = idx + 1;
        while insert_at < kept.len() && kept[insert_at].trim().is_empty() {
            insert_at += 1;
        }
        for (offset, item) in moved.into_iter().enumerate() {
            kept.insert(insert_at + offset, item);
        }
    } else {
        let decisions_idx = kept.iter().position(|l| {
            heading(l.trim()).is_some_and(|(lvl, h)| lvl == 2 && h.eq_ignore_ascii_case("decisions"))
        });
        let mut block = Vec::with_capacity(moved.len() + 3);
        block.push(String::new());
        block.push("## Done".to_owned());
        block.extend(moved);
        block.push(String::new());
        if let Some(idx) = decisions_idx {
            for (offset, line) in block.into_iter().enumerate() {
                kept.insert(idx + offset, line);
            }
        } else {
            kept.extend(block);
        }
    }

    let updated = normalize(&kept.join("\n"));
    (updated.chars().count() <= PLAN_LIMIT && updated != normalize(markdown)).then_some(updated)
}

/// Find the line index of a level-2 heading matching `name` (case-insensitive) outside code fences.
fn find_h2(lines: &[String], name: &str) -> Option<usize> {
    let mut in_fence = false;
    for (i, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence && heading(trimmed).is_some_and(|(lvl, h)| lvl == 2 && h.eq_ignore_ascii_case(name)) {
            return Some(i);
        }
    }
    None
}

/// End index (exclusive) of the section starting at `start_idx` (just before the next heading
/// outside code fences, or `lines.len()`).
fn section_end(lines: &[String], start_idx: usize) -> usize {
    let mut in_fence = false;
    for (i, raw) in lines.iter().enumerate().skip(start_idx + 1) {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence && heading(trimmed).is_some() {
            return i;
        }
    }
    lines.len()
}

fn finalize_mutation(markdown: &str, lines: &[String]) -> Option<String> {
    let updated = normalize(&lines.join("\n"));
    (updated.chars().count() <= PLAN_LIMIT && updated != normalize(markdown)).then_some(updated)
}

/// Insert `items` at the top of `## <heading_name>`, or create the section before the first
/// matching anchor in `before_anchors` (else at the end).
fn insert_at_section_top(lines: &mut Vec<String>, heading_name: &str, items: Vec<String>, before_anchors: &[&str]) {
    if let Some(idx) = find_h2(lines, heading_name) {
        let mut insert_at = idx + 1;
        while insert_at < lines.len() && lines[insert_at].trim().is_empty() {
            insert_at += 1;
        }
        for (offset, item) in items.into_iter().enumerate() {
            lines.insert(insert_at + offset, item);
        }
        return;
    }
    let anchor = before_anchors.iter().find_map(|name| find_h2(lines, name));
    let mut block = Vec::with_capacity(items.len() + 3);
    if anchor.is_some() || !lines.is_empty() {
        block.push(String::new());
    }
    block.push(format!("## {heading_name}"));
    block.push(String::new());
    block.extend(items);
    if anchor.is_some() {
        block.push(String::new());
    }
    if let Some(idx) = anchor {
        for (offset, line) in block.into_iter().enumerate() {
            lines.insert(idx + offset, line);
        }
    } else {
        lines.extend(block);
    }
}

/// Append `item` at the end of `## <heading_name>` (before trailing blank lines), or create the
/// section before the first matching anchor in `before_anchors` (else at the end).
fn append_to_section(lines: &mut Vec<String>, heading_name: &str, item: String, before_anchors: &[&str]) {
    if let Some(idx) = find_h2(lines, heading_name) {
        let end = section_end(lines, idx);
        let mut insert_at = end;
        while insert_at > idx + 1 && lines[insert_at - 1].trim().is_empty() {
            insert_at -= 1;
        }
        lines.insert(insert_at, item);
        return;
    }
    insert_at_section_top(lines, heading_name, vec![item], before_anchors);
}

/// Replace the prose under `## Goal` (or create `## Goal` at the top when missing).
pub fn set_goal(markdown: &str, goal: &str) -> Option<String> {
    let goal = goal.trim();
    if goal.is_empty() {
        return None;
    }
    let mut lines: Vec<String> = if markdown.trim().is_empty() { Vec::new() } else { markdown.lines().map(str::to_owned).collect() };
    let goal_lines: Vec<String> = goal.lines().map(|l| l.trim_end().to_owned()).collect();
    if let Some(idx) = find_h2(&lines, "goal") {
        let end = section_end(&lines, idx);
        let mut replacement = Vec::with_capacity(goal_lines.len() + 2);
        replacement.push(String::new());
        replacement.extend(goal_lines);
        if end < lines.len() {
            replacement.push(String::new());
        }
        lines.splice(idx + 1..end, replacement);
    } else {
        // Place `## Goal` after a leading level-1 title if one exists, else at the top.
        let insert_at = if lines.first().is_some_and(|l| heading(l.trim()).is_some_and(|(lvl, _)| lvl == 1)) { 1 } else { 0 };
        let mut block = Vec::with_capacity(goal_lines.len() + 4);
        if insert_at > 0 {
            block.push(String::new());
        }
        block.push("## Goal".to_owned());
        block.push(String::new());
        block.extend(goal_lines);
        if insert_at < lines.len() {
            block.push(String::new());
        }
        for (offset, line) in block.into_iter().enumerate() {
            lines.insert(insert_at + offset, line);
        }
    }
    finalize_mutation(markdown, &lines)
}

/// Toggle a checklist step by `step_id`: an open step becomes `- [x]` at the top of `## Done`,
/// and a done step becomes `- [ ]` at the top of `## To do`.
pub fn toggle_step(markdown: &str, step_id: &str) -> Option<String> {
    if step_id.is_empty() || markdown.trim().is_empty() {
        return None;
    }
    let mut in_fence = false;
    let mut in_loose = false;
    let mut repeats: BTreeMap<String, usize> = BTreeMap::new();
    let mut kept: Vec<String> = Vec::new();
    let mut toggled: Option<(bool, String)> = None;

    for raw in markdown.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            kept.push(raw.to_owned());
            continue;
        }
        if !in_fence {
            if let Some((_, h)) = heading(trimmed) {
                in_loose = h.eq_ignore_ascii_case("loose threads");
                kept.push(raw.to_owned());
                continue;
            }
            if toggled.is_none()
                && let Some(p) = parse_step_with_id(trimmed, in_loose, &mut repeats)
                && p.id == step_id
                && let Some((_, body)) = parse_step(trimmed)
            {
                toggled = Some((!p.done, body.to_owned()));
                continue;
            }
        }
        kept.push(raw.to_owned());
    }

    let (now_done, body) = toggled?;
    if now_done {
        insert_at_section_top(&mut kept, "Done", vec![format!("- [x] {body}")], &["Decisions"]);
    } else {
        insert_at_section_top(&mut kept, "To do", vec![format!("- [ ] {body}")], &["Loose threads", "Done", "Decisions"]);
    }
    finalize_mutation(markdown, &kept)
}

/// Append a new `- [ ] <text>` step to `## To do` (creating `## To do` when missing).
pub fn add_step(markdown: &str, text: &str) -> Option<String> {
    let clean: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return None;
    }
    let mut lines: Vec<String> = if markdown.trim().is_empty() { Vec::new() } else { markdown.lines().map(str::to_owned).collect() };
    append_to_section(&mut lines, "To do", format!("- [ ] {clean}"), &["Loose threads", "Done", "Decisions"]);
    finalize_mutation(markdown, &lines)
}

/// Attach ` — @<tid>` to the step matching `step_id` when it does not already name a thread.
pub fn link_step_thread(markdown: &str, step_id: &str, tid: &str) -> Option<String> {
    let tid = tid.trim();
    if step_id.is_empty() || tid.is_empty() || markdown.trim().is_empty() {
        return None;
    }
    let mut in_fence = false;
    let mut in_loose = false;
    let mut repeats: BTreeMap<String, usize> = BTreeMap::new();
    let mut out: Vec<String> = Vec::new();
    let mut linked = false;

    for raw in markdown.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            out.push(raw.to_owned());
            continue;
        }
        if !in_fence {
            if let Some((_, h)) = heading(trimmed) {
                in_loose = h.eq_ignore_ascii_case("loose threads");
                out.push(raw.to_owned());
                continue;
            }
            if !linked
                && let Some(p) = parse_step_with_id(trimmed, in_loose, &mut repeats)
                && p.id == step_id
            {
                if first_thread(&p.text).is_some() {
                    return None;
                }
                if let Some((_, body)) = parse_step(trimmed) {
                    let box_str = if p.done { "[x]" } else { "[ ]" };
                    out.push(format!("- {box_str} {body} — @{tid}"));
                    linked = true;
                    continue;
                }
            }
        }
        out.push(raw.to_owned());
    }

    linked.then(|| finalize_mutation(markdown, &out)).flatten()
}

fn remove_loose_thread(markdown: &str, step_id: &str) -> Option<(Vec<String>, String)> {
    if step_id.is_empty() || markdown.trim().is_empty() {
        return None;
    }
    let (mut in_fence, mut in_loose, mut repeats, mut kept, mut found) = (false, false, BTreeMap::new(), Vec::new(), None);
    for raw in markdown.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
        } else if !in_fence {
            if let Some((_, h)) = heading(trimmed) {
                in_loose = h.eq_ignore_ascii_case("loose threads");
            } else if let Some(p) = parse_step_with_id(trimmed, in_loose, &mut repeats) && in_loose && found.is_none() && p.id == step_id {
                found = Some(p.text);
                continue;
            }
        }
        kept.push(raw.to_owned());
    }
    Some((kept, found?))
}

/// Remove the item matching `step_id` from `## Loose threads` and append it to `## To do`
/// (stripping any `| <provenance>` tail).
pub fn promote_loose_thread(markdown: &str, step_id: &str) -> Option<String> {
    let (mut kept, title) = remove_loose_thread(markdown, step_id)?;
    append_to_section(&mut kept, "To do", format!("- [ ] {title}"), &["Loose threads", "Done", "Decisions"]);
    finalize_mutation(markdown, &kept)
}

/// Remove the item matching `step_id` from `## Loose threads` and log a `- Won't do: …` line
/// under `## Decisions` so the Coordinator never re-surfaces it.
pub fn resolve_loose_thread(markdown: &str, step_id: &str, reason: Option<&str>) -> Option<String> {
    let (mut kept, title) = remove_loose_thread(markdown, step_id)?;
    let entry = match reason.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => format!("- Won't do: {} ({r}).", title.trim_end_matches('.')),
        None => format!("- Won't do: {}.", title.trim_end_matches('.')),
    };
    insert_at_section_top(&mut kept, "Decisions", vec![entry], &[]);
    finalize_mutation(markdown, &kept)
}

/// Insert a recalled idea at the top of `## Loose threads` (creating the section before `## Done`
/// or `## Decisions` when missing).
pub fn add_loose_thread(markdown: &str, title: &str, provenance: Option<&str>) -> Option<String> {
    let clean_title: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean_title.is_empty() {
        return None;
    }
    let clean_prov = provenance.map(|p| p.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|p| !p.is_empty());
    let item = match clean_prov {
        Some(p) => format!("- [ ] {clean_title} | {p}"),
        None => format!("- [ ] {clean_title}"),
    };
    let mut lines: Vec<String> = if markdown.trim().is_empty() { Vec::new() } else { markdown.lines().map(str::to_owned).collect() };
    insert_at_section_top(&mut lines, "Loose threads", vec![item], &["Done", "Decisions"]);
    finalize_mutation(markdown, &lines)
}

/// Stop words and generic action verbs ignored when comparing loose-thread topics.
const TOPIC_STOP_WORDS: &str = " a about add adding adopt adopting all already also an and any are as asked at be build building by can could create creating design designing do evaluate evaluating explore exploring fix fixing for from get how implement implementing improve improving in into investigate investigating is it make making more new no not of on once or over phase prototype prototyping research researching set should showing so some that the this time to update updating use user using via when with work would ";

fn normalize_topic(text: &str) -> String {
    text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_ascii_lowercase).collect::<Vec<_>>().join(" ")
}

fn topic_tokens(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 2)
        .map(str::to_ascii_lowercase)
        .filter(|w| !TOPIC_STOP_WORDS.contains(&format!(" {w} ")))
        .map(|w| if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") && !w.ends_with("us") && !w.ends_with("is") { w[..w.len() - 1].to_owned() } else { w })
        .collect()
}

/// Extract all `t-NNNN` thread IDs mentioned in `text` (with or without a leading `@`).
pub fn mentioned_threads(text: &str) -> Vec<String> {
    let (bytes, mut out, mut from) = (text.as_bytes(), Vec::new(), 0);
    while let Some(i) = text[from..].find("t-") {
        let start = from + i;
        let mut end = start + 2;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        let ok = (start == 0 || !bytes[start - 1].is_ascii_alphanumeric()) && (end == bytes.len() || !bytes[end].is_ascii_alphanumeric()) && end > start + 2;
        if ok && !out.iter().any(|x| x == &text[start..end]) {
            out.push(text[start..end].to_owned());
        }
        from = start + 2;
    }
    out
}

/// True when two short topic titles refer to the same underlying work item or idea.
pub fn topics_overlap(a: &str, b: &str) -> bool {
    let (na, nb) = (normalize_topic(a), normalize_topic(b));
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    let (min_n, max_n) = (na.len().min(nb.len()), na.len().max(nb.len()));
    if na == nb || (min_n >= 8 && min_n * 2 >= max_n && (nb.contains(&na) || na.contains(&nb))) {
        return true;
    }
    let (ta, tb) = (topic_tokens(a), topic_tokens(b));
    let (min_len, max_len, shared) = (ta.len().min(tb.len()), ta.len().max(tb.len()), ta.intersection(&tb).count());
    min_len > 0 && ((shared >= 3 && shared * 5 >= min_len * 3 && shared * 2 >= max_len) || (shared >= 2 && shared == min_len && max_len <= min_len + 1))
}

fn plan_entries(doc: &PlanDocument, include_loose: bool) -> Vec<String> {
    let mut entries = Vec::new();
    for sec in doc.sections.iter().filter(|s| include_loose || !s.is_loose_threads()) {
        for step in sec.steps() {
            entries.push(step.shown_text().to_owned());
            if step.text != step.shown_text() { entries.push(step.text.clone()); }
        }
        if sec.is_decisions() || sec.is_done() {
            for line in sec.prose_lines() {
                let s = line.trim().trim_start_matches(['-', '*', '+']).trim();
                let s = ["Won't do:", "won't do:", "Wont do:", "Decided:", "decided:"].iter().find_map(|p| s.strip_prefix(p)).map_or(s, str::trim);
                if !s.is_empty() { entries.push(s.to_owned()); }
            }
        }
    }
    entries
}

/// True when a candidate loose thread is already covered by an existing project thread (active,
/// queued, or completed, including research/prototype threads) or by an existing `plan.md` entry.
pub fn is_loose_thread_already_tracked(markdown: &str, title: &str, provenance: Option<&str>, threads: &[(&str, &str)]) -> bool {
    let clean = title.trim();
    if clean.is_empty() { return true; }
    let mut mentions = mentioned_threads(clean);
    mentions.extend(provenance.into_iter().flat_map(mentioned_threads));
    if threads.iter().any(|(tid, t_title)| mentions.iter().any(|m| m == tid) || topics_overlap(clean, t_title)) { return true; }
    let doc = PlanDocument::parse(markdown);
    doc.steps().any(|s| s.thread.as_deref().is_some_and(|tid| mentions.iter().any(|m| m == tid)))
        || plan_entries(&doc, true).iter().any(|entry| topics_overlap(clean, entry))
}

/// Remove any item in `## Loose threads` matching a thread in `threads` (plus `To do`/`Done`/`Decisions` when `include_plan`).
pub fn prune_loose_threads(markdown: &str, threads: &[(&str, &str)], include_plan: bool) -> (Option<String>, usize) {
    if markdown.trim().is_empty() { return (None, 0); }
    let doc = PlanDocument::parse(markdown);
    let (non_loose, non_loose_tids): (Vec<String>, HashSet<String>) = if include_plan {
        (plan_entries(&doc, false), doc.sections.iter().filter(|s| !s.is_loose_threads()).flat_map(|s| s.steps().filter_map(|st| st.thread.clone())).collect())
    } else {
        (Vec::new(), HashSet::new())
    };
    let (mut in_fence, mut in_loose, mut repeats, mut kept, mut removed) = (false, false, BTreeMap::new(), Vec::new(), 0usize);
    for raw in markdown.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
        } else if !in_fence {
            if let Some((_, h)) = heading(trimmed) {
                in_loose = h.eq_ignore_ascii_case("loose threads");
            } else if in_loose && let Some(p) = parse_step_with_id(trimmed, true, &mut repeats) {
                let mut mentions = mentioned_threads(&p.text);
                mentions.extend(p.provenance.as_deref().into_iter().flat_map(mentioned_threads));
                let hit = threads.iter().any(|(tid, t)| mentions.iter().any(|m| m == tid) || topics_overlap(&p.text, t))
                    || mentions.iter().any(|m| non_loose_tids.contains(m))
                    || non_loose.iter().any(|entry| topics_overlap(&p.text, entry));
                if hit { removed += 1; continue; }
            }
        }
        kept.push(raw.to_owned());
    }
    if removed == 0 { (None, 0) } else { (finalize_mutation(markdown, &kept), removed) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = "# Checkout in every part of the app\n*Last updated by the coordinator: 6 Nov 2026, evening.*\n\n## Goal\n\nYou can pay with Apple Pay everywhere the cart shows.\n\n## Now\n\n- **Waiting on you:** pick the locales.\n- **Working:** @t-0007 merges the latest main.\n\n## To do\n\n- [ ] Bring the latest main into the checkout branch. — @t-0007\n- [x] Fix how the pay button lines up with the total.\n\n- [ ] Later: shorter coordinator replies.\n\n## Done\n\n- [x] Find where Apple Pay was missing.\n- [x] The palette finds threads by title.\n\n## Decisions\n\n- All checkout work goes into one pull request.\n";

    #[test]
    fn a_plan_parses_into_sections_steps_and_prose() {
        let d = PlanDocument::parse(PLAN);
        assert_eq!(d.title.as_deref(), Some("Checkout in every part of the app"));
        let heads: Vec<&str> = d.sections.iter().filter_map(|s| s.heading.as_deref()).collect();
        assert_eq!(heads, ["Goal", "Now", "To do", "Done", "Decisions"]);
        assert!(d.sections.iter().all(|s| s.prose_lines().all(|l| !l.to_lowercase().contains("last updated"))));
        let now = &d.sections[1];
        assert_eq!(now.steps().count(), 0);
        assert_eq!(now.count(), Some(2));
        let todo = &d.sections[2];
        assert_eq!(todo.blocks.len(), 1, "a blank line does not split a checklist");
        assert_eq!(todo.steps().map(|s| s.done).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(d.progress(), (3, 4), "the Later idea does not count");
        let steps: Vec<&Step> = todo.steps().collect();
        assert_eq!(steps[0].thread.as_deref(), Some("t-0007"));
        assert_eq!(steps[0].shown_text(), "Bring the latest main into the checkout branch.");
        assert_eq!(steps[1].thread, None);
        assert_eq!((steps[2].label.as_deref(), steps[2].text.as_str()), (Some("Later"), "Shorter coordinator replies."));
        assert_eq!(d.sections.iter().map(Section::folds_by_default).collect::<Vec<_>>(), [true, false, false, true, true]);
    }

    #[test]
    fn labels_are_short_capitalised_words_only() {
        assert_eq!(split_label("Search baseline: 20 runs").map(|p| p.0), Some("Search baseline".into()));
        assert_eq!(split_label("Merge #309 once CI passes: then tell me"), None);
        assert_eq!(split_label("see: the notes"), None);
        assert_eq!(split_label("Later:"), None);
        assert_eq!(split_label("A very long label here: x"), None);
    }

    #[test]
    fn fenced_lines_are_prose_and_repeats_get_ids() {
        let d = PlanDocument::parse("# Program\n\n## Goal\n\nBuild one visualizer.\n\n```\n## not a heading\n- [ ] not a step\n```");
        assert_eq!(d.steps().count(), 0);
        assert_eq!(d.sections.iter().filter_map(|s| s.heading.clone()).collect::<Vec<_>>(), ["Goal"]);
        assert!(d.sections[0].prose_lines().any(|l| l.contains("- [ ] not a step")));
        let d = PlanDocument::parse("- [ ] Run the tests\n- [ ] Run the tests\n- [ ]\n");
        assert_eq!(d.steps().map(|s| s.id.clone()).collect::<Vec<_>>(), ["Run the tests", "Run the tests#1"]);
        assert_eq!(d.sections[0].heading, None);
        assert!(!d.sections[0].folds_by_default());
        let notes = format!("## Notes\n\n{}", (1..=12).map(|n| format!("- note {n}")).collect::<Vec<_>>().join("\n"));
        assert!(PlanDocument::parse(&notes).sections[0].folds_by_default());
        // A heading with nothing under it still makes a section; a "#" without a space is prose.
        let d = PlanDocument::parse("## Empty\n## Next\n#hashtag");
        assert_eq!(d.sections.len(), 2);
    }

    #[test]
    fn marks_compare_against_what_was_seen() {
        let before = PlanDocument::parse("- [ ] Fix the icons\n- [ ] Merge main");
        let after = PlanDocument::parse("- [x] Fix the icons\n- [ ] Merge main\n- [ ] Ship the plan view");
        assert!(marks(&after, None).iter().all(Option::is_none), "a first look marks nothing");
        let seen: HashSet<String> = before.seen_keys().into_iter().collect();
        assert_eq!(marks(&after, Some(&seen)), [Some(Mark::DoneSinceLooked), None, Some(Mark::New)]);
    }

    #[test]
    fn freshness_reads_as_words() {
        let at = |secs_ago: i64| PlanMeta { updated_at: 10_000_000 - secs_ago, revision: 1 };
        let now = 10_000_000;
        assert_eq!(freshness(PlanMeta::default(), now, 0), None);
        assert_eq!(freshness(at(20), now, 0).as_deref(), Some("Updated just now"));
        assert_eq!(freshness(at(60), now, 0).as_deref(), Some("Updated 1 minute ago"));
        assert_eq!(freshness(at(12 * 60), now, 0).as_deref(), Some("Updated 12 minutes ago"));
        assert_eq!(freshness(at(3 * 3600), now, 1).as_deref(), Some("Updated 3 hours ago · 1 change since you looked"));
        assert_eq!(freshness(at(30 * 3600), now, 2).as_deref(), Some("Updated yesterday · 2 changes since you looked"));
        assert_eq!(freshness(at(5 * 86_400), now, 0).as_deref(), Some("Updated 5 days ago"));
    }

    #[test]
    fn a_first_sentence_is_plain_words() {
        assert_eq!(first_sentence("**Done:** pushed `8ba1478e7` into [app#309](https://x/pull/309). The new tip is f648e2968.").as_deref(), Some("Done: pushed into app#309."));
        assert_eq!(first_sentence("My commit is now in app#309 as 66192548a. It is signed.").as_deref(), Some("My commit is now in app#309."));
        assert_eq!(first_sentence("The error is fixed in commit 65e6a392, so it builds.").as_deref(), Some("The error is fixed, so it builds."));
        assert_eq!(first_sentence("The facade was defaced.").as_deref(), Some("The facade was defaced."));
        let long = first_sentence(&"Checkout ".repeat(20)).unwrap();
        assert!(long.chars().count() <= 91 && long.ends_with("Checkout…"), "{long}");
        assert_eq!(first_sentence("  "), None);
    }

    #[test]
    fn a_threads_outcome_is_its_done_step() {
        let d = PlanDocument::parse("- [ ] Polish the cards. — @t-0003\n- [x] Cards animate in. — @t-0003\n- [ ] Ship it — @t-0004\n");
        let o = d.outcomes();
        assert_eq!(o.get("t-0003").map(String::as_str), Some("Cards animate in."));
        assert_eq!(o.get("t-0004").map(String::as_str), Some("Ship it"));
    }

    #[test]
    fn the_stored_plan_drops_last_updated_lines_outside_code() {
        assert_eq!(normalize("  *Last updated: today*\n## To do\n- [ ] A   \n```\nLast updated: kept\n```\n\n"), "## To do\n- [ ] A\n```\nLast updated: kept\n```");
    }

    #[test]
    fn thread_ids_are_found_only_as_mentions() {
        assert_eq!(first_thread("ask @t-0025 then @t-0026"), Some("t-0025".into()));
        assert_eq!(first_thread("mail me@t-0025.com"), None);
        assert_eq!(first_thread("@t- nothing"), None);
        assert_eq!(first_thread("no link"), None);
    }

    #[test]
    fn mark_thread_done_ticks_and_moves_open_items_into_done() {
        let src = "## Goal\nShip it.\n\n## To do\n- [ ] Fix overflow — @t-0250\n- [ ] Keep this open — @t-02501\n\n## Done\n- [x] Earlier win — @t-0100\n\n## Decisions\n- Keep one app.\n";
        let next = mark_thread_done(src, "t-0250").expect("t-0250 should move");
        assert!(next.contains("## Done\n- [x] Fix overflow — @t-0250\n- [x] Earlier win — @t-0100"));
        assert!(!next.contains("- [ ] Fix overflow — @t-0250"));
        assert!(next.contains("- [ ] Keep this open — @t-02501"), "prefix ids must not match");
        assert_eq!(mark_thread_done(&next, "t-0250"), None, "idempotent once done");
    }

    #[test]
    fn loose_threads_parse_provenance_and_are_excluded_from_progress() {
        let src = "## Goal\n\nKeep Loom fast.\n\n## To do\n\n- [ ] Ship plan sheet — @t-0277\n\n## Loose threads\n\n- [ ] Cache HostCheck receipts | from chat 4d ago: \"skip clean rebases\"\n- [ ] Sound tick on Land\n\n## Done\n\n- [x] Prototype plan sheet\n";
        let doc = PlanDocument::parse(src);
        assert_eq!(doc.goal_text().as_deref(), Some("Keep Loom fast."));
        assert_eq!(doc.progress(), (1, 2), "loose threads must not count toward progress");
        let loose = doc.sections.iter().find(|s| s.is_loose_threads()).expect("loose section");
        assert!(!loose.folds_by_default());
        let items: Vec<&Step> = loose.steps().collect();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].text, "Cache HostCheck receipts");
        assert_eq!(items[0].provenance.as_deref(), Some("from chat 4d ago: \"skip clean rebases\""));
        assert_eq!(items[1].text, "Sound tick on Land");
        assert_eq!(items[1].provenance, None);
    }

    #[test]
    fn deterministic_plan_mutations_update_and_preserve_sections() {
        let src = "## Goal\n\nOld goal.\n\n## To do\n\n- [ ] First task\n- [ ] Second task — @t-0010\n\n## Loose threads\n\n- [ ] Cache receipts | from chat 2d ago\n- [ ] Chime on land | deferred 5d ago\n\n## Done\n\n- [x] Prior win\n\n## Decisions\n\n- Keep two tabs.\n";

        let g = set_goal(src, "New living goal.").expect("set_goal");
        assert_eq!(PlanDocument::parse(&g).goal_text().as_deref(), Some("New living goal."));
        assert!(g.contains("## To do"));

        let added = add_step(&g, "Third   task").expect("add_step");
        assert!(added.contains("- [ ] First task\n- [ ] Second task — @t-0010\n- [ ] Third task"));

        let done = toggle_step(&added, "First task").expect("toggle done");
        assert!(!done.contains("- [ ] First task"));
        assert!(done.contains("## Done\n\n- [x] First task\n- [x] Prior win") || done.contains("## Done\n- [x] First task"));

        let reopened = toggle_step(&done, "First task").expect("reopen");
        assert!(reopened.contains("- [ ] First task"));

        let linked = link_step_thread(&reopened, "Third task", "t-0099").expect("link thread");
        assert!(linked.contains("- [ ] Third task — @t-0099"));
        assert_eq!(link_step_thread(&linked, "Third task", "t-0100"), None, "must not duplicate link");

        let promoted = promote_loose_thread(&linked, "Cache receipts").expect("promote");
        assert!(!promoted.contains("from chat 2d ago"));
        assert!(promoted.contains("- [ ] Cache receipts"));
        assert_eq!(PlanDocument::parse(&promoted).progress(), (1, 5));

        let resolved = resolve_loose_thread(&promoted, "Chime on land", Some("keep quiet")).expect("resolve");
        assert!(!resolved.contains("- [ ] Chime on land"));
        assert!(resolved.contains("- Won't do: Chime on land (keep quiet)."));

        let recalled = add_loose_thread(&resolved, "Keyboard shortcut", Some("from chat 1d ago")).expect("add_loose");
        assert!(recalled.contains("- [ ] Keyboard shortcut | from chat 1d ago"));
    }

    #[test]
    fn loose_thread_dedup_excludes_active_completed_threads_and_plan_sections() {
        let plan = "## Goal\n\nKeep Loom fast.\n\n## To do\n\n- [ ] Ship interactive Plan sheet — @t-0290\n\n## Loose threads\n\n- [ ] Sound tick on Land | from chat 3d ago\n\n## Done\n\n- [x] Cache HostCheck receipts — @t-0205\n\n## Decisions\n\n- Won't do: Chime on land (keep quiet).\n";
        let threads = [
            ("t-0271", "Research krishhgg/swarmanything for Loom"),
            ("t-0288", "Prototype static Strand progress bar (step X of Y)"),
            ("t-0289", "Design decision-gated research threads & option selection UX"),
        ];

        // Paraphrased matches against active/completed/research/prototype threads must be filtered.
        assert!(is_loose_thread_already_tracked(plan, "Research adopting `krishhgg/swarmanything` for Loom", None, &threads));
        assert!(is_loose_thread_already_tracked(plan, "Add a static strand progress bar showing step x of y status", None, &threads));
        assert!(is_loose_thread_already_tracked(plan, "Improve research handoff UX", Some("discussed in @t-0289"), &threads));

        // Matches against Plan To do, Loose threads, Done, and Decisions must be filtered.
        assert!(is_loose_thread_already_tracked(plan, "Interactive Plan sheet", None, &threads));
        assert!(is_loose_thread_already_tracked(plan, "Sound tick on Land", None, &threads));
        assert!(is_loose_thread_already_tracked(plan, "Cache receipts", None, &threads));
        assert!(is_loose_thread_already_tracked(plan, "Chime on land", None, &threads));

        // Distinct unacted-on ideas (including short 2-token ideas vs longer unrelated threads)
        // must NOT be falsely filtered.
        assert!(!is_loose_thread_already_tracked(plan, "Keyboard shortcut for Plan", None, &threads));
        assert!(!is_loose_thread_already_tracked(plan, "Add dark mode toggle", None, &[("t-0300", "Add light mode toggle")]));
        assert!(!topics_overlap("Undo stack", "Fix undo stack overflow crash"));
    }

    #[test]
    fn remove_loose_thread_matches_repeated_step_ids_across_sections() {
        let src = "## To do\n\n- [ ] Cache receipts\n\n## Loose threads\n\n- [ ] Cache receipts | from chat 2d ago\n";
        let doc = PlanDocument::parse(src);
        let loose_id = doc.sections.iter().find(|s| s.is_loose_threads()).unwrap().steps().next().unwrap().id.clone();
        assert_eq!(loose_id, "Cache receipts#1");
        let resolved = resolve_loose_thread(src, &loose_id, Some("duplicate")).expect("resolve repeated loose item");
        assert!(!resolved.contains("from chat 2d ago"));
        assert!(resolved.contains("- [ ] Cache receipts"), "To do step must remain intact");
        assert!(resolved.contains("- Won't do: Cache receipts (duplicate)."));
    }

    #[test]
    fn prune_loose_threads_removes_items_covered_by_threads_or_plan_and_keeps_unacted() {
        let plan = "## Goal\n\nKeep Loom fast.\n\n## To do\n\n- [ ] Ship checkout\n\n## Loose threads\n\n- [ ] Research adopting `krishhgg/swarmanything` for Loom | from chat 1d ago\n- [ ] Add a static strand progress bar showing step x of y status | from chat 2d ago\n- [ ] Keyboard shortcut for Plan | from chat 3d ago\n- [ ] Undo stack | from chat 4d ago\n- [ ] Chime on land | deferred 5d ago\n\n## Done\n\n- [x] Prior win\n\n## Decisions\n\n- Won't do: Chime on land.\n";
        let threads = [
            ("t-0271", "Research krishhgg/swarmanything for Loom"),
            ("t-0288", "Prototype static Strand progress bar (step X of Y)"),
            ("t-0301", "Fix undo stack overflow crash"),
        ];

        // Thread-only prune (include_plan = false) must NOT touch Decisions-matched items or short
        // unrelated ideas like "Undo stack".
        let (thread_only, removed_thread) = prune_loose_threads(plan, &threads, false);
        let thread_only = thread_only.expect("should prune 2 thread-matched loose threads");
        assert_eq!(removed_thread, 2);
        assert!(thread_only.contains("- [ ] Chime on land"), "thread-only prune must not touch Decisions-only items");
        assert!(thread_only.contains("- [ ] Undo stack | from chat 4d ago"), "short unrelated idea must survive");

        // Full prune (include_plan = true) also removes the Decisions-matched item.
        let (updated, removed) = prune_loose_threads(plan, &threads, true);
        let updated = updated.expect("should prune 3 matched loose threads");
        assert_eq!(removed, 3);
        assert!(!updated.contains("swarmanything"));
        assert!(!updated.contains("static strand progress bar"));
        assert!(!updated.contains("- [ ] Chime on land"));
        assert!(updated.contains("- [ ] Keyboard shortcut for Plan | from chat 3d ago"), "unacted idea must stay");
        assert!(updated.contains("- [ ] Undo stack | from chat 4d ago"), "short unrelated idea must stay");
        assert!(updated.contains("- Won't do: Chime on land."), "decision line must stay");

        // Idempotent once pruned.
        let (again, removed_again) = prune_loose_threads(&updated, &threads, true);
        assert!(again.is_none());
        assert_eq!(removed_again, 0);
    }

    #[test]
    fn f20_done_later_steps_count_in_progress_and_goal_plus_all_done_fold() {
        let mut src = String::from("## Goal\n\nShip Loom.\n\n## To do\n\n- [ ] Active task\n\n## Done\n\n");
        for i in 1..=92 {
            src.push_str(&format!("- [x] Landed item {i}\n"));
        }
        src.push_str("- [x] Later: deferred win 1\n- [x] Later: deferred win 2\n");
        let doc = PlanDocument::parse(&src);
        assert_eq!(doc.progress(), (94, 95), "completed Later items must count so progress matches To do 1 + Done 94");
        assert!(doc.sections[0].folds_by_default(), "Goal folds by default");
        assert!(!doc.sections[1].folds_by_default(), "To do stays open by default");
        assert!(doc.sections[2].folds_by_default(), "all-done Done folds by default");

        let partial_done = PlanDocument::parse("## Done\n\n- [x] Finished\n- [ ] Accidentally open\n");
        assert!(!partial_done.sections[0].folds_by_default(), "Done with open items stays open");

        // Goal change detection against the "since you looked" store.
        let v1 = PlanDocument::parse("## Goal\n\nShip v1.\n\n## To do\n\n- [ ] Task\n");
        let v2 = PlanDocument::parse("## Goal\n\nShip v2 with metrics.\n\n## To do\n\n- [ ] Task\n");
        assert!(!goal_changed(&v1, None), "first look does not report Goal changed");
        let legacy: HashSet<String> = v1.steps().map(Step::seen_key).collect();
        assert!(!goal_changed(&v2, Some(&legacy)), "legacy baseline without g| key must not pop Goal open");
        let seen_v1: HashSet<String> = v1.seen_keys().into_iter().collect();
        assert!(!goal_changed(&v1, Some(&seen_v1)), "unchanged Goal stays folded");
        assert!(goal_changed(&v2, Some(&seen_v1)), "changed Goal must be detected");
    }
}
