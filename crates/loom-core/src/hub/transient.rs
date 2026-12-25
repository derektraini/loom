//! Automatic single retry for threads stopped by a transient service error (529/overloaded,
//! 429 rate limit, timeout, or 5xx). The pending retry is part of the state
//! (`ThreadState::Failed { retry }`); `ThreadMeta::retried` is the once-only latch.

use super::*;
use crate::thread_fsm::Ev;
use crate::transient;

impl Hub {
    /// Inspect a turn's `EndReason::Error` (error text only — never stderr debug noise). Returns
    /// `Some(summary)` when the error is transient and handled here; `None` runs the ordinary Failed path.
    pub(crate) fn on_transient_error(&mut self, slug: &str, tid: &str, err: &str, stderr: &str) -> Option<String> {
        let kind = transient::classify(err)?;
        let now = self.now();
        let (title, provider, model, already_retried) = {
            let t = self.projects.get(slug)?.threads.get(tid)?;
            (t.title.clone(), t.provider.clone(), t.model.clone(), t.retried)
        };
        if !already_retried {
            // Spread retries that wait together across the hub (every project shares the provider).
            let waiting = self.projects.iter().flat_map(|(s, p)| p.threads.values().map(move |t| (s, t))).filter(|(s, t)| !(s.as_str() == slug && t.id == tid) && t.state.retry().is_some()).count();
            let at = transient::retry_at(now, waiting);
            let text = transient::scheduled_text(kind, &provider, at);
            self.tr_push(slug, tid, Item::System { text: transient::transcript_waiting_text(at), mark: Some(SystemMark::RetryScheduled) });
            let retry = Retry { at, cause: kind.cause_for(&provider), stopped_at: now };
            self.set_state(slug, tid, &Ev::ServiceError { why: text.clone(), retry: Some(retry) });
            return Some(text);
        }
        // Second transient failure: stop retrying, record per-model backoff, surface as plain
        // Failed, and tell the coordinator.
        let msg = transient::no_retry_text(kind, &provider);
        if self.model_backoff.record_failure(&model, now, &msg).is_some() {
            self.save_model_backoff();
        }
        let mut full = msg.clone();
        if !stderr.trim().is_empty() {
            full.push_str(&format!("\n\n```\n{}\n```", clip(stderr.trim(), 800)));
        }
        self.tr_note(slug, tid, full);
        self.set_state(slug, tid, &Ev::ServiceError { why: msg.clone(), retry: None });
        // A Failed report (with its error), so the check-in rules can merge the same failure.
        let line = transient::second_failure_report(tid, &title, kind, &provider);
        let now = self.now();
        self.push_report(slug, crate::checkin::PendingReport { tid: tid.to_owned(), title: title.clone(), kind: crate::checkin::ReportKind::Failed, line, error: msg.clone(), at: now }, false);
        Some(msg)
    }

    /// Cancel a pending transient retry on `tid` (the thread stays Failed). `reset_budget` also
    /// clears `retried` (when the user stops the thread).
    pub(crate) fn clear_transient_retry(&mut self, slug: &str, tid: &str, reset_budget: bool) {
        if let Some(t) = self.thread_mut(slug, tid) {
            if let ThreadState::Failed { retry, .. } = &mut t.state {
                *retry = None;
            }
            if reset_budget {
                t.retried = false;
            }
        }
    }

    /// Fire any due transient retries for `slug` (called from `Hub::tick`). Never fights a human:
    /// skips if the project is not active, a handoff is preparing, an answer is pending, or the
    /// thread is no longer Failed with a due `retry_at`.
    pub(crate) fn run_transient_retries(&mut self, slug: &str, now: i64) {
        let Some(p) = self.projects.get(slug) else { return };
        if p.meta.status != ProjectStatus::Active {
            return;
        }
        let due: Vec<(String, Retry)> = p
            .threads
            .values()
            .filter(|t| !t.retried && self.model_backoff.active_pause(&t.model, now).is_none())
            .filter_map(|t| t.state.retry().filter(|r| now >= r.at).map(|r| (t.id.clone(), r.clone())))
            .collect();
        for (tid, retry) in due {
            if self.handoff_preparing(slug, &tid) || self.awaits_answer(slug, &tid) {
                continue;
            }
            self.clear_transient_retry(slug, &tid, false);
            if let Some(t) = self.thread_mut(slug, &tid) {
                t.retried = true;
            }
            self.tr_push(slug, &tid, Item::System { text: transient::retrying_notice(&retry.cause), mark: Some(SystemMark::Retry) });
            self.save_thread(slug, &tid);
            self.send_to_thread(slug, &tid, &transient::retry_prompt(retry.stopped_at, &retry.cause));
            self.emit_threads(slug);
        }
    }
}
