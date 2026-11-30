//! Plain files and JSONL under `LOOM_HOME`. No database. The hub is the only writer.
//!
//! ```text
//! config.json  state.json  run/children.json
//! projects/<slug>/{project.json, instructions.md, conversation.jsonl, dispatch.jsonl, usage.jsonl,
//!                  schedules.json, coordinator/turns/<n>.json, memory/, library/, threads/<tid>/}
//! projects/.archive/<slug>/
//! ```

use crate::model::*;
use anyhow::{Context, Result};
use serde::{Serialize, de::DeserializeOwned};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Store {
    pub home: PathBuf,
}

pub fn default_home() -> PathBuf {
    if let Ok(h) = std::env::var("LOOM_HOME") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Library/Application Support/Loom")
}

/// Write via a temp file + rename so a crash never leaves a half-written file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = path.with_extension(format!("tmp{}-{}", std::process::id(), SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    {
        let mut f = fs::File::create(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all().ok();
    }
    fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    Ok(())
}

pub fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<()> {
    write_atomic(path, serde_json::to_string_pretty(v)?.as_bytes())
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let s = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    serde_json::from_str(&s).with_context(|| format!("parse {}", path.display()))
}

pub fn append_jsonl<T: Serialize>(path: &Path, v: &T) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut line = serde_json::to_string(v)?;
    line.push('\n');
    let mut f = fs::OpenOptions::new().create(true).append(true).open(path).with_context(|| format!("open {}", path.display()))?;
    f.write_all(line.as_bytes())?;
    Ok(())
}

