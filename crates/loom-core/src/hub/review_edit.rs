//! Off-actor 1-line inline nit edits on a thread's worktree from Review.
//!
//! Guards enforced before touching disk:
//! - thread exists, has a worktree branch, and is idle/reviewable (not Working, Landing, Resolved,
//!   holding a live slot, preparing a worktree/handoff, or waiting on a pending checkpoint);
//! - replacement is a single line with no `\r` or `\n`, and `line >= 1`;
//! - relative `path` has no `..` or root/prefix components, and its canonical path stays inside
//!   the canonical worktree root (blocking symlink escapes);
//! - CAS (`patch_single_line`) verifies the line still equals `expected` before an atomic sibling
//!   temp + rename write that preserves the file's permissions;
//! - success records a unique `CheckpointKind::ReviewEdit` ref (`{turn:04}-edit-{id}`), refreshes
//!   Review (`load_review`), emits `WriteOk { key: "nit-edit" }`, and toasts.

use super::*;
use crate::checkpoint::{CheckpointKind, patch_single_line};
use std::io::Write;
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const NIT_EDIT_KEY: &str = "nit-edit";

static EDIT_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Perform the canonical-path check, CAS single-line patch, and atomic sibling temp + rename
/// preserving file permissions on a background thread.
fn apply_line_edit(cwd: &Path, rel_path: &str, line: u32, expected: &str, replacement: &str) -> Result<(), String> {
    let canon_root = std::fs::canonicalize(cwd)
        .map_err(|e| format!("Could not resolve the thread worktree: {e}"))?;
    let canon_target = std::fs::canonicalize(canon_root.join(rel_path))
        .map_err(|e| format!("Could not open `{rel_path}` in the thread worktree: {e}"))?;
    if !canon_target.starts_with(&canon_root) || canon_target == canon_root {
        return Err(format!("Refusing to edit `{rel_path}` outside the thread worktree."));
    }
    let meta = std::fs::metadata(&canon_target)
        .map_err(|e| format!("Could not inspect `{rel_path}`: {e}"))?;
    if !meta.is_file() {
        return Err(format!("`{rel_path}` is not a regular file."));
    }
    let content = std::fs::read_to_string(&canon_target)
        .map_err(|e| format!("Could not read `{rel_path}` as UTF-8 text: {e}"))?;
    let updated = patch_single_line(&content, line, expected, replacement)?;

    let parent = canon_target
        .parent()
        .ok_or_else(|| format!("Invalid parent folder for `{rel_path}`."))?;
    let name = canon_target.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let seq = EDIT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.loom-edit-{}-{seq}.tmp", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(updated.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::set_permissions(&tmp, meta.permissions())?;
        std::fs::rename(&tmp, &canon_target)?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Could not save `{rel_path}`: {e}"));
    }
    Ok(())
}

impl Hub {
    fn nit_edit_err(&self, message: impl Into<String>) {
        self.emit(UiEvent::WriteError { key: NIT_EDIT_KEY.to_owned(), message: message.into() });
    }

    pub(crate) fn edit_diff_line(
        &mut self,
        slug: &str,
        tid: &str,
        path: String,
        line: u32,
        expected: String,
        replacement: String,
    ) {
        self.drain_completed_checkpoints();
        let Some(t) = self.projects.get(slug).and_then(|p| p.threads.get(tid)).cloned() else {
            return self.nit_edit_err("This thread no longer exists.");
        };
        if t.branch().is_none() {
            return self.nit_edit_err("Inline edits require a thread worktree branch.");
        }
        let key = (slug.to_owned(), tid.to_owned());
        let live_busy = self
            .projects
            .get(slug)
            .and_then(|p| p.live.get(tid))
            .is_some_and(Live::holds_slot);
        if matches!(t.state, ThreadState::Working | ThreadState::Landing | ThreadState::Resolved { .. })
            || live_busy
            || self.is_landing(slug, tid)
            || self.prep_inflight.contains(&key)
        {
            return self.nit_edit_err("Wait until the thread is idle and unmerged before editing a line.");
        }
        if self.handoff_preparing(slug, tid) {
            return self.nit_edit_err("A handoff of this thread is being prepared; try again once it finishes.");
        }
        if self.checkpoints_pending.get(&key).copied().unwrap_or(0) > 0 {
            return self.nit_edit_err("A checkpoint is still finishing for this thread; try again in a moment.");
        }
        if self.review_edit_inflight.contains(&key) {
            return self.nit_edit_err("An inline edit is already saving for this thread.");
        }
        if replacement.contains('\n') || replacement.contains('\r') {
            return self.nit_edit_err("Inline edit supports a single line without line breaks.");
        }
        if line == 0 {
            return self.nit_edit_err("Line number must be 1 or greater.");
        }
        let rel = Path::new(&path);
        if path.is_empty()
            || rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return self.nit_edit_err(format!("Refusing to edit `{path}` outside the thread worktree."));
        }

        self.review_edit_inflight.insert(key.clone());
        let tx = self.tx.clone();
        let cwd = PathBuf::from(&t.cwd);
        let (sl, th) = (slug.to_owned(), tid.to_owned());
        if let Err(e) = std::thread::Builder::new().name("loom-nit-edit".into()).spawn(move || {
            let result = apply_line_edit(&cwd, &path, line, &expected, &replacement);
            let _ = tx.send(HubMsg::DiffLineEdited { slug: sl, tid: th, path, line, result });
        }) {
            self.review_edit_inflight.remove(&key);
            self.nit_edit_err(format!("Could not start the inline edit worker: {e}"));
        }
    }

    pub(crate) fn on_diff_line_edited(
        &mut self,
        slug: &str,
        tid: &str,
        path: String,
        line: u32,
        result: Result<(), String>,
    ) {
        self.review_edit_inflight.remove(&(slug.to_owned(), tid.to_owned()));
        if let Err(message) = result {
            return self.nit_edit_err(message);
        }
        if self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_none() {
            return;
        }
        let summary = format!("Edited {path}:{line}");
        self.checkpoint(slug, tid, CheckpointKind::ReviewEdit, &summary);
        self.emit(UiEvent::WriteOk { key: NIT_EDIT_KEY.to_owned() });
        self.load_review(slug, tid);
        self.toast(format!("Saved line {line} in {path}"));
    }
}
