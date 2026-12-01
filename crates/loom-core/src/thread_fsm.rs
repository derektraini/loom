//! The thread state machine: a pure `step(state, event) -> (state, reason)`. The hub performs the
//! side effects; this table is the single place that decides which Overview group a thread is in.

use crate::model::ThreadState::{self, *};
use crate::report::ReportStatus;

#[derive(Clone, Debug, PartialEq)]
pub enum Ev {
    /// Created behind the parallel cap.
    Enqueued,
    /// A prompt or follow-up was delivered and a turn is running.
    TurnStarted,
    PermissionAsked { tool: String },
    PermissionAnswered,
    /// The worker asked the user a question mid-turn (`AskUserQuestion`); the turn waits on it.
    QuestionAsked { question: String },
    /// The turn ended normally with this report.
    TurnCompleted { status: ReportStatus, question: Option<String>, has_changes: bool },
    TurnInterrupted,
    TurnError(String),
    UsageLimit { resets_at: Option<i64> },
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
    Set(ThreadState, String),
    /// A message was sent to a resolved thread.
    Woken,
}

/// [`step`], except that an event the current state ignores leaves the reason as it was (a
/// coordinator's invalid `set_thread_state` must not wipe "Merged" or a pending question).
pub fn apply(state: ThreadState, reason: &str, ev: &Ev) -> (ThreadState, String) {
    let ignored = match ev {
        Ev::PermissionAnswered => state != WaitingOnYou,
        Ev::Reopen | Ev::Woken => state != Resolved,
        Ev::Set(to, _) => !matches!(to, WaitingOnYou | Idle | Resolved) || matches!(state, Working | Queued | Landing),
        _ => false,
    };
    if ignored { (state, reason.to_owned()) } else { step(state, ev) }
}

