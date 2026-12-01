//! Session import (Q3): bring a CLI's own session into a project as a thread.
//!
//! Rules this file keeps:
//! - the CLIs' session stores are read-only for Loom: listing and importing read them, nothing
//!   here writes, moves or deletes anything in them; only the CLI changes a record, when Loom
//!   resumes the session through it;
//! - listing and reading run off the hub thread (a store can hold hundreds of sessions and a
//!   record can be megabytes);
//! - importing sends nothing: the session is resumed only when the user sends a message, through
//!   the CLI's own resume (`--resume <id>` / `--session <file>`), never copied or forked, and
//!   without renaming it;
//! - an imported thread works in the session's own directory, which Loom did not create: chat
//!   checkpoints only (no file snapshots or file revert) and nothing is created, removed or
//!   cleaned there;
//! - the first usage row after an import charges only the new turn: the cost checkpoint starts at
//!   the cumulative cost the record already holds;
//! - a session whose directory is gone (or whose CLI cannot resume) imports read-only; it cannot
//!   be sent to, and "Continue as new thread" seeds a fresh thread with a Q1 handoff packet built
//!   from the imported transcript (the same summary one-shot and packet as a handoff).

use super::*;
use loom_engine::sessions::{EntryKind, SessionRecord, SessionStore};
use loom_engine::SessionSpec;
use std::collections::HashSet;
use std::path::Path;

/// How much of a long session is copied into the thread; older history stays in the CLI's record.
pub const IMPORT_ITEMS: usize = 200;

/// What the reader thread found for one session to import.
pub(crate) struct ImportReady {
    pub row: ImportRow,
    pub record: SessionRecord,
    /// For a linked worktree on its own branch: (branch, base branch, the commit it forked from).
    pub review: Option<(String, String, String)>,
}

/// One project repository and the directories its sessions may live in.
struct RepoDirs {
    name: String,
    base: String,
    main: PathBuf,
    linked: Vec<PathBuf>,
}

/// The directory as given and as the file system resolves it (`/tmp` vs `/private/tmp`).
fn forms(p: &Path) -> Vec<PathBuf> {
    let mut v = vec![p.to_path_buf()];
    if let Ok(c) = std::fs::canonicalize(p) {
        if c != p {
            v.push(c);
        }
    }
    v
}

/// Runs git: call off the hub thread.
fn scan_repos(repos: &[Repo]) -> Vec<RepoDirs> {
    repos
        .iter()
        .map(|r| {
            let main = PathBuf::from(&r.path);
            let listed = crate::git::git(&main, &["worktree", "list", "--porcelain"]).map(|o| o.stdout).unwrap_or_default();
            let linked: Vec<PathBuf> = listed.lines().filter_map(|l| l.strip_prefix("worktree ")).map(PathBuf::from).filter(|p| forms(&main).iter().all(|m| m != p)).collect();
            RepoDirs { name: r.name.clone(), base: r.base.clone(), main, linked }
        })
        .collect()
}

fn all_dirs(scanned: &[RepoDirs]) -> Vec<PathBuf> {
    scanned.iter().flat_map(|r| std::iter::once(&r.main).chain(r.linked.iter()).flat_map(|p| forms(p))).collect()
}

/// Which repository a directory belongs to, where in it, and whether it is the project folder.
fn place_of(cwd: &Path, scanned: &[RepoDirs]) -> Option<(String, String, bool)> {
    let cwd_forms = forms(cwd);
    let inside = |dir: &Path| forms(dir).iter().any(|d| cwd_forms.iter().any(|c| c == d || c.starts_with(d)));
    let equal = |dir: &Path| forms(dir).iter().any(|d| cwd_forms.iter().any(|c| c == d));
    // A linked worktree may sit inside the main checkout: test those first.
    for r in scanned {
        if r.linked.iter().any(|l| inside(l)) {
            return Some((r.name.clone(), "linked worktree".into(), true));
        }
    }
    for r in scanned {
        if equal(&r.main) {
            return Some((r.name.clone(), "main checkout".into(), false));
        }
        if inside(&r.main) {
            return Some((r.name.clone(), "subfolder".into(), true));
        }
    }
    None
}

