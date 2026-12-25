//! Per-project stall watchdog and nudge handler.
//!
//! Runs at most once every 60 s from `Hub::tick` (and clears immediately on new progress or
//! pause), publishes `UiEvent::Stalls` only when the stalled set changes, and notifies the
//! Coordinator once per `(tid, since)` stall episode.

use super::*;
use crate::stall::{self, ApiRetry, Nudge, RunningCall, Stall, StallFacts, WatchState};
use crate::thread_fsm::Ev;

/// How often the watchdog scans working threads (60 s).
const WATCHDOG_EVERY_SECS: i64 = 60;

/// Track progress, API retries, running shell calls, and subagent `Task`/`Agent`/`subagent` calls
/// on `live`. Pi takes `bash` timeouts in seconds (and omitting it allows a long foreground job).
pub(crate) fn track_event(live: &mut Live, ev: &AgentEvent, now: i64) {
    if stall::is_progress(ev) {
        live.progress_at = now;
        live.api_retry = None;
    }
    match ev {
        AgentEvent::ApiRetry { status } => {
            live.api_retry = Some(ApiRetry { status: *status });
        }
        AgentEvent::ToolStarted { id, name, input } => {
            let lower = name.to_ascii_lowercase();
            if matches!(lower.as_str(), "task" | "agent" | "subagent") {
                live.running.push(RunningCall { id: id.clone(), started_at: now, command: String::new(), timeout_secs: None, open: true });
            } else if matches!(lower.as_str(), "bash" | "shell" | "exec") {
                let command = input.get("command").or_else(|| input.get("cmd")).and_then(|v| v.as_str()).unwrap_or("").to_owned();
                let raw_timeout = input.get("timeout").and_then(|v| v.as_i64());
                let (timeout_secs, open) = match raw_timeout {
                    Some(s) if s > 0 => (Some(s), false),
                    _ => (None, true),
                };
                live.running.push(RunningCall { id: id.clone(), started_at: now, command, timeout_secs, open });
            }
        }
        AgentEvent::ToolFinished { id, .. } => {
            live.running.retain(|c| c.id != *id);
        }
        AgentEvent::TurnEnded { .. } => {
            live.running.clear();
            live.api_retry = None;
            live.planned_wait = None;
        }
        AgentEvent::SessionStarted { .. }
        | AgentEvent::TurnStarted
        | AgentEvent::TextDelta { .. }
        | AgentEvent::ThinkingDelta { .. }
        | AgentEvent::StructuredReset
        | AgentEvent::StructuredDelta { .. }
        | AgentEvent::Message { .. }
        | AgentEvent::ToolOutput { .. }
        | AgentEvent::PermissionRequested { .. }
        | AgentEvent::PermissionDenied { .. }
        | AgentEvent::MessageTaken { .. }
        | AgentEvent::ModelChanged { .. }
        | AgentEvent::CostProgress { .. }
        | AgentEvent::Exited { .. }
        | AgentEvent::Stderr { .. }
        | AgentEvent::Raw { .. } => {}
    }
}

/// Per-project stall bookkeeping.
#[derive(Default)]
pub(crate) struct Stalls {
    /// Currently stalled threads, published via `UiEvent::Stalls` on change.
    pub current: HashMap<String, Stall>,
    /// Most recently reported stall `since` per thread, so one stall reports once.
    pub reported: HashMap<String, i64>,
    /// Unix seconds of the last scan of this project.
    pub last_scan: i64,
}

impl Stalls {
    /// The stalled set as an event, oldest first.
    fn event(&self, slug: &str) -> UiEvent {
        let mut items: Vec<Stall> = self.current.values().cloned().collect();
        items.sort_by(|a, b| a.since.cmp(&b.since).then_with(|| a.tid.cmp(&b.tid)));
        UiEvent::Stalls { slug: slug.to_owned(), items }
    }

    /// Forget one thread's stall; the event that publishes the rest.
    pub(crate) fn remove(&mut self, slug: &str, tid: &str) -> UiEvent {
        self.current.remove(tid);
        self.event(slug)
    }
}

