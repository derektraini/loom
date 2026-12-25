//! Hub handlers for the per-project Lasting Principles shelf (`principles.json` + `principles/*.md`).

use super::{Hub, UiEvent};
use crate::principles::{
    ENTRY_DIGEST_MAX_BYTES, MAX_PRINCIPLES, PrincipleEntry, PrincipleSource, PrinciplesOp,
    build_views, default_title_for_path, extract_digest, fnv1a_hex,
    format_brief_section, refresh_entry_from_disk, safe_doc_filename, safe_rel_path,
    truncate_utf8, unique_id,
};
use std::path::Path;

impl Hub {
    pub(crate) fn emit_principles(&self, slug: &str) {
        let Some(p) = self.projects.get(slug) else { return };
        let reg = self.store.principles(slug);
        let project_dir = self.store.project_dir(slug);
        let entries = build_views(&reg, &p.meta.repos, &project_dir);
        let digest_preview = format_brief_section(&reg, &p.meta.repos, &project_dir);
        let digest_bytes = digest_preview.len();
        self.emit(UiEvent::Principles {
            slug: slug.to_owned(),
            entries,
            digest_bytes,
            digest_preview,
        });
    }

    pub(crate) fn handle_principles_op(&mut self, slug: &str, op: PrinciplesOp) {
        if !self.projects.contains_key(slug) {
            if matches!(op, PrinciplesOp::SaveProjectDoc { .. }) {
                self.emit(UiEvent::PrincipleDocSaved {
                    slug: slug.to_owned(),
                    ok: false,
                    error: Some("project not found".to_owned()),
                });
            }
            return;
        }
        match op {
            PrinciplesOp::LinkRepoFile { repo, rel_path, title } => self.op_link_principle(slug, &repo, &rel_path, title.as_deref()),
            PrinciplesOp::SaveProjectDoc { file, title, content, always_inject } => self.op_save_project_doc(slug, &file, &title, &content, always_inject),
            PrinciplesOp::SetAlwaysInject { id, always_inject } => self.op_set_always(slug, &id, always_inject),
            PrinciplesOp::UpdateDigest { id, title, digest, custom } => self.op_update_digest(slug, &id, title, &digest, custom),
            PrinciplesOp::Remove { id } => self.op_remove_principle(slug, &id),
            PrinciplesOp::RefreshAll => self.op_refresh_principles(slug),
            PrinciplesOp::RestoreRemoved { entry, index, doc_content } => self.op_restore_removed(slug, *entry, index, doc_content),
        }
    }

    fn op_link_principle(&mut self, slug: &str, repo: &str, rel_path: &str, title: Option<&str>) {
        match self.link_repo_principle(slug, repo, rel_path, title) {
            Ok((linked_title, already)) => {
                self.emit_principles(slug);
                self.recompute_diagnostics(slug);
                let msg = if already { format!("Refreshed {linked_title} in Lasting principles") } else { format!("Linked {linked_title} to Lasting principles") };
                self.toast(msg);
            }
            Err(e) => self.toast(format!("Could not link principle: {e}")),
        }
    }

    fn op_save_project_doc(&mut self, slug: &str, file: &str, title: &str, content: &str, always_inject: bool) {
        match self.save_project_principle_doc(slug, file, title, content, always_inject) {
            Ok(saved_title) => {
                self.emit_principles(slug);
                self.recompute_diagnostics(slug);
                self.emit(UiEvent::PrincipleDocSaved { slug: slug.to_owned(), ok: true, error: None });
                self.toast(format!("Saved principle \"{saved_title}\""));
            }
            Err(e) => {
                self.emit(UiEvent::PrincipleDocSaved { slug: slug.to_owned(), ok: false, error: Some(e.to_string()) });
                self.toast(format!("Could not save principle: {e}"));
            }
        }
    }

    fn op_set_always(&mut self, slug: &str, id: &str, always_inject: bool) {
        let mut reg = self.store.principles(slug);
        let next_seq = reg.next_seq.saturating_add(1);
        if let Some(entry) = reg.entries.iter_mut().find(|e| e.id == id) {
            entry.always_inject = always_inject;
            entry.seq = next_seq;
            reg.next_seq = next_seq;
            if let Err(e) = self.store.save_principles(slug, &reg) { self.toast(format!("Could not save principles: {e}")); return; }
            self.emit_principles(slug);
        }
    }

