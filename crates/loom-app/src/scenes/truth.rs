//! UX review PR B: truthful Done and Merged on Review, typing that is never lost, and an answer on
//! the frame of every press (a message, Review, Merge, a card, a cold thread).

use crate::state::{CardPress, MergePress, UiState};
use loom_core::model::*;
use rune_kit::diff::DiffState;

fn thread_mut<'a>(s: &'a mut UiState, tid: &str) -> Option<&'a mut ThreadMeta> {
    s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == tid))
}

/// Review pressed: the header, Back and a loading line on the first frame, before the diff.
pub(super) fn review_loading(s: &mut UiState) {
    super::review(s);
    s.review_load = crate::state::ReviewLoad::Loading;
    s.diff = DiffState::new(Vec::new());
}

/// A thread marked done that never landed: Done says so, and Merge stays live.
pub(super) fn review_marked_done(s: &mut UiState) {
    super::review(s);
    if let Some(t) = thread_mut(s, "t-0001") {
        t.state = ThreadState::from_old(StateKind::Resolved, "Marked done");
        t.git.landed = false;
    }
}

/// Merge pressed, before the hub answers: "Merging…" and locked.
pub(super) fn review_merge_pressed(s: &mut UiState) {
    super::review(s);
    if let Some(state) = thread_mut(s, "t-0001").map(|t| t.state.clone()) {
        s.merge_press = Some(MergePress { slug: s.current.clone().unwrap_or_default(), tid: "t-0001".into(), state, at: s.clock });
    }
}

/// Loom quit while the coordinator worked on a message: the line offers Send again.
pub(super) fn conv_send_again(s: &mut UiState) {
    super::conversation(s);
    let Some(v) = s.view_mut() else { return };
    let n = v.conv.iter().map(|e| e.n).max().unwrap_or(0) + 1;
    let e = super::conv(n, ConvBody::System { text: "Loom quit while the coordinator was working on your last message. It was not re-sent.".into(), interrupted: Some("Split the checkout total fix into its own pull request.".into()), memory_diff: None });
    v.conv.push(e);
}

/// A thread opened cold, before the hub has read its transcript.
pub(super) fn thread_loading(s: &mut UiState) {
    super::thread_open(s);
    if let Some(v) = s.view_mut() {
        v.transcripts.remove("t-0001");
    }
}

/// A permission card answered by a press, before the hub records it: its buttons are gone.
pub(super) fn permission_sending(s: &mut UiState) {
    super::permission(s);
    s.answering.insert("req-1".into(), CardPress::new("Allow once", false, s.clock));
}

/// A Failed thread whose setup command failed (Re-run setup, Setup log). It is the open thread,
/// so its banner and its queue card show.
pub(super) fn failed_fixes(s: &mut UiState) {
    super::thread_open(s);
    if let Some(t) = thread_mut(s, "t-0001") {
        t.prepared = false;
        t.state = ThreadState::from_old(StateKind::Failed, &format!("Error: workspace could not be created: {SETUP_FAILED}: npm ERR! code ELIFECYCLE npm ERR! errno 1"));
    }
}