fn row_for(provider: &str, store: &SessionStore, s: &loom_engine::sessions::NativeSession, scanned: &[RepoDirs]) -> Option<ImportRow> {
    let (repo, place, differs) = place_of(&s.cwd, scanned)?;
    let exists = s.cwd.is_dir();
    let resumable = exists && store.resumes;
    let kind = if resumable {
        format!("resumes the {provider} session")
    } else if !exists {
        "read-only: its folder no longer exists".to_owned()
    } else {
        format!("read-only: {provider} cannot resume it")
    };
    Some(ImportRow { provider: provider.to_owned(), session_id: s.id.clone(), file: s.file.to_string_lossy().into_owned(), cwd: s.cwd.to_string_lossy().into_owned(), first_prompt: s.first_prompt.clone(), last_active: s.last_active, branch: s.branch.clone(), repo, place, differs, resumable, kind })
}

/// The import list for a project: every store's sessions in the project's repositories, newest
/// first, without the ones a Loom thread already holds. Runs off the hub thread.
fn list_job(stores: &[(String, SessionStore)], repos: &[Repo], bound: &HashSet<String>) -> Vec<ImportRow> {
    let scanned = scan_repos(repos);
    let dirs = all_dirs(&scanned);
    let mut rows: Vec<ImportRow> = Vec::new();
    for (provider, store) in stores {
        for s in store.list(&dirs) {
            if bound.contains(&s.id) {
                continue;
            }
            if let Some(r) = row_for(provider, store, &s, &scanned) {
                rows.push(r);
            }
        }
    }
    rows.sort_by(|a, b| b.last_active.cmp(&a.last_active).then_with(|| a.session_id.cmp(&b.session_id)));
    rows
}

/// Read one session for import. Runs off the hub thread.
fn read_job(provider: &str, store: &SessionStore, file: &Path, repos: &[Repo]) -> Result<ImportReady, String> {
    // Only records inside the provider's own store are read.
    let in_store = forms(&store.root).iter().any(|root| forms(file).iter().any(|f| f.starts_with(root)));
    if !in_store {
        return Err(format!("that file is not in the {provider} session store"));
    }
    let record = store.read(file).map_err(|e| format!("{e:#}"))?;
    if record.id.is_empty() || record.cwd.as_os_str().is_empty() {
        return Err("the record does not say which session or folder it belongs to".into());
    }
    if !record.entries.iter().any(|e| e.kind == EntryKind::User) {
        return Err("the record holds no conversation".into());
    }
    let scanned = scan_repos(repos);
    let first = record.entries.iter().find(|e| e.kind == EntryKind::User).map(|e| loom_engine::sessions::one_line(&e.text, 200)).unwrap_or_default();
    let mtime = std::fs::metadata(file).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
    let native = loom_engine::sessions::NativeSession { provider: provider.to_owned(), id: record.id.clone(), file: file.to_path_buf(), cwd: record.cwd.clone(), first_prompt: first, last_active: mtime, branch: None };
    let row = row_for(provider, store, &native, &scanned).ok_or_else(|| format!("its folder {} is not in this project's repositories", record.cwd.display()))?;
    // A linked worktree on its own branch is reviewable against the repository's base branch,
    // from the commit where the two meet (git's answer, not a guess). Anything else is not.
    let mut review = None;
    if row.place == "linked worktree" && row.resumable {
        if let (Some(r), Ok(branch)) = (scanned.iter().find(|r| r.name == row.repo), crate::git::current_branch(&record.cwd)) {
            let base = if r.base.is_empty() { crate::git::current_branch(&r.main).unwrap_or_default() } else { r.base.clone() };
            if !base.is_empty() && branch != base {
                if let Ok(o) = crate::git::git(&r.main, &["merge-base", &base, &branch]) {
                    let oid = o.stdout.trim().to_owned();
                    if o.ok && !oid.is_empty() {
                        review = Some((branch, base, oid));
                    }
                }
            }
        }
    }
    Ok(ImportReady { row, record, review })
}

/// The spawn of an imported thread while it is still on the imported session: continue that
/// record (pi resumes by file), and pass no name (Loom does not rename the user's session).
pub(crate) fn adjust_spec(t: &ThreadMeta, mut spec: SessionSpec) -> SessionSpec {
    if let Some(i) = t.imported.as_ref().filter(|i| i.provider == t.provider && i.session_id == t.native_session_id) {
        spec.name = String::new();
        spec.session_file = i.session_file.as_ref().map(PathBuf::from);
    }
    spec
}

/// Why an imported thread has no file snapshots (it works in a folder Loom did not create).
pub(crate) fn no_snapshots(t: &ThreadMeta) -> Option<String> {
    t.imported.as_ref()?;
    Some(format!("This thread was imported and works in {}, which Loom did not create. Loom checkpoints its chat only: no file snapshots and no file revert, and Loom never creates, removes or cleans anything in that folder.", t.cwd))
}

