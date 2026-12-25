//! The thread state machine: a pure `step(state, event, now) -> state`. The hub performs the
//! side effects; this table is the single place that decides which Overview group a thread is in.

use crate::model::{LimitPark, Retry, StateKind, ThreadState, Wait};
use crate::model::ThreadState::{Failed, Idle, Landing, Queued, ReadyForReview, Resolved, Stopped, WaitingOnYou, Working};
use crate::report::ReportStatus;

#[derive(Clone, Debug, PartialEq)]
pub enum Ev {
    /// Created behind the parallel cap.
    Enqueued,
    /// A prompt or follow-up was delivered and a turn is running.
    TurnStarted,
    /// `ask`: the one-line ask for the sidebar.
    PermissionAsked { tool: String, ask: String },
    PermissionAnswered,
    /// The worker asked the user a question mid-turn (`AskUserQuestion`); the turn waits on it.
    QuestionAsked { question: String },
    /// The turn ended normally with this report. `has_decision` is true when the report carries a
    /// valid 2–4 option decision card, keeping the thread in `WaitingOnYou` even on `Done` with
    /// no git changes (SG-1: research threads never close prematurely before user selection).
    TurnCompleted { status: ReportStatus, question: Option<String>, has_changes: bool, has_decision: bool },
    TurnInterrupted,
    TurnError(String),
    /// A transient service error, said in `why` as it is shown. `retry`: Loom tries once more by
    /// itself.
    ServiceError { why: String, retry: Option<Retry> },
    UsageLimit(LimitPark),
    /// The worker process died or vanished mid-turn. Never replayed automatically: `Failed`.
    Lost(String),
    /// The turn was cut off on purpose: Loom quit or the project was paused. `Stopped`.
    Halted(String),
    MergeStarted,
    MergeDone,
    MergeConflict(String),
    /// The branch became reachable from base outside the app.
    Landed,
    Resolve(String),
    Reopen,
    /// Coordinator `set_thread_state`.
    Set(StateKind, String),
    /// A message was sent to a resolved thread.
    Woken,
}