fn live_stall_facts(live: &mut Live, t: &ThreadMeta) -> StallFacts {
    let alive = live.session.as_mut().is_some_and(|s| s.is_alive());
    let activity = if !live.rules.is_empty() || t.state.kind() == StateKind::WaitingOnYou {
        WatchState::WaitingOnUser
    } else if t.state.kind() == StateKind::Failed {
        WatchState::Failed
    } else if live.in_turn {
        WatchState::Running { alive }
    } else {
        WatchState::Idle
    };
    StallFacts {
        provider: t.provider.clone(),
        activity,
        progress_at: if live.progress_at > 0 { live.progress_at } else { live.turn_started },
        heard_at: live.last_event.max(live.turn_started),
        tool_in_flight: !live.tool_started_at.is_empty(),
        api_retry: live.api_retry,
        running: live.running.clone(),
        planned: live.planned_wait.clone(),
    }
}

impl Hub {
    /// Clear any displayed stalls for `slug` (called on project pause).
    pub(crate) fn clear_stalls(&mut self, slug: &str) {
        if let Some(p) = self.projects.get_mut(slug).filter(|p| !p.stalls.current.is_empty()) {
            p.stalls.current.clear();
            let ev = p.stalls.event(slug);
            self.emit(ev);
        }
    }

    /// Scan `slug`'s active threads for stalls, emit `UiEvent::Stalls` if the set changed, and
    /// push one report per new stall episode.
    pub(crate) fn watch_stalls(&mut self, slug: &str, now: i64) {
        let threshold = self.cfg.stall_after_secs.max(60) as i64;
        let should_scan = self.projects.get(slug).is_some_and(|p| {
            p.meta.status == ProjectStatus::Active && (now - p.stalls.last_scan >= WATCHDOG_EVERY_SECS || !p.stalls.current.is_empty())
        });
        if !should_scan {
            return;
        }
        let mut next: HashMap<String, Stall> = HashMap::new();
        let mut newly_stalled: Vec<(String, String, Stall)> = Vec::new();
        let paused_tids: HashSet<String> = self
            .sleep_checkpoint
            .as_ref()
            .map(|cp| cp.paused_threads.iter().filter(|e| e.slug == slug && !e.nudge_sent).map(|e| e.tid.clone()).collect())
            .unwrap_or_default();
        if let Some(p) = self.projects.get_mut(slug) {
            let tids: Vec<String> = p.live.keys().cloned().collect();
            for tid in tids {
                if paused_tids.contains(&tid) {
                    continue;
                }
                let Some(t) = p.threads.get(&tid).cloned() else { continue };
                let Some(live) = p.live.get_mut(&tid) else { continue };
                let facts = live_stall_facts(live, &t);
                if let Some(st) = stall::detect(&tid, &facts, now, threshold) {
                    let already = p.stalls.reported.get(&tid).copied() == Some(st.since);
                    // A short silence is not an episode: no Coordinator report, and the 20-minute
                    // stall that may follow it still reports.
                    if !already && st.needs_you() {
                        newly_stalled.push((tid.clone(), t.title.clone(), st.clone()));
                    }
                    next.insert(tid, st);
                }
            }
            p.stalls.last_scan = now;
        }
        let Some(p) = self.projects.get_mut(slug) else { return };
        if p.stalls.current != next {
            p.stalls.current = next;
            let ev = p.stalls.event(slug);
            self.emit(ev);
            self.recompute_diagnostics(slug);
        }
        for (tid, title, st) in newly_stalled {
            let detail = st.detail(now);
            if let Some(p) = self.projects.get_mut(slug) {
                p.stalls.reported.insert(tid.clone(), st.since);
            }
            let line = format!("Thread {tid} \"{title}\" stalled: {detail}");
            self.push_report(slug, crate::checkin::PendingReport { tid: tid.clone(), title: title.clone(), kind: crate::checkin::ReportKind::Stalled, line, error: String::new(), at: now }, true);
        }
    }