/// Returns the next state and the human-readable reason shown under the thread title.
pub fn step(state: ThreadState, ev: &Ev) -> (ThreadState, String) {
    let keep = |s: ThreadState| (s, String::new());
    match ev {
        Ev::Enqueued => (Queued, "Waiting for a free worker slot".into()),
        Ev::TurnStarted => keep(Working),
        Ev::PermissionAsked { tool } => (WaitingOnYou, format!("Needs permission: {tool}")),
        Ev::QuestionAsked { question } => (WaitingOnYou, if question.trim().is_empty() { "Has a question for you".into() } else { question.clone() }),
        Ev::PermissionAnswered => match state {
            WaitingOnYou => keep(Working),
            s => keep(s),
        },
        Ev::TurnCompleted { status, question, has_changes } => match status {
            ReportStatus::NeedsInput => (WaitingOnYou, question.clone().unwrap_or_else(|| "Needs your input".into())),
            ReportStatus::Blocked => (WaitingOnYou, question.clone().unwrap_or_else(|| "Blocked".into())),
            ReportStatus::Done | ReportStatus::InProgress => {
                if *has_changes {
                    keep(ReadyForReview)
                } else {
                    keep(Idle)
                }
            }
        },
        Ev::TurnInterrupted => (Stopped, "Stopped by you".into()),
        Ev::TurnError(e) => (Failed, format!("Error: {e}")),
        Ev::UsageLimit { .. } => (WaitingOnYou, "Usage limit reached".into()),
        Ev::Lost(why) => (Failed, why.clone()),
        Ev::Halted(why) => (Stopped, why.clone()),
        Ev::MergeStarted => keep(Landing),
        Ev::MergeDone | Ev::Landed => (Resolved, "Merged".into()),
        Ev::MergeConflict(paths) => (WaitingOnYou, format!("Merge conflict: {paths}")),
        Ev::Resolve(why) => (Resolved, why.clone()),
        Ev::Reopen | Ev::Woken => match state {
            Resolved => keep(Idle),
            s => keep(s),
        },
        Ev::Set(to, reason) => match to {
            // The coordinator may only park, idle or resolve a thread; it cannot claim work is running.
            WaitingOnYou | Idle | Resolved if !matches!(state, Working | Queued | Landing) => (*to, reason.clone()),
            _ => keep(state),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(changes: bool) -> Ev {
        Ev::TurnCompleted { status: ReportStatus::Done, question: None, has_changes: changes }
    }

    #[test]
    fn the_happy_path_ends_ready_for_review_then_resolved() {
        let (s, _) = step(Queued, &Ev::TurnStarted);
        assert_eq!(s, Working);
        let (s, _) = step(s, &done(true));
        assert_eq!(s, ReadyForReview);
        let (s, _) = step(s, &Ev::MergeStarted);
        assert_eq!(s, Landing);
        let (s, why) = step(s, &Ev::MergeDone);
        assert_eq!((s, why.as_str()), (Resolved, "Merged"));
        assert_eq!(step(s, &Ev::Reopen).0, Idle);
    }

    #[test]
    fn done_without_changes_is_idle() {
        assert_eq!(step(Working, &done(false)).0, Idle);
    }

    #[test]
    fn everything_that_needs_the_user_lands_in_waiting_on_you() {
        for ev in [
            Ev::PermissionAsked { tool: "Bash".into() },
            Ev::TurnCompleted { status: ReportStatus::NeedsInput, question: Some("Which DB?".into()), has_changes: true },
            Ev::TurnCompleted { status: ReportStatus::Blocked, question: None, has_changes: false },
            Ev::UsageLimit { resets_at: Some(5) },
            Ev::MergeConflict("a.txt".into()),
        ] {
            let (s, why) = step(Working, &ev);
            assert_eq!(s, WaitingOnYou, "{ev:?}");
            assert!(!why.is_empty(), "{ev:?} needs a reason");
        }
        assert_eq!(step(Working, &Ev::TurnCompleted { status: ReportStatus::NeedsInput, question: Some("Which DB?".into()), has_changes: false }).1, "Which DB?");
    }

    #[test]
    fn a_permission_answer_resumes_only_a_waiting_thread() {
        assert_eq!(step(WaitingOnYou, &Ev::PermissionAnswered).0, Working);
        assert_eq!(step(Idle, &Ev::PermissionAnswered).0, Idle);
        assert_eq!(step(Working, &Ev::QuestionAsked { question: "Red or blue?".into() }), (WaitingOnYou, "Red or blue?".into()));
        assert_eq!(step(WaitingOnYou, &Ev::PermissionAnswered).0, Working, "an answered question resumes the turn");
    }

    #[test]
    fn interruption_is_stopped_and_loss_is_failed_never_working() {
        assert_eq!(step(Working, &Ev::TurnInterrupted).0, Stopped);
        let (s, why) = step(Working, &Ev::Halted("Interrupted when Loom quit".into()));
        assert_eq!(s, Stopped);
        assert!(why.contains("quit"));
        let (s, why) = step(Working, &Ev::Lost("The worker process exited unexpectedly".into()));
        assert_eq!(s, Failed);
        assert!(why.contains("exited"));
        let (s, why) = step(Working, &Ev::TurnError("boom".into()));
        assert_eq!((s, why.as_str()), (Failed, "Error: boom"));
    }

    #[test]
    fn failed_and_stopped_threads_resume_on_the_next_turn() {
        for s in [Failed, Stopped] {
            assert_eq!(step(s, &Ev::TurnStarted).0, Working);
            assert_eq!(step(s, &Ev::Enqueued).0, Queued);
            // The coordinator can still close one out or park it on the user.
            assert_eq!(apply(s, "x", &Ev::Set(Resolved, "abandoned".into())).0, Resolved);
            // Neither is a question: a stray permission answer leaves it alone.
            assert_eq!(apply(s, "x", &Ev::PermissionAnswered), (s, "x".into()));
        }
    }

    #[test]
    fn the_coordinator_cannot_override_running_work_or_claim_work() {
        assert_eq!(step(Working, &Ev::Set(Resolved, "x".into())).0, Working);
        assert_eq!(step(Idle, &Ev::Set(Working, "x".into())).0, Idle);
        assert_eq!(step(Idle, &Ev::Set(ReadyForReview, "x".into())).0, Idle);
        assert_eq!(step(ReadyForReview, &Ev::Set(Resolved, "done".into())), (Resolved, "done".into()));
        assert_eq!(step(Idle, &Ev::Set(WaitingOnYou, "asked which DB".into())).0, WaitingOnYou);
    }

    #[test]
    fn an_ignored_event_keeps_the_reason() {
        assert_eq!(apply(Resolved, "Merged", &Ev::Set(Working, "x".into())), (Resolved, "Merged".into()));
        assert_eq!(apply(WaitingOnYou, "Which DB?", &Ev::Woken), (WaitingOnYou, "Which DB?".into()));
        assert_eq!(apply(Stopped, "Stopped by you", &Ev::PermissionAnswered), (Stopped, "Stopped by you".into()));
        assert_eq!(apply(Working, "", &Ev::Set(Resolved, "done".into())), (Working, String::new()));
        // An accepted event still replaces it.
        assert_eq!(apply(Stopped, "Stopped by you", &Ev::Set(Resolved, "done".into())), (Resolved, "done".into()));
        assert_eq!(apply(Resolved, "Merged", &Ev::Reopen), (Idle, String::new()));
    }

    #[test]
    fn a_message_wakes_a_resolved_thread() {
        assert_eq!(step(Resolved, &Ev::Woken).0, Idle);
        assert_eq!(step(ReadyForReview, &Ev::Woken).0, ReadyForReview);
    }
}