    fn op_update_digest(&mut self, slug: &str, id: &str, title: Option<String>, digest: &str, custom: bool) {
        let mut reg = self.store.principles(slug);
        let next_seq = reg.next_seq.saturating_add(1);
        if let Some(entry) = reg.entries.iter_mut().find(|e| e.id == id) {
            if let Some(t) = title.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) { entry.title = t; }
            entry.digest = truncate_utf8(digest.trim(), ENTRY_DIGEST_MAX_BYTES);
            entry.custom_digest = custom;
            entry.updated_at = self.now();
            entry.seq = next_seq;
            reg.next_seq = next_seq;
            if let Err(e) = self.store.save_principles(slug, &reg) { self.toast(format!("Could not save principle digest: {e}")); return; }
            self.emit_principles(slug);
            self.toast("Saved principle digest");
        }
    }

    fn op_remove_principle(&mut self, slug: &str, id: &str) {
        let mut next = self.store.principles(slug);
        let Some(pos) = next.entries.iter().position(|e| e.id == id) else { return };
        let removed = next.entries.remove(pos);
        let doc_content = match &removed.source {
            PrincipleSource::ProjectDoc { file } => {
                let existing = self.store.read_principle_doc(slug, file);
                let _ = self.store.remove_principle_doc(slug, file);
                existing
            }
            PrincipleSource::RepoFile { .. } => None,
        };
        if let Err(e) = self.store.save_principles(slug, &next) { self.toast(format!("Could not remove principle: {e}")); return; }
        self.emit_principles(slug);
        self.recompute_diagnostics(slug);
        self.emit(UiEvent::PrinciplesUndo {
            slug: slug.to_owned(),
            label: format!("Removed \"{}\"", removed.title),
            entry: Box::new(removed),
            index: pos,
            doc_content,
        });
    }

    fn op_refresh_principles(&mut self, slug: &str) {
        let Some(repos) = self.projects.get(slug).map(|p| p.meta.repos.clone()) else { return };
        let (project_dir, now) = (self.store.project_dir(slug), self.now());
        let mut reg = self.store.principles(slug);
        let mut refreshed = 0usize;
        let mut next_seq = reg.next_seq;
        for e in &mut reg.entries {
            let prev = (e.full_bytes, e.content_hash.clone(), e.digest.clone());
            if refresh_entry_from_disk(e, &repos, &project_dir, now) {
                refreshed += 1;
                if (e.full_bytes, e.content_hash.as_str(), e.digest.as_str()) != (prev.0, prev.1.as_str(), prev.2.as_str()) {
                    next_seq = next_seq.saturating_add(1);
                    e.seq = next_seq;
                }
            }
        }
        reg.next_seq = next_seq;
        if let Err(e) = self.store.save_principles(slug, &reg) { self.toast(format!("Could not refresh principles: {e}")); return; }
        self.emit_principles(slug);
        self.toast(format!("Refreshed {} digest{}", refreshed, if refreshed == 1 { "" } else { "s" }));
    }

    /// Surgically re-insert ONLY the removed entry and its doc without clobbering entries added
    /// after Remove; refuses if the entry id or local doc file already exists (Safeguard #9).
    fn op_restore_removed(&mut self, slug: &str, entry: PrincipleEntry, index: usize, doc_content: Option<String>) {
        let mut reg = self.store.principles(slug);
        if reg.entries.iter().any(|e| e.id == entry.id) {
            self.toast(format!("Could not restore \"{}\": an entry with id `{}` already exists.", entry.title, entry.id));
            return;
        }
        if let PrincipleSource::ProjectDoc { file } = &entry.source {
            let file_in_reg = reg.entries.iter().any(|e| matches!(&e.source, PrincipleSource::ProjectDoc { file: f } if f.eq_ignore_ascii_case(file)));
            let file_on_disk = self.store.principle_doc_path(slug, file).exists();
            if file_in_reg || file_on_disk {
                self.toast(format!("Could not restore \"{}\": `principles/{file}` already exists.", entry.title));
                return;
            }
            if let Some(text) = doc_content
                && let Err(e) = self.store.save_principle_doc(slug, file, &text)
            {
                self.toast(format!("Could not restore principle file: {e}"));
                return;
            }
        }
        let pos = index.min(reg.entries.len());
        reg.entries.insert(pos, entry);
        if let Err(e) = self.store.save_principles(slug, &reg) { self.toast(format!("Could not restore principles: {e}")); return; }
        self.emit_principles(slug);
        self.recompute_diagnostics(slug);
        self.toast("Restored Lasting principle");
    }

    /// Idempotently link a repository file in `projects/<slug>/principles.json`.
    /// Returns `(title, already_linked)`.
    pub(crate) fn link_repo_principle(
        &self,
        slug: &str,
        repo: &str,
        rel_path: &str,
        title: Option<&str>,
    ) -> anyhow::Result<(String, bool)> {
        let p = self.projects.get(slug).ok_or_else(|| anyhow::anyhow!("project not found"))?;
        let clean_rel = safe_rel_path(rel_path)?;
        let repo_meta = p
            .meta
            .repos
            .iter()
            .find(|r| r.name == repo)
            .ok_or_else(|| anyhow::anyhow!("repository `{repo}` is not in this project"))?;
        let abs = crate::principles::resolve_contained_repo_file(Path::new(&repo_meta.path), &clean_rel)?;
        let bytes = std::fs::read(&abs).map_err(|e| anyhow::anyhow!("cannot read {}: {e}", abs.display()))?;
        let text = String::from_utf8_lossy(&bytes);
        let digest = extract_digest(&text, ENTRY_DIGEST_MAX_BYTES);
        let hash = fnv1a_hex(&bytes);
        let now = self.now();
        let resolved_title = title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| default_title_for_path(&clean_rel));

        let mut reg = self.store.principles(slug);
        if reg.version == 0 {
            reg.version = 1;
        }
        let next_seq = reg.next_seq.saturating_add(1);
        if let Some(existing) = reg.entries.iter_mut().find(|e| {
            matches!(&e.source, PrincipleSource::RepoFile { repo: r, rel_path: rp } if r == repo && rp.eq_ignore_ascii_case(&clean_rel))
        }) {
            existing.full_bytes = bytes.len() as u64;
            existing.content_hash = hash;
            existing.updated_at = now;
            existing.seq = next_seq;
            if !existing.custom_digest {
                existing.digest = digest;
            }
            let out_title = existing.title.clone();
            reg.next_seq = next_seq;
            self.store.save_principles(slug, &reg)?;
            return Ok((out_title, true));
        }
        anyhow::ensure!(reg.entries.len() < MAX_PRINCIPLES, "at most {MAX_PRINCIPLES} lasting principles per project");
        let id = unique_id(&reg, &resolved_title);
        reg.next_seq = next_seq;
        reg.entries.push(PrincipleEntry {
            id,
            title: resolved_title.clone(),
            source: PrincipleSource::RepoFile { repo: repo.to_owned(), rel_path: clean_rel },
            always_inject: true,
            digest,
            custom_digest: false,
            full_bytes: bytes.len() as u64,
            content_hash: hash,
            updated_at: now,
            seq: next_seq,
        });
        self.store.save_principles(slug, &reg)?;
        Ok((resolved_title, false))
    }

    fn save_project_principle_doc(
        &self,
        slug: &str,
        file: &str,
        title: &str,
        content: &str,
        always_inject: bool,
    ) -> anyhow::Result<String> {
        let clean_file = safe_doc_filename(file)?;
        let resolved_title = if title.trim().is_empty() {
            default_title_for_path(&clean_file)
        } else {
            title.trim().to_owned()
        };
        let mut reg = self.store.principles(slug);
        if reg.version == 0 {
            reg.version = 1;
        }
        let exists_in_reg = reg.entries.iter().any(|e| {
            matches!(&e.source, PrincipleSource::ProjectDoc { file: f } if f.eq_ignore_ascii_case(&clean_file))
        });
        let exists_on_disk = self.store.principle_doc_path(slug, &clean_file).exists();
        anyhow::ensure!(
            !exists_in_reg && !exists_on_disk,
            "a principle doc named `{clean_file}` already exists; pick another file name or remove it first"
        );
        anyhow::ensure!(reg.entries.len() < MAX_PRINCIPLES, "at most {MAX_PRINCIPLES} lasting principles per project");
        self.store.save_principle_doc(slug, &clean_file, content)?;
        let bytes = content.as_bytes();
        let digest = extract_digest(content, ENTRY_DIGEST_MAX_BYTES);
        let hash = fnv1a_hex(bytes);
        let now = self.now();
        let id = unique_id(&reg, &resolved_title);
        let next_seq = reg.next_seq.saturating_add(1);
        reg.next_seq = next_seq;
        reg.entries.push(PrincipleEntry {
            id,
            title: resolved_title.clone(),
            source: PrincipleSource::ProjectDoc { file: clean_file },
            always_inject,
            digest,
            custom_digest: false,
            full_bytes: bytes.len() as u64,
            content_hash: hash,
            updated_at: now,
            seq: next_seq,
        });
        self.store.save_principles(slug, &reg)?;
        Ok(resolved_title)
    }

    pub(crate) fn principles_brief_section(&self, slug: &str) -> String {
        let Some(p) = self.projects.get(slug) else { return String::new() };
        let reg = self.store.principles(slug);
        format_brief_section(&reg, &p.meta.repos, &self.store.project_dir(slug))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::HubOptions;
    use crate::model::{Project, Repo};
    use std::sync::{Arc, Mutex};

    fn last_stale(events: &Arc<Mutex<Vec<UiEvent>>>) -> Option<bool> {
        events.lock().unwrap().iter().rev().find_map(|e| {
            if let UiEvent::Principles { entries, .. } = e { entries.first().map(|v| v.stale) } else { None }
        })
    }

    #[test]
    fn hub_principles_link_detects_staleness_refreshes_and_undoes_remove() {
        let dir = std::env::temp_dir().join(format!("loom-prin-hub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo_dir = dir.join("repo-loom");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let mut big_doc = String::from("# Design System\n\n**The Five Inks Rule.** Only five state inks exist.\n");
        for i in 0..2_500 { big_doc.push_str(&format!("- Rule detail line {i} covering typography and warm linen surfaces.\n")); }
        assert!(big_doc.len() > 100_000);
        let design_path = repo_dir.join("DESIGN.md");
        std::fs::write(&design_path, &big_doc).unwrap();

        let events = Arc::new(Mutex::new(Vec::<UiEvent>::new()));
        let sink = events.clone();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut opts = HubOptions::new(&dir, Box::new(move |e| sink.lock().unwrap().push(e)));
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        let mut hub = Hub::new(opts, tx);
        let p = Project {
            id: "p1".into(), slug: "demo".into(), name: "Demo".into(),
            repos: vec![Repo { name: "loom".into(), path: repo_dir.to_string_lossy().into_owned(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() }],
            ..Default::default()
        };
        hub.store.save_project(&p).unwrap();
        hub.load_project("demo");

        hub.handle_principles_op("demo", PrinciplesOp::LinkRepoFile { repo: "loom".into(), rel_path: "DESIGN.md".into(), title: None });
        let brief_section = hub.principles_brief_section("demo");
        assert!(brief_section.contains("Design Rules") && brief_section.contains("loom/DESIGN.md"));
        assert!(brief_section.len() <= crate::principles::DIGEST_MAX_BYTES);

        std::fs::write(&design_path, format!("{big_doc}\n**The New Invariant Rule.** Keep zero CLS.\n")).unwrap();
        hub.emit_principles("demo");
        assert_eq!(last_stale(&events), Some(true));
        hub.handle_principles_op("demo", PrinciplesOp::RefreshAll);
        assert_eq!(last_stale(&events), Some(false));

        hub.handle_principles_op("demo", PrinciplesOp::SaveProjectDoc { file: "product.md".into(), title: "Product Principles".into(), content: "- Coordinator is home\n".into(), always_inject: true });
        assert_eq!(hub.store.principles("demo").entries.len(), 2);
        let prod_id = hub.store.principles("demo").entries[1].id.clone();
        hub.handle_principles_op("demo", PrinciplesOp::Remove { id: prod_id });
        assert!(hub.store.read_principle_doc("demo", "product.md").is_none());

        let (removed_entry, removed_idx, removed_doc) = events.lock().unwrap().iter().rev().find_map(|e| {
            if let UiEvent::PrinciplesUndo { entry, index, doc_content, .. } = e { Some((entry.clone(), *index, doc_content.clone())) } else { None }
        }).expect("expected PrinciplesUndo");
        // Adding another doc between Remove and Undo must survive RestoreRemoved (Safeguard #9).
        hub.handle_principles_op("demo", PrinciplesOp::SaveProjectDoc { file: "ops.md".into(), title: "Ops".into(), content: "- Keep logs\n".into(), always_inject: true });
        hub.handle_principles_op("demo", PrinciplesOp::RestoreRemoved { entry: removed_entry.clone(), index: removed_idx, doc_content: removed_doc.clone() });
        assert_eq!(hub.store.principles("demo").entries.len(), 3);
        assert!(hub.store.read_principle_doc("demo", "product.md").unwrap().contains("Coordinator is home"));
        assert!(hub.store.read_principle_doc("demo", "ops.md").unwrap().contains("Keep logs"));
        // Saving a new doc over an existing file must refuse without overwriting and emit ok=false (Safeguard #18).
        hub.handle_principles_op("demo", PrinciplesOp::SaveProjectDoc { file: "product.md".into(), title: "Product Principles".into(), content: "- OVERWRITTEN\n".into(), always_inject: true });
        assert!(hub.store.read_principle_doc("demo", "product.md").unwrap().contains("Coordinator is home"));
        let last_save = events.lock().unwrap().iter().rev().find_map(|e| {
            if let UiEvent::PrincipleDocSaved { ok, error, .. } = e { Some((*ok, error.clone())) } else { None }
        });
        assert!(matches!(last_save, Some((false, Some(ref msg))) if msg.contains("already exists")), "expected ok=false save event: {last_save:?}");
        // Restoring again when file/id already exists must refuse without overwriting.
        hub.handle_principles_op("demo", PrinciplesOp::RestoreRemoved { entry: removed_entry, index: removed_idx, doc_content: Some("- STALE\n".into()) });
        assert!(hub.store.read_principle_doc("demo", "product.md").unwrap().contains("Coordinator is home"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn hub_principles_rejects_symlink_escape_on_link_refresh_view_and_brief() {
        let dir = std::env::temp_dir().join(format!("loom-prin-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo_dir = dir.join("repo-loom");
        let outside_dir = dir.join("outside-secrets");
        std::fs::create_dir_all(&repo_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();
        let secret = outside_dir.join("secret.md");
        std::fs::write(&secret, "# TOP SECRET\n- private token 12345\n").unwrap();
        std::os::unix::fs::symlink(&secret, repo_dir.join("DESIGN.md")).unwrap();
        let threat_path = repo_dir.join("THREAT_MODEL.md");
        std::fs::write(&threat_path, "# Threat Model\n- Never auto-merge.\n").unwrap();

        let (tx, _rx) = std::sync::mpsc::channel();
        let mut opts = HubOptions::new(&dir, Box::new(|_| {}));
        opts.providers = Some(Vec::new());
        opts.exclusive = false;
        let mut hub = Hub::new(opts, tx);
        let p = Project {
            id: "p1".into(), slug: "demo".into(), name: "Demo".into(),
            repos: vec![Repo { name: "loom".into(), path: repo_dir.to_string_lossy().into_owned(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() }],
            ..Default::default()
        };
        hub.store.save_project(&p).unwrap();
        hub.load_project("demo");

        // 1. Discovery skips symlinked DESIGN.md pointing outside repo.
        let cands = crate::principles::discover_repo_candidates(&p.repos, &hub.store.principles("demo"));
        assert!(!cands.iter().any(|(_, rel, _)| rel == "DESIGN.md"), "escaped symlink must not be offered");

        // 2. Link rejects symlink escape.
        let err = hub.link_repo_principle("demo", "loom", "DESIGN.md", None).unwrap_err();
        assert!(err.to_string().contains("escapes repository root"), "err={err}");

        // 3. Valid link swapped later to an outside symlink fails closed on refresh, view, and brief.
        hub.link_repo_principle("demo", "loom", "THREAT_MODEL.md", None).unwrap();
        std::fs::remove_file(&threat_path).unwrap();
        std::os::unix::fs::symlink(&secret, &threat_path).unwrap();
        let mut reg = hub.store.principles("demo");
        assert!(!refresh_entry_from_disk(&mut reg.entries[0], &p.repos, &hub.store.project_dir("demo"), 999));
        let views = build_views(&reg, &p.repos, &hub.store.project_dir("demo"));
        assert!(views[0].missing && views[0].abs_path.is_empty());
        let brief = format_brief_section(&reg, &p.repos, &hub.store.project_dir("demo"));
        assert!(!brief.contains("THREAT_MODEL.md") && !brief.contains("private token"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