    /// Execute the recovery nudge for a stalled thread (re-detecting with the real stall threshold
    /// and matching `since` so a thread that started moving again is never interrupted).
    /// `RestartAgent` tears down via `close_session` + `Ev::Lost` before calling `resume_thread`.
    pub(crate) fn nudge_thread(&mut self, slug: &str, tid: &str) {
        let now = self.now();
        let threshold = self.cfg.stall_after_secs.max(60) as i64;
        let stall = {
            let Some(p) = self.projects.get_mut(slug) else { return };
            let Some(t) = p.threads.get(tid).cloned() else { return };
            let Some(cur) = p.stalls.current.get(tid).cloned() else { return };
            let Some(live) = p.live.get_mut(tid) else { return };
            let facts = live_stall_facts(live, &t);
            stall::detect(tid, &facts, now, threshold)
                .filter(|s| s.since == cur.since && std::mem::discriminant(&s.kind) == std::mem::discriminant(&cur.kind))
        };
        let Some(st) = stall else {
            let title = self.projects.get(slug).and_then(|p| p.threads.get(tid)).map(|t| t.title.clone());
            if let Some(p) = self.projects.get_mut(slug) {
                let ev = p.stalls.remove(slug, tid);
                self.emit(ev);
            }
            if let Some(title) = title {
                self.toast(format!("\"{title}\" is moving again."));
            }
            return;
        };
        match st.nudge() {
            Some(Nudge::StopTurn) => {
                let _ = self.stop_thread(slug, tid);
            }
            Some(nudge @ (Nudge::RestartAgent | Nudge::RetryTurn)) => {
                let why = if nudge == Nudge::RetryTurn { "The model stopped responding" } else { "The worker process stopped responding" };
                if let Some(p) = self.projects.get_mut(slug) {
                    let ev = p.stalls.remove(slug, tid);
                    self.emit(ev);
                }
                self.close_session(slug, tid);
                self.set_state(slug, tid, &Ev::Lost(why.into()));
                self.checkpoint(slug, tid, CheckpointKind::Turn, &format!("Interrupted: {}", why.to_lowercase()));
                self.resume_thread(slug, tid);
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn track_event_respects_pi_timeout_units_and_subagent_calls() {
        let mut live = Live {
            session: None, run: 1, pgid: 0, in_turn: true, idle_since: None, stream: StreamBuf::new(MonoInstant::ZERO),
            rules: HashMap::new(), scopes: HashMap::new(), stderr_tail: std::collections::VecDeque::new(),
            preparing: false, pending_turns: 0, gap_since: None, steering: std::collections::VecDeque::new(), action: String::new(),
            action_since: 0, turn_started: 1_000, turn_started_mono: None, last_event: 1_000, stop_deadline: None, progress_at: 1_000, api_retry: None,
            running: Vec::new(), planned_wait: None, read_roots: Vec::new(), write_roots: Vec::new(), requested_effort: None, session_cost_usd: 0.0,
            tool_started_at: HashMap::new(),
            loop_guard: Default::default(),
            denials: Default::default(),
            pending_writes: HashMap::new(),
            turn_declared_writes: Vec::new(),
            turn_declared_omitted: 0,
            perm_reviews: HashMap::new(),
            perm_review_seq: 0,
        };
        // Pi bash: timeout is seconds -> 300 == 300 s; untimed bash -> open wait.
        track_event(&mut live, &AgentEvent::ToolStarted { id: "p1".into(), name: "bash".into(), input: json!({"command": "cargo test", "timeout": 300}) }, 1_000);
        assert_eq!(live.running[0].timeout_secs, Some(300));
        assert!(!live.running[0].open);
        track_event(&mut live, &AgentEvent::ToolStarted { id: "p2".into(), name: "bash".into(), input: json!({"command": "cargo test"}) }, 1_000);
        assert!(live.running[1].open);

        // Subagent Task/Agent/subagent -> open wait, cleared on ToolFinished.
        track_event(&mut live, &AgentEvent::ToolStarted { id: "t1".into(), name: "Agent".into(), input: json!({"description": "audit"}) }, 1_000);
        assert!(live.running[2].open);
        track_event(&mut live, &AgentEvent::ToolStarted { id: "t2".into(), name: "subagent".into(), input: json!({"name": "research"}) }, 1_000);
        assert!(live.running[3].open);
        track_event(&mut live, &AgentEvent::ToolFinished { id: "t1".into(), is_error: false, excerpt: "done".into(), duration_ms: None, exit_code: None }, 1_100);
        track_event(&mut live, &AgentEvent::ToolFinished { id: "t2".into(), is_error: false, excerpt: "done".into(), duration_ms: None, exit_code: None }, 1_100);
        assert_eq!(live.running.len(), 2);
    }
}
