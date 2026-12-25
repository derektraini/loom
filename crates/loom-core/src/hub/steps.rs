//! A thread's task list (`crate::steps`): folded from its agent's task tools, saved on the
//! thread, shown at a glance on the queue and in full on the thread.

use super::*;

impl Hub {
    pub(crate) fn on_list_tool(&mut self, slug: &str, tid: &str, name: &str, input: &serde_json::Value) {
        let now = self.now();
        let changed = match self.thread_mut(slug, tid) {
            Some(t) => t.steps.get_or_insert_with(crate::steps::TaskList::default).apply(name, input, now),
            None => false,
        };
        if changed {
            self.save_thread(slug, tid);
            self.emit_threads(slug);
            self.emit_activity(slug);
        }
    }

    /// The thread's running step, when its list was written in the turn now running (empty
    /// otherwise, or between turns).
    pub(crate) fn running_step(&self, slug: &str, tid: &str) -> String {
        let Some(p) = self.projects.get(slug) else { return String::new() };
        let Some(started) = p.live.get(tid).map(|l| l.turn_started).filter(|&t| t > 0) else { return String::new() };
        p.threads.get(tid).and_then(|t| t.steps.as_ref()).and_then(|s| s.running(started)).unwrap_or("").to_owned()
    }
}
