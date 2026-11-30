//! Q4: the prompt library (global and per project) and the project's todo list, including the
//! todos the coordinator suggests and the ones made from diff comments. The merge guard that
//! reads the todo list lives in `maint.rs`'s `merge`, so no caller can merge around it.
//!
//! Like every hub-owned file, `prompts.json` and `todos.json` are written here first, then the
//! UI is told (disk before memory before UI).

use super::*;
use crate::prompts::{self, Prompt};
use crate::todos::{self, Todo, TodoPatch};

impl Hub {
    pub(crate) fn emit_prompts(&self, slug: Option<&str>) {
        self.emit(UiEvent::Prompts { slug: slug.map(str::to_owned), items: self.store.prompts(slug) });
    }

    pub(crate) fn emit_todos(&self, slug: &str) {
        self.emit(UiEvent::Todos { slug: slug.to_owned(), items: self.store.todos(slug) });
    }

    fn scope_ok(&self, slug: Option<&str>) -> bool {
        slug.is_none_or(|s| self.projects.contains_key(s))
    }

    /// Add (empty id) or replace a saved prompt in the global list or a project's.
    pub(crate) fn save_prompt(&mut self, slug: Option<&str>, prompt: Prompt) {
        if !self.scope_ok(slug) {
            return;
        }
        let Some(mut p) = prompt.cleaned() else {
            self.toast("A prompt needs a name and a body.");
            return;
        };
        let mut all = self.store.prompts(slug);
        match all.iter_mut().find(|x| !p.id.is_empty() && x.id == p.id) {
            Some(x) => *x = p,
            None => {
                p.id = prompts::next_id(&all, slug.is_none());
                all.push(p);
            }
        }
        if let Err(e) = self.store.save_prompts(slug, &all) {
            self.toast(format!("Could not save the prompt: {e}"));
            return;
        }
        self.emit(UiEvent::Prompts { slug: slug.map(str::to_owned), items: all });
    }

    pub(crate) fn delete_prompt(&mut self, slug: Option<&str>, id: &str) {
        if !self.scope_ok(slug) {
            return;
        }
        let mut all = self.store.prompts(slug);
        let before = all.len();
        all.retain(|p| p.id != id);
        if all.len() != before {
            if let Err(e) = self.store.save_prompts(slug, &all) {
                self.toast(format!("Could not delete the prompt: {e}"));
                return;
            }
        }
        self.emit(UiEvent::Prompts { slug: slug.map(str::to_owned), items: all });
    }

    fn save_todos(&self, slug: &str, all: &[Todo]) -> bool {
        match self.store.save_todos(slug, all) {
            Ok(()) => {
                self.emit(UiEvent::Todos { slug: slug.to_owned(), items: all.to_vec() });
                true
            }
            Err(e) => {
                self.toast(format!("Could not save the todos: {e}"));
                false
            }
        }
    }

    pub(crate) fn add_todo(&mut self, slug: &str, text: &str, blocks_merge: bool) -> Option<u64> {
        if !self.projects.contains_key(slug) {
            return None;
        }
        let text = todos::clean_text(text)?;
        let mut all = self.store.todos(slug);
        let id = todos::next_id(&all);
        all.push(Todo { id, text, done: false, blocks_merge, created: self.now(), source: None });
        self.save_todos(slug, &all).then_some(id)
    }

    /// Check a todo off (or uncheck it), flag or unflag it as blocking the merge, or edit its text.
    pub(crate) fn update_todo(&mut self, slug: &str, id: u64, patch: TodoPatch) {
        let mut all = self.store.todos(slug);
        let Some(t) = all.iter_mut().find(|t| t.id == id) else { return };
        if let Some(done) = patch.done {
            t.done = done;
        }
        if let Some(b) = patch.blocks_merge {
            t.blocks_merge = b;
        }
        if let Some(text) = patch.text.as_deref().and_then(todos::clean_text) {
            t.text = text;
        }
        self.save_todos(slug, &all);
    }

    pub(crate) fn delete_todo(&mut self, slug: &str, id: u64) {
        let mut all = self.store.todos(slug);
        all.retain(|t| t.id != id);
        self.save_todos(slug, &all);
    }

