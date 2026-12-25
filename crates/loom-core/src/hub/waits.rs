//! Peer waits ("this thread waits for that one to answer"): recorded when a report's message
//! with `"wait": true` is delivered, replaced at each of the sender's turn ends, and cleared by a
//! reply, by the peer's turn ending without one, by the peer's deletion, or by Stop waiting.
//! `crate::readiness` derives the hold; this file keeps the waits.

use super::Hub;
use crate::model::{PeerWait, ThreadMeta};
use crate::readiness::{self, WaitState};

impl Hub {
    /// `from`'s turn ended: its waits become exactly those it asked for in this turn's delivered
    /// messages, and last turn's "no reply" facts go.
    pub(crate) fn set_waits(&mut self, slug: &str, from: &str, waits: Vec<PeerWait>) {
        let Some(t) = self.thread_mut(slug, from) else { return };
        if t.waits == waits && t.no_reply.is_empty() {
            return;
        }
        t.waits = waits;
        t.no_reply.clear();
        self.save_thread(slug, from);
        self.emit_threads(slug);
    }

    /// A message from `from` reached `to`: `to`'s waits on `from` are answered.
    pub(crate) fn answer_waits(&mut self, slug: &str, to: &str, from: &str) {
        let Some(t) = self.thread_mut(slug, to) else { return };
        if readiness::answered(t, from).is_empty() {
            return;
        }
        self.save_thread(slug, to);
        self.emit_threads(slug);
    }

    /// Whether `waiter`'s message is still in `peer`'s outbox (not yet read).
    fn wait_pending(&self, slug: &str, peer: &str, waiter: &str) -> bool {
        let head = format!("Message from thread {waiter} ");
        self.projects.get(slug).and_then(|p| p.rt.get(peer)).is_some_and(|rt| rt.outbox.iter().any(|(_, text)| text.starts_with(&head)))
    }

    /// Clear the waits whose peer ended a turn without answering or was deleted, each with a
    /// receipt in the waiting thread's transcript. A failed or stopped peer keeps the wait.
    pub(crate) fn settle_waits(&mut self, slug: &str) {
        let all: Vec<ThreadMeta> = self.projects.get(slug).map(|p| p.threads.values().cloned().collect()).unwrap_or_default();
        let mut changes: Vec<(String, PeerWait, WaitState)> = Vec::new();
        for a in all.iter().filter(|a| !a.waits.is_empty()) {
            for w in &a.waits {
                let pending = self.wait_pending(slug, &w.on, &a.id);
                match readiness::wait_state(w, &all, pending) {
                    s @ (WaitState::NoReply | WaitState::Deleted) => changes.push((a.id.clone(), w.clone(), s)),
                    WaitState::Holds | WaitState::PeerStopped => {}
                }
            }
        }
        if changes.is_empty() {
            return;
        }
        for (tid, w, state) in changes {
            let title = all.iter().find(|p| p.id == w.on).map_or_else(|| w.title.clone(), |p| p.title.clone());
            let Some(t) = self.thread_mut(slug, &tid) else { continue };
            t.waits.retain(|x| x.on != w.on);
            let said = match state {
                WaitState::NoReply => {
                    if !t.no_reply.contains(&title) {
                        t.no_reply.push(title.clone());
                    }
                    format!("{title} ended its turn without answering; no longer waiting.")
                }
                WaitState::Holds | WaitState::PeerStopped | WaitState::Deleted => format!("{title} was deleted; no longer waiting."),
            };
            self.save_thread(slug, &tid);
            self.tr_note(slug, &tid, said);
        }
        self.emit_threads(slug);
    }

    /// The user's Stop waiting: drop `tid`'s wait on `on`.
    pub(crate) fn stop_waiting(&mut self, slug: &str, tid: &str, on: &str) {
        let Some(t) = self.thread_mut(slug, tid) else { return };
        let Some(at) = t.waits.iter().position(|w| w.on == on) else { return };
        let w = t.waits.remove(at);
        self.save_thread(slug, tid);
        self.emit_threads(slug);
        let title = self.projects.get(slug).and_then(|p| p.threads.get(on)).map_or_else(|| w.title.clone(), |p| p.title.clone());
        self.tr_note(slug, tid, format!("You stopped waiting on {title}."));
    }

    /// Put back a wait the user stopped (Undo), exactly as it was.
    pub(crate) fn restore_wait(&mut self, slug: &str, tid: &str, w: PeerWait) {
        let Some(t) = self.thread_mut(slug, tid) else { return };
        if t.waits.iter().any(|x| x.on == w.on) {
            return;
        }
        t.waits.push(w);
        self.save_thread(slug, tid);
        self.emit_threads(slug);
    }
}
