//! Project memory: topic files of `## Title` sections plus a generated `MEMORY.md` index.
//!
//! Single writer (the hub). Threads and the coordinator only propose. Every write first snapshots
//! the old file into `.history/`, so any change can be undone from Settings > Memory. Forgetting
//! leaves a tombstone so the same fact is not re-captured from a later thread report.

use crate::model::{clip, slugify};
use crate::store::{append_jsonl, read_jsonl, write_atomic};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

pub const INDEX: &str = "MEMORY.md";
pub const FIXED_FILES: [&str; 5] = ["decisions.md", "requirements.md", "pitfalls.md", "preferences.md", "reference.md"];
pub const INDEX_MAX_LINES: usize = 150;
pub const INDEX_MAX_CHARS: usize = 8_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: String,
    pub kind: String,
    pub hook: String,
    pub content: String,
}

/// A memory candidate proposed by a thread, waiting for the coordinator to accept or ignore it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub thread: String,
    pub title: String,
    pub kind: String,
    pub content: String,
    pub ts: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Tombstone {
    title: String,
    ts: i64,
}

pub struct Memory {
    pub dir: PathBuf,
}

fn norm(title: &str) -> String {
    title.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Confine a model- or user-supplied file name to a bare `*.md` inside the memory folder.
pub fn safe_file(name: Option<&str>, kind: Option<&str>) -> String {
    let fallback = match kind.unwrap_or("") {
        "decision" => "decisions.md",
        "requirement" => "requirements.md",
        "pitfall" => "pitfalls.md",
        "preference" => "preferences.md",
        _ => "reference.md",
    };
    let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else { return fallback.into() };
    let base = name.rsplit('/').next().unwrap_or(name);
    let stem = base.strip_suffix(".md").unwrap_or(base);
    let slug = slugify(stem, 40);
    if slug == "untitled" || slug == "memory" { fallback.into() } else { format!("{slug}.md") }
}

fn parse_sections(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    let mut cur: Option<Section> = None;
    for line in text.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            if let Some(s) = cur.take() {
                out.push(s);
            }
            cur = Some(Section { title: title.trim().to_owned(), kind: String::new(), hook: String::new(), content: String::new() });
        } else if let Some(s) = cur.as_mut() {
            if let Some(meta) = line.trim().strip_prefix("<!-- loom:").and_then(|m| m.strip_suffix("-->")) {
                for part in meta.split(';') {
                    if let Some((k, v)) = part.split_once('=') {
                        match k.trim() {
                            "kind" => s.kind = v.trim().to_owned(),
                            "hook" => s.hook = v.trim().to_owned(),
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

fn render_sections(file: &str, sections: &[Section]) -> String {
    let heading = file.strip_suffix(".md").unwrap_or(file);
    let mut chars = heading.chars();
    let mut out = format!("# {}{}\n", chars.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default(), chars.as_str());
    for s in sections {
        let hook = s.hook.replace("-->", "").replace(';', ",").replace('\n', " ");
        out.push_str(&format!("\n## {}\n<!-- loom: kind={}; hook={} -->\n\n{}\n", s.title.trim(), s.kind, hook, s.content.trim()));
    }
    out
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

    pub fn read(&self, file: &str) -> String {
        fs::read_to_string(self.dir.join(file)).unwrap_or_default()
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

    pub fn index_hash(&self) -> String {
        hash(&self.index())
    }

    fn snapshot(&self, file: &str, ts: i64) -> Result<()> {
        let src = self.dir.join(file);
        if src.exists() {
            let hist = self.dir.join(".history");
            fs::create_dir_all(&hist)?;
            // A monotonic suffix keeps several writes within one second distinct and ordered.
            let n = fs::read_dir(&hist).map(|r| r.count()).unwrap_or(0);
            fs::copy(&src, hist.join(format!("{ts:012}-{n:05}-{file}"))).with_context(|| format!("snapshot {file}"))?;
        }
        Ok(())
    }

    /// Regenerate `MEMORY.md` from the topic files. The index is never edited by hand.
    pub fn rebuild_index(&self) -> Result<()> {
        let mut out = String::from("# Project memory\n\n");
        for file in self.files() {
            for s in self.sections(&file) {
                out.push_str(&format!("- [{}]({}#{}) — {}\n", s.title, file, slugify(&s.title, 60), s.hook));
            }
        }
        write_atomic(&self.dir.join(INDEX), out.as_bytes())
    }

    /// Add or replace a section (same normalized title in the same file = replace).
    pub fn remember(&self, file: &str, title: &str, hook: Option<&str>, content: &str, kind: &str, ts: i64) -> Result<()> {
        anyhow::ensure!(!title.trim().is_empty(), "memory entry needs a title");
        anyhow::ensure!(!content.trim().is_empty(), "memory entry needs content");
        self.snapshot(file, ts)?;
        let mut sections = self.sections(file);
        let entry = Section {
            title: title.trim().replace('\n', " "),
            kind: kind.to_owned(),
            hook: hook.map(str::trim).filter(|h| !h.is_empty()).map(|h| clip(h, 140)).unwrap_or_else(|| clip(content.trim().lines().next().unwrap_or(""), 100)),
            content: content.trim().to_owned(),
        };
        match sections.iter_mut().find(|s| norm(&s.title) == norm(title)) {
            Some(s) => *s = entry,
            None => sections.push(entry),
        }
        write_atomic(&self.dir.join(file), render_sections(file, &sections).as_bytes())?;
        self.clear_tombstone(title);
        self.rebuild_index()
    }

    /// Remove a section by title (from `file`, or from every file when `None`). Returns how many
    /// sections were removed. Always leaves a tombstone.
    pub fn forget(&self, file: Option<&str>, title: &str, ts: i64) -> Result<usize> {
        let mut removed = 0;
        let files = match file {
            Some(f) => vec![f.to_owned()],
            None => self.files(),
        };
        for f in files {
            let sections = self.sections(&f);
            let kept: Vec<Section> = sections.iter().filter(|s| norm(&s.title) != norm(title)).cloned().collect();
            if kept.len() != sections.len() {
                self.snapshot(&f, ts)?;
                removed += sections.len() - kept.len();
                write_atomic(&self.dir.join(&f), render_sections(&f, &kept).as_bytes())?;
            }
        }
        append_jsonl(&self.dir.join("tombstones.jsonl"), &Tombstone { title: norm(title), ts })?;
        self.rebuild_index()?;
        Ok(removed)
    }

    pub fn is_tombstoned(&self, title: &str) -> bool {
        read_jsonl::<Tombstone>(&self.dir.join("tombstones.jsonl")).iter().any(|t| t.title == norm(title))
    }

    fn clear_tombstone(&self, title: &str) {
        let path = self.dir.join("tombstones.jsonl");
        let all: Vec<Tombstone> = read_jsonl(&path);
        let kept: Vec<&Tombstone> = all.iter().filter(|t| t.title != norm(title)).collect();
        if kept.len() != all.len() {
            let _ = crate::store::write_jsonl(&path, &kept);
        }
    }

    /// A user edit from Settings > Memory: replace a whole topic file.
    pub fn write_file(&self, file: &str, text: &str, ts: i64) -> Result<()> {
        let file = safe_file(Some(file), None);
        self.snapshot(&file, ts)?;
        write_atomic(&self.dir.join(&file), text.as_bytes())?;
        self.rebuild_index()
    }

    pub fn delete_file(&self, file: &str, ts: i64) -> Result<()> {
        let file = safe_file(Some(file), None);
        self.snapshot(&file, ts)?;
        let _ = fs::remove_file(self.dir.join(&file));
        self.rebuild_index()
    }

    /// Restore the most recent history snapshot (of any file). Returns the file restored.
    pub fn undo(&self) -> Result<Option<String>> {
        let hist = self.dir.join(".history");
        let mut names: Vec<String> = fs::read_dir(&hist).map(|r| r.flatten().filter_map(|e| e.file_name().into_string().ok()).collect()).unwrap_or_default();
        names.sort();
        let Some(last) = names.pop() else { return Ok(None) };
        // `<ts>-<seq>-<file>`
        let file = last.splitn(3, '-').nth(2).unwrap_or("").to_owned();
        anyhow::ensure!(!file.is_empty(), "bad history entry {last}");
        fs::copy(hist.join(&last), self.dir.join(&file))?;
        fs::remove_file(hist.join(&last))?;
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

    /// Take every pending candidate.
    pub fn drain_inbox(&self) -> Vec<Candidate> {
        let path = self.dir.join("inbox.jsonl");
        let all = read_jsonl(&path);
        let _ = fs::remove_file(&path);
        all
    }

    /// The first `n` pending candidates, left in place: they ride along in a `thread_reports`
    /// turn and are only removed with [`Memory::drop_inbox`] once that turn has succeeded.
    pub fn peek_inbox(&self, n: usize) -> Vec<Candidate> {
        read_jsonl::<Candidate>(&self.dir.join("inbox.jsonl")).into_iter().take(n).collect()
    }

    /// Remove the first `n` candidates (the ones a successful report turn has seen).
    pub fn drop_inbox(&self, n: usize) {
        let path = self.dir.join("inbox.jsonl");
        let all: Vec<Candidate> = read_jsonl(&path);
        let rest: Vec<&Candidate> = all.iter().skip(n).collect();
        if rest.is_empty() {
            let _ = fs::remove_file(&path);
        } else {
            let _ = crate::store::write_jsonl(&path, &rest);
        }
    }

    pub fn over_budget(&self) -> bool {
        let idx = self.index();
        idx.lines().count() > INDEX_MAX_LINES || idx.chars().count() > INDEX_MAX_CHARS
    }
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

pub fn dir_of(project_dir: &Path) -> PathBuf {
    project_dir.join("memory")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::temp_home;

    fn mem(tag: &str) -> Memory {
        let m = Memory::new(temp_home(tag).join("memory"));
        m.ensure().unwrap();
        m
    }

    #[test]
    fn remember_writes_a_section_an_index_line_and_history() {
        let m = mem("mem1");
        m.remember("decisions.md", "Release moved to Friday", Some("release day"), "The release moved from Wed to Fri.", "decision", 10).unwrap();
        assert!(m.read("decisions.md").contains("## Release moved to Friday"));
        assert!(m.index().contains("- [Release moved to Friday](decisions.md#release-moved-to-friday) — release day"));
        assert_eq!(m.history_len(), 0, "a first write has nothing to snapshot");
        m.remember("decisions.md", "release  moved to friday", None, "Now Saturday.", "decision", 11).unwrap();
        assert_eq!(m.sections("decisions.md").len(), 1, "same normalized title replaces");
        assert!(m.read("decisions.md").contains("Now Saturday."));
        assert_eq!(m.history_len(), 1);
    }

    #[test]
    fn undo_restores_the_previous_file_and_index() {
        let m = mem("mem2");
        m.remember("pitfalls.md", "TZ", None, "Tests need TZ=UTC", "pitfall", 1).unwrap();
        m.remember("pitfalls.md", "TZ", None, "WRONG", "pitfall", 2).unwrap();
        assert_eq!(m.undo().unwrap().as_deref(), Some("pitfalls.md"));
        assert!(m.read("pitfalls.md").contains("Tests need TZ=UTC"));
        assert!(m.index().contains("Tests need TZ=UTC"));
    }

    #[test]
    fn forget_removes_the_entry_and_tombstones_it() {
        let m = mem("mem3");
        m.remember("decisions.md", "Friday", None, "x", "decision", 1).unwrap();
        assert_eq!(m.forget(None, "friday", 2).unwrap(), 1);
        assert!(!m.index().contains("Friday"));
        assert!(m.is_tombstoned("Friday"));
        // A thread re-proposing the forgotten fact is dropped at the door...
        m.push_candidate(&Candidate { thread: "t-0001".into(), title: "Friday".into(), kind: "decision".into(), content: "x".into(), ts: 3 }).unwrap();
        assert!(m.drain_inbox().is_empty());
        // ...but an explicit remember clears the tombstone.
        m.remember("decisions.md", "Friday", None, "back", "decision", 4).unwrap();
        assert!(!m.is_tombstoned("Friday"));
    }

    #[test]
    fn non_ascii_file_names_do_not_panic_and_inbox_peek_leaves_candidates_in_place() {
        let m = mem("mem6");
        std::fs::write(m.dir.join("ñotes.md"), "## Uno\n\ncontenido\n").unwrap();
        assert_eq!(m.forget(Some("ñotes.md"), "Dos", 1).unwrap(), 0);
        assert_eq!(m.forget(Some("ñotes.md"), "Uno", 2).unwrap(), 1);
        for t in ["A", "B", "C"] {
            m.push_candidate(&Candidate { thread: "t-0001".into(), title: t.into(), kind: "pitfall".into(), content: "x".into(), ts: 1 }).unwrap();
        }
        assert_eq!(m.peek_inbox(2).len(), 2);
        assert_eq!(m.peek_inbox(9).len(), 3, "peeking removes nothing");
        m.drop_inbox(2);
        assert_eq!(m.peek_inbox(9).iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["C"]);
        m.drop_inbox(5);
        assert!(m.peek_inbox(9).is_empty());
    }

    #[test]
    fn the_inbox_is_drained_exactly_once() {
        let m = mem("mem4");
        m.push_candidate(&Candidate { thread: "t-0001".into(), title: "A".into(), kind: "pitfall".into(), content: "a".into(), ts: 1 }).unwrap();
        assert_eq!(m.drain_inbox().len(), 1);
        assert!(m.drain_inbox().is_empty());
    }

    #[test]
    fn file_names_from_the_model_cannot_escape_the_memory_folder() {
        assert_eq!(safe_file(Some("../../etc/passwd"), None), "passwd.md");
        assert_eq!(safe_file(Some("MEMORY.md"), Some("pitfall")), "pitfalls.md");
        assert_eq!(safe_file(None, Some("decision")), "decisions.md");
        assert_eq!(safe_file(Some("Team Notes.md"), None), "team-notes.md");
        assert_eq!(safe_file(Some(""), None), "reference.md");
    }

    #[test]
    fn update_block_lists_added_and_removed_lines() {
        let old = "# Project memory\n\n- [A](a.md#a) — one\n- [B](a.md#b) — two\n";
        let new = "# Project memory\n\n- [A](a.md#a) — one\n- [C](a.md#c) — three\n";
        let b = update_block(old, new).unwrap();
        assert!(b.contains("added: [C](a.md#c) — three"));
        assert!(b.contains("removed: [B](a.md#b) — two"));
        assert!(update_block(old, old).is_none());
    }

    #[test]
    fn user_edits_reindex_and_are_undoable() {
        let m = mem("mem5");
        m.write_file("reference.md", "# Reference\n\n## Staging URL\n\nhttps://staging.example\n", 1).unwrap();
        assert!(m.index().contains("[Staging URL](reference.md#staging-url) — https://staging.example"));
        m.delete_file("reference.md", 2).unwrap();
        assert!(!m.index().contains("Staging"));
        m.undo().unwrap();
        assert!(m.index().contains("Staging"));
    }
}