    /// "Make todo" on a diff comment: the comment becomes a todo that keeps its `file:line`
    /// reference, and leaves the thread's comment list (it is not also sent as feedback).
    pub(crate) fn todo_from_comment(&mut self, slug: &str, tid: &str, comment: u64, blocks_merge: bool) {
        let mut comments = self.comments(slug, tid);
        let Some(c) = comments.iter().find(|c| c.id == comment).cloned() else { return };
        let mut all = self.store.todos(slug);
        let todo = todos::from_comment(&c, tid, todos::next_id(&all), blocks_merge, self.now());
        let reference = c.reference();
        all.push(todo);
        // The todo is on disk before the comment goes.
        if !self.save_todos(slug, &all) {
            return;
        }
        comments.retain(|x| x.id != comment);
        if let Err(e) = store::write_json(&self.store.thread_dir(slug, tid).join("comments.json"), &comments) {
            self.toast(format!("Could not update the comments: {e}"));
        }
        self.emit(UiEvent::Comments { slug: slug.to_owned(), tid: tid.to_owned(), items: comments });
        self.toast(format!("The comment on {reference} is now a todo{}.", if blocks_merge { " that blocks the merge" } else { "" }));
    }

    /// The coordinator's `suggest_todos`: a card, never a todo. Todos exist once accepted.
    pub(crate) fn show_todo_suggestions(&mut self, slug: &str, suggested: &[crate::coordinator::envelope::SuggestedTodo]) -> String {
        let items: Vec<Suggestion> = suggested.iter().filter_map(|t| todos::clean_text(&t.text).map(|title| Suggestion { title, kind: Some("todo".into()), blocks_merge: t.blocks_merge, ..Suggestion::default() })).take(12).collect();
        if items.is_empty() {
            return "no valid todos".into();
        }
        let n = items.len();
        self.conv_push(slug, "todo_suggestions", String::new(), |e| {
            e.items = items;
            e.status = "open".into();
        });
        format!("{n} todo suggestion(s) shown")
    }

    /// Accept one suggested todo (`index`) or every one not yet accepted (`None`).
    pub(crate) fn accept_todos(&mut self, slug: &str, entry: u64, index: Option<usize>) {
        let Some(items) = self.projects.get(slug).and_then(|p| p.conv.iter().find(|e| e.n == entry && e.kind == "todo_suggestions" && e.status == "open")).map(|e| e.items.clone()) else { return };
        let picks: Vec<usize> = match index {
            Some(i) => vec![i],
            None => (0..items.len()).collect(),
        };
        let mut all = self.store.todos(slug);
        let now = self.now();
        let mut accepted = Vec::new();
        for i in picks {
            let Some(item) = items.get(i).filter(|it| it.started.is_none()) else { continue };
            let id = todos::next_id(&all);
            all.push(Todo { id, text: item.title.clone(), done: false, blocks_merge: item.blocks_merge, created: now, source: None });
            accepted.push((i, id));
        }
        if accepted.is_empty() || !self.save_todos(slug, &all) {
            return;
        }
        self.conv_update(slug, entry, |e| {
            for (i, id) in &accepted {
                if let Some(it) = e.items.get_mut(*i) {
                    it.started = Some(format!("todo-{id}"));
                }
            }
            if e.items.iter().all(|it| it.started.is_some()) {
                e.status = "accepted".into();
            }
        });
    }

    /// Dismiss a todo card: the items not accepted are never added.
    pub(crate) fn dismiss_todos(&mut self, slug: &str, entry: u64) {
        if self.projects.get(slug).is_some_and(|p| p.conv.iter().any(|e| e.n == entry && e.kind == "todo_suggestions" && e.status == "open")) {
            self.conv_update(slug, entry, |e| e.status = "dismissed".into());
        }
    }

    /// The merge guard: the refusal naming every unchecked blocking todo, or `None`.
    pub(crate) fn todo_refusal(&self, slug: &str) -> Option<String> {
        todos::refusal(&self.store.todos(slug))
    }
}
