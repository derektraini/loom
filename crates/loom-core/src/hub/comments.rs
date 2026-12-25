//! Diff comments: saved per thread, shown inline in its diff, and sent to it as one batched
//! message of review feedback.

use super::*;
use crate::comments::{self, CommentState, DiffComment, Side};

impl Hub {
    fn comments_path(&self, slug: &str, tid: &str) -> PathBuf {
        self.store.thread_dir(slug, tid).join("comments.json")
    }

    pub(crate) fn comments(&self, slug: &str, tid: &str) -> Vec<DiffComment> {
        self.store.read_json(&self.comments_path(slug, tid)).unwrap_or_default()
    }

    fn save_comments(&self, slug: &str, tid: &str, all: &[DiffComment]) {
        if let Err(e) = self.store.write_json(&self.comments_path(slug, tid), &all) {
            self.toast(format!("Could not save the comments: {e}"));
        }
        self.emit(UiEvent::Comments { slug: slug.to_owned(), tid: tid.to_owned(), items: all.to_vec() });
    }

    pub(crate) fn emit_comments(&self, slug: &str, tid: &str) {
        self.emit(UiEvent::Comments { slug: slug.to_owned(), tid: tid.to_owned(), items: self.comments(slug, tid) });
    }



    #[expect(clippy::too_many_arguments, reason = "each argument is an independent input; a parameter type comes with the type cuts")]
    pub(crate) fn add_comment(&mut self, slug: &str, tid: &str, path: String, side: Side, line: u32, end_line: u32, line_text: String, text: String) {
        let text = text.trim().to_owned();
        if text.is_empty() || self.projects.get(slug).and_then(|p| p.threads.get(tid)).is_none() {
            return;
        }
        let mut all = self.comments(slug, tid);
        let id = all.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        all.push(DiffComment { id, path, side, line, end_line: end_line.max(line), line_text: clip(&line_text, 200), text, state: CommentState::Open, created: self.now(), sent: None });
        self.save_comments(slug, tid, &all);
    }

    /// Resolving is manual: the reviewer checks a comment off, or reopens it.
    pub(crate) fn set_comment_state(&mut self, slug: &str, tid: &str, id: u64, resolved: bool) {
        let mut all = self.comments(slug, tid);
        if let Some(c) = all.iter_mut().find(|c| c.id == id) {
            c.state = if resolved { CommentState::Resolved } else { CommentState::Open };
        }
        self.save_comments(slug, tid, &all);
    }

    pub(crate) fn delete_comment(&mut self, slug: &str, tid: &str, id: u64) {
        let mut all = self.comments(slug, tid);
        all.retain(|c| c.id != id);
        self.save_comments(slug, tid, &all);
    }

    /// Post every open, not-yet-sent comment to the owning thread as one message. Sent comments
    /// stay where they are in the diff.
    pub(crate) fn send_comments(&mut self, slug: &str, tid: &str) {
        let mut all = self.comments(slug, tid);
        let ids: Vec<u64> = comments::unsent(&all).iter().map(|c| c.id).collect();
        if ids.is_empty() {
            self.toast("There are no open comments left to send.");
            return;
        }
        let message = comments::batch_message(&comments::unsent(&all));
        // An ordinary message to the thread: steered into a running turn, sent otherwise.
        self.send_thread_with(slug, tid, &message, SendMode::Steer);
        let now = self.now();
        for c in all.iter_mut().filter(|c| ids.contains(&c.id)) {
            c.sent = Some(now);
        }
        self.save_comments(slug, tid, &all);
        self.toast(format!("Sent {} comment{} to the thread.", ids.len(), if ids.len() == 1 { "" } else { "s" }));
    }
}
