//! Phase 4 scenes (the design critique fixes). R1: one live permission card with its mirror
//! lines, compare with every kind of refused pick, and a crowded strip.

use super::*;

/// Two threads ask permission at once; one of them is open. Its card is the one live card on
/// screen; the conversation mirrors both requests as read-only lines.
pub(super) fn permission_two(s: &mut UiState) {
    permission(s);
    let v = s.view_mut().unwrap();
    v.threads[2].reason = "Needs permission: Write".into();
    v.transcripts.get_mut("t-0003").unwrap().push(TranscriptItem { tool: "Write".into(), id: "req-2".into(), status: "open".into(), detail: "Write the audited strings\nlibrary/artifacts/t-0003/error-strings.json".into(), ..item(4, "permission", "") });
    settle_field(s);
}

/// The 3-attempt compare with two blocking todos unchecked: the finished, clean attempt is
/// refused for them, the working one is still working, the dirty one has uncommitted changes.
pub(super) fn compare_todos(s: &mut UiState) {
    compare(s);
    let todo = |id: u64, text: &str| loom_core::todos::Todo { id, text: text.into(), done: false, blocks_merge: true, created: NOW - 600, source: None };
    s.view_mut().unwrap().todos = vec![todo(1, "Confirm half-cent rounding with finance"), todo(2, "Update the cart API changelog")];
}

/// Seven things at once: waiting on you, a limit park, a stall, two working threads, the
/// coordinator thinking and a queued thread. Rendered at 1280 and at 900 x 600.
pub(super) fn strip_crowded(s: &mut UiState) {
    base(s);
    let v = s.view_mut().unwrap();
    v.busy = true;
    // t-0001: working but silent for three minutes (a stall).
    v.threads[0].state = ThreadState::Working;
    // t-0003: asks permission.
    v.threads[2].reason = "Needs permission: Bash".into();
    // t-0005: parked on the usage limit, resumes by itself.
    v.threads[4].state = ThreadState::WaitingOnYou;
    v.threads[4].reason = "Usage limit reached".into();
    v.threads[4].limit_park = Some(LimitPark { since: NOW - 900, resets_at: Some(NOW + 2_700), auto: true });
    let mut extra = thread("t-0007", "Refresh checkout snapshot tests", ThreadState::Working, "", "", 60, 0);
    extra.origin = "coordinator".into();
    v.threads.push(extra);
    v.activity = vec![
        loom_core::activity::ThreadActivity { tid: "t-0001".into(), action: "running pnpm vitest run cart".into(), action_since: NOW - 300, turn_started: NOW - 420, last_event: NOW - 190, queued: 0 },
        act("t-0002", "editing cart/ApplePayButton.tsx", 72, 4),
        act("t-0007", "running pnpm vitest -u", 31, 6),
    ];
    settle_field(s);
}