impl Hub {
    /// Every native session a Loom thread holds (current, earlier segments, imported).
    fn bound_sessions(&self) -> HashSet<String> {
        let mut out = HashSet::new();
        for p in self.projects.values() {
            for t in p.threads.values() {
                out.insert(t.native_session_id.clone());
                out.extend(t.segments.iter().map(|s| s.native_session_id.clone()));
                if let Some(i) = &t.imported {
                    out.insert(i.session_id.clone());
                }
            }
            out.extend(p.importing.iter().cloned());
        }
        out
    }

    fn session_stores(&self) -> Vec<(String, SessionStore)> {
        let mut v: Vec<(String, SessionStore)> = ["claude", "pi"].iter().filter_map(|id| self.providers.get(*id).and_then(|p| p.session_store()).map(|s| ((*id).to_owned(), s))).collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// Start listing the project's importable sessions (the answer arrives as `HubMsg::ImportList`).
    pub(crate) fn list_imports(&mut self, slug: &str) {
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.import_seq += 1;
        let seq = p.import_seq;
        let repos = p.meta.repos.clone();
        let stores = self.session_stores();
        let bound = self.bound_sessions();
        self.emit(UiEvent::Imports { slug: slug.to_owned(), rows: Vec::new(), loading: true });
        let tx = self.tx.clone();
        let s = slug.to_owned();
        std::thread::Builder::new()
            .name("loom-import-list".into())
            .spawn(move || {
                let rows = list_job(&stores, &repos, &bound);
                let _ = tx.send(HubMsg::ImportList { slug: s, seq, rows });
            })
            .expect("spawn import list");
    }

    pub(crate) fn on_import_list(&mut self, slug: &str, seq: u64, rows: Vec<ImportRow>) {
        // Fenced: only the newest listing is shown; a thread bound since is left out.
        if self.projects.get(slug).is_none_or(|p| p.import_seq != seq) {
            return;
        }
        let bound = self.bound_sessions();
        let rows = rows.into_iter().filter(|r| !bound.contains(&r.session_id)).collect();
        self.emit(UiEvent::Imports { slug: slug.to_owned(), rows, loading: false });
    }

    /// Import one session: read it off the hub thread, then bind a thread to it.
    pub(crate) fn import_session(&mut self, slug: &str, provider: &str, session_id: &str, file: &Path) {
        if !self.accepting(slug) {
            return;
        }
        if self.bound_sessions().contains(session_id) {
            self.toast("That session is already a Loom thread.");
            return;
        }
        let Some(store) = self.providers.get(provider).and_then(|p| p.session_store()) else {
            self.toast(format!("Not imported: {provider} has no session store Loom can read."));
            return;
        };
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.importing.insert(session_id.to_owned());
        let repos = p.meta.repos.clone();
        let tx = self.tx.clone();
        let (s, prov, sid, f) = (slug.to_owned(), provider.to_owned(), session_id.to_owned(), file.to_path_buf());
        std::thread::Builder::new()
            .name("loom-import-read".into())
            .spawn(move || {
                let result = read_job(&prov, &store, &f, &repos);
                let _ = tx.send(HubMsg::ImportRead { slug: s, session_id: sid, result });
            })
            .expect("spawn import read");
    }

    /// The session was read: create the thread bound to it. Nothing is sent.
    pub(crate) fn on_import_read(&mut self, slug: &str, session_id: &str, result: Result<ImportReady, String>) {
        let now = self.now();
        if let Some(p) = self.projects.get_mut(slug) {
            p.importing.remove(session_id);
        }
        let ready = match result {
            Ok(r) if r.record.id == session_id => r,
            Ok(_) => return self.toast("Not imported: the record belongs to a different session than the one listed."),
            Err(e) => return self.toast(format!("Not imported: {e}.")),
        };
        if self.bound_sessions().contains(session_id) {
            return self.toast("That session is already a Loom thread.");
        }
        let Some(p) = self.projects.get_mut(slug) else { return };
        let ImportReady { row, record, review } = ready;
        let tid = format!("t-{:04}", p.meta.next_thread);
        p.meta.next_thread += 1;
        let title = record.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| row.first_prompt.clone());
        let title = clip(title.trim().lines().next().unwrap_or("Imported session"), 60);
        let read_only = !row.resumable;
        let note = if read_only { row.kind.trim_start_matches("read-only: ").to_owned() } else { String::new() };
        let (branch, base, base_oid) = match &review {
            Some((b, base, oid)) => (Some(b.clone()), Some(base.clone()), Some(oid.clone())),
            None => (None, None, None),
        };
        let meta = ThreadMeta {
            id: tid.clone(),
            title: title.clone(),
            state: ThreadState::Idle,
            reason: if read_only { format!("Read-only import: {note}") } else { String::new() },
            provider: row.provider.clone(),
            native_session_id: record.id.clone(),
            model: p.meta.threads.model.clone(),
            effort: p.meta.threads.effort.clone(),
            kind: "code".into(),
            repo: Some(row.repo.clone()),
            base,
            base_oid,
            branch,
            cwd: row.cwd.clone(),
            origin: "import".into(),
            created: now,
            updated: now,
            resolved_at: None,
            turns: 0,
            // The session exists: the first spawn resumes it.
            started: true,
            memory_rev: String::new(),
            context_hash: String::new(),
            git: GitFacts::default(),
            last_report: String::new(),
            // Usage baseline: the cumulative cost the CLI will continue from. The first turn's
            // row is the difference, never the session's earlier spend.
            cost_checkpoint_usd: record.cost_total.unwrap_or(0.0),
            limit_resets_at: None,
            run_seq: 0,
            pending_prompt: false,
            allowed_tools: Vec::new(),
            // Nothing to prepare: the directory is the session's own.
            prepared: true,
            limit_continued: false,
            limit_park: None,
            reseed: false,
            checkpoint_tree: None,
            segments: Vec::new(),
            seed_packet: None,
            fanout: None,
            pr: None,
            archived: false,
            work_secs: 0,
            imported: Some(Imported {
                provider: row.provider.clone(),
                session_id: record.id.clone(),
                source: row.file.clone(),
                at: now,
                items: 0,
                read_only,
                note: note.clone(),
                session_file: (row.provider == "pi").then(|| row.file.clone()),
            }),
        };
        // The transcript, rendered from the session record (bounded).
        let skipped = record.entries.len().saturating_sub(IMPORT_ITEMS);
        let mut items: Vec<TranscriptItem> = Vec::new();
        fn push(items: &mut Vec<TranscriptItem>, now: i64, kind: &str, text: String, ts: i64, f: &dyn Fn(&mut TranscriptItem)) {
            let n = items.len() as u64 + 1;
            let mut it = TranscriptItem { n, ts: if ts > 0 { ts } else { now }, kind: kind.to_owned(), text, tool: String::new(), id: String::new(), status: String::new(), detail: String::new(), ..Default::default() };
            f(&mut it);
            items.push(it);
        }
        if skipped > 0 {
            push(&mut items, now, "system", format!("{skipped} earlier item{} of this session {} not shown here; {} in the {} CLI's own record.", if skipped == 1 { "" } else { "s" }, if skipped == 1 { "is" } else { "are" }, if skipped == 1 { "it stays" } else { "they stay" }, row.provider), now, &|_| {});
        }
        for e in record.entries.iter().skip(skipped) {
            match e.kind {
                EntryKind::User => push(&mut items, now, "user", e.text.clone(), e.ts, &|i| i.status = "sent".into()),
                EntryKind::Assistant => push(&mut items, now, "assistant", e.text.clone(), e.ts, &|_| {}),
                EntryKind::Tool => push(&mut items, now, "tool", e.text.clone(), e.ts, &|i| {
                    i.tool = e.tool.clone();
                    i.id = e.tool_id.clone();
                    i.detail = e.detail.clone();
                    i.status = if !e.finished { "interrupted".into() } else if e.is_error { "error".into() } else { "ok".into() };
                }),
            }
        }
        let copied = items.len() as u64;
        let tail = if read_only { format!("It is read-only here ({note}); continue it as a new thread.") } else { format!("Your next message continues that same {} session.", row.provider) };
        push(&mut items, now, "import", format!("Imported from the {} CLI's session {}, which worked in {}. Everything above comes from the CLI's own record. {tail}", row.provider, record.id, row.cwd), now, &|i| {
            i.id = record.id.clone();
            i.tool = row.provider.clone();
            i.status = if read_only { "read_only".into() } else { "resumable".into() };
        });
        let mut meta = meta;
        if let Some(i) = meta.imported.as_mut() {
            i.items = copied;
        }
        let dir = self.store.thread_dir(slug, &tid);
        let _ = std::fs::create_dir_all(dir.join("outbox"));
        let _ = std::fs::create_dir_all(dir.join("reports"));
        if let Err(e) = store::write_jsonl(&self.store.transcript_path(slug, &tid), &items) {
            self.toast(format!("Not imported: the transcript could not be saved ({e})."));
            return;
        }
        let Some(p) = self.projects.get_mut(slug) else { return };
        p.threads.insert(tid.clone(), meta);
        self.save_project(slug);
        self.save_thread(slug, &tid);
        // The card records what the imported session was first asked.
        let asked = items.iter().find(|i| i.kind == "user").map(|i| i.text.trim().to_owned()).unwrap_or_default();
        self.conv_push(slug, "thread_card", title.clone(), |e| {
            e.thread = Some(tid.clone());
            e.asked = asked;
        });
        // Checkpoints begin here: the chat as imported (no file snapshot, see `no_snapshots`).
        self.checkpoint(slug, &tid, "import", "Imported: checkpoints begin here");
        self.emit_threads(slug);
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.clone(), text: format!("imported from the {} CLI", row.provider) });
        // Refresh the list: the imported session is no longer offered.
        self.list_imports(slug);
    }

    /// Why a message cannot be sent to this thread (a read-only import), in words.
    pub(crate) fn import_refusal(&self, slug: &str, tid: &str) -> Option<String> {
        let t = self.projects.get(slug)?.threads.get(tid)?;
        let i = t.imported.as_ref().filter(|i| i.read_only)?;
        Some(format!("\"{}\" is a read-only import ({}), so it cannot be sent messages. Use Continue as new thread.", clip(&t.title, 60), i.note))
    }

    /// "Continue as new thread" on a read-only import: the summary one-shot and packet of a
    /// handoff (Q1), delivered to a fresh ordinary thread instead of switching this one.
    pub(crate) fn continue_import(&mut self, slug: &str, tid: &str) {
        if !self.accepting(slug) {
            return;
        }
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        if !t.imported.as_ref().is_some_and(|i| i.read_only) {
            return self.toast("Only a read-only import continues as a new thread; this one resumes its own session.");
        }
        if self.handoff_preparing(slug, tid) {
            return self.toast("A new thread is already being prepared from this import.");
        }
        let to = self.projects.get(slug).map(|p| p.meta.threads.provider.clone()).unwrap_or_else(|| "claude".into());
        let usable = self.providers.contains_key(&to) && self.probes.iter().find(|p| p.provider == to).is_none_or(|p| p.usable());
        if !usable {
            return self.toast(format!("Not continued: {to} is not available."));
        }
        self.launch_handoff(slug, tid, &t, to, true);
    }

    /// The packet is ready: start the new thread with it on its first message.
    pub(crate) fn finish_continue_import(&mut self, slug: &str, tid: &str, n: u64, packet: &str, to: &str, author: &str) {
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else { return };
        let from = t.imported.as_ref().map(|i| i.provider.clone()).unwrap_or_else(|| t.provider.clone());
        if let Some(p) = self.projects.get_mut(slug) {
            p.pending_seed = Some(packet.to_owned());
        }
        let prompt = format!("Continue the work of the imported {from} session \"{}\" from where it stopped. What it covered is in the handoff packet above.", t.title);
        let new = self.start_thread(slug, &format!("{} (continued)", t.title), &prompt, t.repo.as_deref(), None, Some("code"), Some(to), None, None, "import");
        if let Some(p) = self.projects.get_mut(slug) {
            p.pending_seed = None;
        }
        let Some(new) = new else {
            self.tr_update(slug, tid, |i| i.n == n, |i| {
                i.status = "failed".into();
                i.detail = "The new thread could not be started; see the conversation for why.".into();
            });
            return;
        };
        self.tr_update(slug, tid, |i| i.n == n, |i| {
            i.status = "done".into();
            i.text = packet.to_owned();
            i.detail = format!("Continued as a new thread, {new}. {author}");
        });
        self.emit(UiEvent::ThreadNote { slug: slug.to_owned(), tid: tid.to_owned(), text: format!("continued as a new thread on {to}") });
    }

    /// A thread being created by `finish_continue_import` gets its packet before anything is sent.
    pub(crate) fn take_pending_seed(&mut self, slug: &str, tid: &str) {
        let Some(packet) = self.projects.get_mut(slug).and_then(|p| p.pending_seed.take()) else { return };
        let dir = self.store.thread_dir(slug, tid).join("handoffs");
        let _ = std::fs::create_dir_all(&dir);
        if store::write_atomic(&dir.join("001.md"), packet.as_bytes()).is_ok() {
            if let Some(t) = self.thread_mut(slug, tid) {
                t.seed_packet = Some("001.md".into());
            }
            self.save_thread(slug, tid);
        }
    }
}