/// Read a JSONL file, skipping lines that do not parse (a torn last line after a crash).
pub fn read_jsonl<T: DeserializeOwned>(path: &Path) -> Vec<T> {
    let Ok(s) = fs::read_to_string(path) else { return Vec::new() };
    s.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Rewrite a whole JSONL file atomically (used when an entry's status changes).
pub fn write_jsonl<T: Serialize>(path: &Path, rows: &[T]) -> Result<()> {
    let mut out = String::new();
    for r in rows {
        out.push_str(&serde_json::to_string(r)?);
        out.push('\n');
    }
    write_atomic(path, out.as_bytes())
}

impl Store {
    pub fn new(home: impl Into<PathBuf>) -> Store {
        Store { home: home.into() }
    }
    pub fn open_default() -> Store {
        Store::new(default_home())
    }

    pub fn config_path(&self) -> PathBuf {
        self.home.join("config.json")
    }
    pub fn load_config(&self) -> Config {
        read_json(&self.config_path()).unwrap_or_default()
    }
    pub fn save_config(&self, c: &Config) -> Result<()> {
        write_json(&self.config_path(), c)
    }

    pub fn projects_dir(&self) -> PathBuf {
        self.home.join("projects")
    }
    pub fn archive_dir(&self) -> PathBuf {
        self.projects_dir().join(".archive")
    }
    pub fn project_dir(&self, slug: &str) -> PathBuf {
        self.projects_dir().join(slug)
    }
    pub fn thread_dir(&self, slug: &str, tid: &str) -> PathBuf {
        self.project_dir(slug).join("threads").join(tid)
    }
    pub fn memory_dir(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("memory")
    }
    pub fn library_dir(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("library")
    }
    pub fn run_dir(&self) -> PathBuf {
        self.home.join("run")
    }

    /// Where thread worktrees are created: config, else `~/Developer/Worktrees/loom` when that
    /// parent exists, else `LOOM_HOME/worktrees`.
    pub fn worktree_root(&self, cfg: &Config) -> PathBuf {
        if let Some(r) = cfg.worktree_root.as_deref().filter(|r| !r.is_empty()) {
            return PathBuf::from(r);
        }
        if std::env::var("LOOM_HOME").is_err() {
            if let Ok(home) = std::env::var("HOME") {
                let wt = PathBuf::from(home).join("Developer/Worktrees");
                if wt.is_dir() {
                    return wt.join("loom");
                }
            }
        }
        self.home.join("worktrees")
    }

    pub fn list_projects(&self) -> Vec<Project> {
        let mut out = self.list_in(&self.projects_dir());
        out.sort_by(|a, b| b.created.cmp(&a.created).then(a.slug.cmp(&b.slug)));
        out
    }
    pub fn list_archived(&self) -> Vec<Project> {
        let mut out = self.list_in(&self.archive_dir());
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }
    fn list_in(&self, dir: &Path) -> Vec<Project> {
        let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
        rd.flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .filter_map(|e| read_json::<Project>(&e.path().join("project.json")).ok())
            .collect()
    }

    pub fn load_project(&self, slug: &str) -> Result<Project> {
        read_json(&self.project_dir(slug).join("project.json"))
    }
    pub fn save_project(&self, p: &Project) -> Result<()> {
        write_json(&self.project_dir(&p.slug).join("project.json"), p)
    }

    /// A slug not used by any active or archived project.
    pub fn free_slug(&self, name: &str) -> String {
        let base = slugify(name, 40);
        let taken = |s: &str| self.project_dir(s).exists() || self.archive_dir().join(s).exists();
        if !taken(&base) {
            return base;
        }
        (2..).map(|i| format!("{base}-{i}")).find(|s| !taken(s)).unwrap()
    }

    pub fn instructions(&self, slug: &str) -> String {
        fs::read_to_string(self.project_dir(slug).join("instructions.md")).unwrap_or_default()
    }
    pub fn save_instructions(&self, slug: &str, text: &str) -> Result<()> {
        anyhow::ensure!(text.chars().count() <= INSTRUCTIONS_LIMIT, "instructions exceed {INSTRUCTIONS_LIMIT} characters");
        write_atomic(&self.project_dir(slug).join("instructions.md"), text.as_bytes())
    }

    pub fn conversation_path(&self, slug: &str) -> PathBuf {
        self.project_dir(slug).join("conversation.jsonl")
    }
    pub fn conversation(&self, slug: &str) -> Vec<ConvEntry> {
        read_jsonl(&self.conversation_path(slug))
    }

    pub fn load_thread(&self, slug: &str, tid: &str) -> Result<ThreadMeta> {
        read_json(&self.thread_dir(slug, tid).join("thread.json"))
    }
    pub fn save_thread(&self, slug: &str, t: &ThreadMeta) -> Result<()> {
        write_json(&self.thread_dir(slug, &t.id).join("thread.json"), t)
    }
    pub fn list_threads(&self, slug: &str) -> Vec<ThreadMeta> {
        let Ok(rd) = fs::read_dir(self.project_dir(slug).join("threads")) else { return Vec::new() };
        let mut out: Vec<ThreadMeta> = rd.flatten().filter_map(|e| read_json(&e.path().join("thread.json")).ok()).collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }
    pub fn transcript_path(&self, slug: &str, tid: &str) -> PathBuf {
        self.thread_dir(slug, tid).join("transcript.jsonl")
    }
    pub fn transcript(&self, slug: &str, tid: &str) -> Vec<TranscriptItem> {
        read_jsonl(&self.transcript_path(slug, tid))
    }

    pub fn usage(&self, slug: &str) -> Vec<UsageRow> {
        read_jsonl(&self.project_dir(slug).join("usage.jsonl"))
    }
    pub fn append_usage(&self, slug: &str, row: &UsageRow) -> Result<()> {
        append_jsonl(&self.project_dir(slug).join("usage.jsonl"), row)
    }

    pub fn schedules(&self, slug: &str) -> Vec<Schedule> {
        read_json(&self.project_dir(slug).join("schedules.json")).unwrap_or_default()
    }
    pub fn save_schedules(&self, slug: &str, s: &[Schedule]) -> Result<()> {
        write_json(&self.project_dir(slug).join("schedules.json"), &s)
    }
    pub fn fanouts(&self, slug: &str) -> Vec<FanoutGroup> {
        read_json(&self.project_dir(slug).join("fanouts.json")).unwrap_or_default()
    }
    pub fn save_fanouts(&self, slug: &str, groups: &[FanoutGroup]) -> Result<()> {
        write_json(&self.project_dir(slug).join("fanouts.json"), &groups)
    }
    // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
    // ----
    /// Saved prompts: the global list (`slug: None`, `prompts.json` in the home) or a project's.
    pub fn prompts_path(&self, slug: Option<&str>) -> PathBuf {
        match slug {
            Some(slug) => self.project_dir(slug).join("prompts.json"),
            None => self.home.join("prompts.json"),
        }
    }
    pub fn prompts(&self, slug: Option<&str>) -> Vec<crate::prompts::Prompt> {
        read_json(&self.prompts_path(slug)).unwrap_or_default()
    }
    pub fn save_prompts(&self, slug: Option<&str>, p: &[crate::prompts::Prompt]) -> Result<()> {
        write_json(&self.prompts_path(slug), &p)
    }
    pub fn todos(&self, slug: &str) -> Vec<crate::todos::Todo> {
        read_json(&self.project_dir(slug).join("todos.json")).unwrap_or_default()
    }
    pub fn save_todos(&self, slug: &str, t: &[crate::todos::Todo]) -> Result<()> {
        write_json(&self.project_dir(slug).join("todos.json"), &t)
    }
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
}

#[cfg(test)]
pub(crate) fn temp_home(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let base = std::env::var("LOOM_TEST_TMP").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    let p = base.join(format!("loom-test-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonl_round_trips_and_survives_a_torn_last_line() {
        let home = temp_home("jsonl");
        let p = home.join("a/b.jsonl");
        let e = |n| ConvEntry { n, ts: 1, kind: "user".into(), text: format!("m{n}"), thread: None, items: vec![], turn: None, status: String::new(), asked: String::new() };
        append_jsonl(&p, &e(1)).unwrap();
        append_jsonl(&p, &e(2)).unwrap();
        fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(b"{\"n\":3,\"ts\"").unwrap();
        let rows: Vec<ConvEntry> = read_jsonl(&p);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].text, "m2");
    }

    #[test]
    fn free_slug_avoids_active_and_archived_projects() {
        let s = Store::new(temp_home("slug"));
        fs::create_dir_all(s.project_dir("demo")).unwrap();
        fs::create_dir_all(s.archive_dir().join("demo-2")).unwrap();
        assert_eq!(s.free_slug("Demo"), "demo-3");
        assert_eq!(s.free_slug("Other"), "other");
    }

    #[test]
    fn instructions_limit_is_enforced_on_save() {
        let s = Store::new(temp_home("instr"));
        assert!(s.save_instructions("p", &"x".repeat(INSTRUCTIONS_LIMIT)).is_ok());
        assert!(s.save_instructions("p", &"x".repeat(INSTRUCTIONS_LIMIT + 1)).is_err());
        assert_eq!(s.instructions("p").len(), INSTRUCTIONS_LIMIT);
    }
}