/// The next state, with the reason shown under the thread title. An event the current state
/// ignores leaves it as it is, reason included (a coordinator's invalid `set_thread_state` must
/// not wipe "Merged" or a pending question). `now` is when a thread that closes closed.
pub fn step(state: &ThreadState, ev: &Ev, now: i64) -> ThreadState {
    let keep = || state.clone();
    let why = |s: &str| s.to_owned();
    match ev {
        Ev::Enqueued => Queued { why: why("Waiting for a free worker slot") },
        Ev::TurnStarted => Working,
        Ev::PermissionAsked { tool, ask } => WaitingOnYou(Wait::Permission { tool: crate::activity::tool_label(tool), ask: ask.clone() }),
        Ev::QuestionAsked { question } => ThreadState::asked(if question.trim().is_empty() { "Has a question for you" } else { question }),
        Ev::PermissionAnswered => match state {
            WaitingOnYou(_) => Working,
            Queued { .. } | ReadyForReview { .. } | Idle { .. } | Stopped { .. } | Working | Landing | Failed { .. } | Resolved { .. } => keep(),
        },
        Ev::TurnCompleted { status, question, has_changes, has_decision } => match status {
            ReportStatus::NeedsInput => ThreadState::asked(question.as_deref().unwrap_or("Needs your input")),
            ReportStatus::Blocked => ThreadState::asked(question.as_deref().unwrap_or("Blocked")),
            ReportStatus::Done | ReportStatus::InProgress if *has_decision => ThreadState::asked(question.as_deref().unwrap_or("Decision waiting for you")),
            ReportStatus::Done | ReportStatus::InProgress if *has_changes => ReadyForReview { why: String::new() },
            ReportStatus::Done | ReportStatus::InProgress => Idle { why: String::new() },
        },
        Ev::TurnInterrupted => Stopped { why: why("Stopped by you") },
        Ev::TurnError(e) => Failed { why: format!("Error: {e}"), retry: None },
        Ev::ServiceError { why, retry } => Failed { why: why.clone(), retry: retry.clone() },
        Ev::UsageLimit(park) => WaitingOnYou(Wait::Limit(park.clone())),
        Ev::Lost(why) => Failed { why: why.clone(), retry: None },
        Ev::Halted(why) => Stopped { why: why.clone() },
        Ev::MergeStarted => Landing,
        Ev::MergeDone | Ev::Landed => Resolved { at: Some(now), why: why("Merged") },
        Ev::MergeConflict(paths) => WaitingOnYou(Wait::MergeConflict { paths: paths.clone() }),
        Ev::Resolve(why) => Resolved { at: Some(now), why: why.clone() },
        Ev::Reopen | Ev::Woken => match state {
            Resolved { .. } => Idle { why: String::new() },
            Queued { .. } | ReadyForReview { .. } | Idle { .. } | Stopped { .. } | Working | Landing | WaitingOnYou(_) | Failed { .. } => keep(),
        },
        // The coordinator may only park, idle or resolve a thread; it cannot claim work is
        // running. Parking a thread on the user does not replace its usage-limit park; idling
        // or closing it does, as before.
        Ev::Set(..) if matches!(state, Working | Queued { .. } | Landing) => keep(),
        Ev::Set(StateKind::WaitingOnYou, _) if matches!(state, WaitingOnYou(Wait::Limit(_))) => keep(),
        Ev::Set(StateKind::WaitingOnYou, why) => ThreadState::asked(why.as_str()),
        Ev::Set(StateKind::Idle, why) => Idle { why: why.clone() },
        Ev::Set(StateKind::Resolved, why) => Resolved { at: Some(now), why: why.clone() },
        Ev::Set(..) => keep(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(changes: bool) -> Ev {
        Ev::TurnCompleted { status: ReportStatus::Done, question: None, has_changes: changes, has_decision: false }
    }
    fn go(s: &ThreadState, ev: &Ev) -> ThreadState {
        step(s, ev, 7)
    }
    fn k(s: &ThreadState, ev: &Ev) -> StateKind {
        go(s, ev).kind()
    }
    fn of(why: &str) -> String {
        why.to_owned()
    }

    #[test]
    fn the_happy_path_ends_ready_for_review_then_resolved() {
        let s = go(&ThreadState::default(), &Ev::TurnStarted);
        assert_eq!(s, Working);
        let s = go(&s, &done(true));
        assert_eq!(s.kind(), StateKind::ReadyForReview);
        let s = go(&s, &Ev::MergeStarted);
        assert_eq!(s, Landing);
        let s = go(&s, &Ev::MergeDone);
        assert_eq!(s, Resolved { at: Some(7), why: of("Merged") });
        assert_eq!(go(&s, &Ev::Reopen), Idle { why: String::new() });
    }

    #[test]
    fn done_without_changes_is_idle() {
        assert_eq!(k(&Working, &done(false)), StateKind::Idle);
    }

    #[test]
    fn done_with_decision_stays_waiting_on_you() {
        let ev = Ev::TurnCompleted { status: ReportStatus::Done, question: Some("Which option?".into()), has_changes: false, has_decision: true };
        let s = go(&Working, &ev);
        assert_eq!(s.kind(), StateKind::WaitingOnYou);
        assert_eq!(s.reason(), "Which option?");
    }

    #[test]
    fn everything_that_needs_the_user_lands_in_waiting_on_you() {
        let park = LimitPark { since: 1, resets_at: Some(5), auto: true };
        for ev in [
            Ev::PermissionAsked { tool: "Bash".into(), ask: String::new() },
            Ev::TurnCompleted { status: ReportStatus::NeedsInput, question: Some("Which DB?".into()), has_changes: true, has_decision: false },
            Ev::TurnCompleted { status: ReportStatus::Blocked, question: None, has_changes: false, has_decision: false },
            Ev::TurnCompleted { status: ReportStatus::Done, question: Some("Pick direction".into()), has_changes: false, has_decision: true },
            Ev::UsageLimit(park.clone()),
            Ev::MergeConflict("a.txt".into()),
        ] {
            let s = go(&Working, &ev);
            assert_eq!(s.kind(), StateKind::WaitingOnYou, "{ev:?}");
            assert!(!s.reason().is_empty(), "{ev:?} needs a reason");
        }
        assert_eq!(go(&Working, &Ev::TurnCompleted { status: ReportStatus::NeedsInput, question: Some("Which DB?".into()), has_changes: false, has_decision: false }).reason(), "Which DB?");
        let perm = go(&Working, &Ev::PermissionAsked { tool: "mcp__xcode__BuildProject".into(), ask: "allow BuildProject".into() });
        assert_eq!(perm.reason(), "Needs permission: BuildProject (xcode)");
        assert_eq!(perm, WaitingOnYou(Wait::Permission { tool: "BuildProject (xcode)".into(), ask: "allow BuildProject".into() }));
        assert_eq!(go(&Working, &Ev::UsageLimit(park.clone())).park(), Some(&park));
        assert_eq!(go(&Working, &Ev::MergeConflict("a.txt".into())).reason(), "Merge conflict: a.txt");
    }

    #[test]
    fn a_permission_answer_resumes_only_a_waiting_thread() {
        let waiting = ThreadState::asked("x");
        assert_eq!(go(&waiting, &Ev::PermissionAnswered), Working);
        assert_eq!(k(&Idle { why: String::new() }, &Ev::PermissionAnswered), StateKind::Idle);
        let asked = go(&Working, &Ev::QuestionAsked { question: "Red or blue?".into() });
        assert_eq!(asked, ThreadState::asked("Red or blue?"));
        assert_eq!(go(&asked, &Ev::PermissionAnswered), Working, "an answered question resumes the turn");
    }

    #[test]
    fn interruption_is_stopped_and_loss_is_failed_never_working() {
        assert_eq!(k(&Working, &Ev::TurnInterrupted), StateKind::Stopped);
        let s = go(&Working, &Ev::Halted("Interrupted when Loom quit".into()));
        assert_eq!(s.kind(), StateKind::Stopped);
        assert!(s.reason().contains("quit"));
        let s = go(&Working, &Ev::Lost("The worker process exited unexpectedly".into()));
        assert_eq!(s.kind(), StateKind::Failed);
        assert!(s.reason().contains("exited"));
        assert_eq!(go(&Working, &Ev::TurnError("boom".into())), Failed { why: of("Error: boom"), retry: None });
        let retry = Retry { at: 60, cause: of("pi was busy"), stopped_at: 0 };
        let s = go(&Working, &Ev::ServiceError { why: of("pi was busy. Loom tries again."), retry: Some(retry.clone()) });
        assert_eq!((s.reason().as_ref(), s.retry()), ("pi was busy. Loom tries again.", Some(&retry)));
        assert_eq!(s.kind(), StateKind::Failed);
    }

    #[test]
    fn failed_and_stopped_threads_resume_on_the_next_turn() {
        for s in [Failed { why: of("x"), retry: None }, Stopped { why: of("x") }] {
            assert_eq!(go(&s, &Ev::TurnStarted), Working);
            assert_eq!(k(&s, &Ev::Enqueued), StateKind::Queued);
            // The coordinator can still close one out or park it on the user.
            assert_eq!(go(&s, &Ev::Set(StateKind::Resolved, "abandoned".into())), Resolved { at: Some(7), why: of("abandoned") });
            // Neither is a question: a stray permission answer leaves it alone.
            assert_eq!(go(&s, &Ev::PermissionAnswered), s);
        }
    }

    #[test]
    fn the_coordinator_cannot_override_running_work_or_claim_work() {
        let idle = Idle { why: String::new() };
        assert_eq!(go(&Working, &Ev::Set(StateKind::Resolved, "x".into())), Working);
        assert_eq!(go(&idle, &Ev::Set(StateKind::Working, "x".into())), idle);
        assert_eq!(go(&idle, &Ev::Set(StateKind::ReadyForReview, "x".into())), idle);
        assert_eq!(go(&ReadyForReview { why: String::new() }, &Ev::Set(StateKind::Resolved, "done".into())), Resolved { at: Some(7), why: of("done") });
        assert_eq!(go(&idle, &Ev::Set(StateKind::WaitingOnYou, "asked which DB".into())), ThreadState::asked("asked which DB"));
        let parked = WaitingOnYou(Wait::Limit(LimitPark { since: 1, resets_at: None, auto: false }));
        assert_eq!(go(&parked, &Ev::Set(StateKind::WaitingOnYou, "x".into())), parked, "the park stays");
        // As before the typed state: the coordinator can still idle or close a parked thread.
        assert_eq!(go(&parked, &Ev::Set(StateKind::Idle, "dropped".into())), Idle { why: of("dropped") });
        assert_eq!(go(&parked, &Ev::Set(StateKind::Resolved, "abandoned".into())), Resolved { at: Some(7), why: of("abandoned") });
    }

    #[test]
    fn an_ignored_event_keeps_the_reason() {
        let merged = Resolved { at: Some(3), why: of("Merged") };
        assert_eq!(go(&merged, &Ev::Set(StateKind::Working, "x".into())), merged);
        assert_eq!(go(&ThreadState::asked("Which DB?"), &Ev::Woken), ThreadState::asked("Which DB?"));
        let stopped = Stopped { why: of("Stopped by you") };
        assert_eq!(go(&stopped, &Ev::PermissionAnswered), stopped);
        // An accepted event still replaces it.
        assert_eq!(go(&stopped, &Ev::Set(StateKind::Resolved, "done".into())), Resolved { at: Some(7), why: of("done") });
        assert_eq!(go(&merged, &Ev::Reopen), Idle { why: String::new() });
    }

    #[test]
    fn a_message_wakes_a_resolved_thread() {
        assert_eq!(k(&Resolved { at: Some(1), why: String::new() }, &Ev::Woken), StateKind::Idle);
        assert_eq!(k(&ReadyForReview { why: String::new() }, &Ev::Woken), StateKind::ReadyForReview);
    }
}
