//! Phase 4 scenes (the design critique fixes). R1: one live permission card with its mirror
//! lines, compare with every kind of refused pick, and a crowded strip. R2: long values on
//! every surface that cuts text, and long context chips in the New project dialog.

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

// ---- R2: text integrity ----

/// A real thread title, 90 characters.
pub const LONG_TITLE: &str = "Fix the flaky checkout total test that fails when a nightly CI run crosses midnight in UTC";
/// A real branch, 60 characters: alike at the start, different at the end.
pub const LONG_BRANCH: &str = "loom/checkout-redesign/t-0001-fix-flaky-checkout-total-tests";
/// A project goal longer than any row it sits in.
pub const LONG_GOAL: &str = "Ship the new checkout flow to every storefront locale without regressing conversion, payment success or the accessibility audit, before the Friday release.";
/// A prompt description that does not fit its picker row.
pub const LONG_DESCRIPTION: &str = "Run the failing test, read the whole output and the code it covers, and explain the cause in two sentences before proposing any fix";
/// A deep path inside the open thread's worktree (shown relative to it).
pub const DEEP_FILE: &str = "src/checkout/payments/providers/apple-pay/adapters/legacy/normalize-merchant-capabilities.test.ts";

/// Deliberately long values on every surface that cuts text: the thread header's wrapped
/// title and its middle-cut branch, tool rows with a deep path in the worktree and one outside
/// it, the long goal, a thread card, and the prompt picker with a long description.
pub(super) fn long_values(s: &mut UiState) {
    base(s);
    s.projects[0].goal = LONG_GOAL.into();
    let v = s.view_mut().unwrap();
    let t = &mut v.threads[0];
    t.title = LONG_TITLE.into();
    t.branch = Some(LONG_BRANCH.into());
    let wt = t.cwd.clone();
    v.conv[2].text = LONG_TITLE.into();
    let items = v.transcripts.get_mut("t-0001").unwrap();
    // At the end of the transcript, where the thread panel opens scrolled to.
    items.push(tool(9, "Read", &format!("{wt}/{DEEP_FILE}"), "ok"));
    items.push(tool(10, "Read", "/Users/you/Library/Application Support/Loom/projects/checkout-redesign/library/files/research/conversion-2026.csv", "ok"));
    items.push(tool(11, "Bash", &format!("pnpm vitest run {wt}/src/checkout/payments --repeat 50 --reporter verbose --testTimeout 20000"), "ok"));
    v.prompts = vec![
        loom_core::prompts::Prompt { id: "pr-001".into(), name: "Explain the failing test before touching anything in the checkout code".into(), description: LONG_DESCRIPTION.into(), body: "Run the failing test and explain the cause in two sentences.".into() },
        loom_core::prompts::Prompt { id: "pr-002".into(), name: "Checkout test run".into(), description: "The cart suite with the right timezone".into(), body: "Run the cart tests with TZ=UTC.".into() },
    ];
    s.open_thread = Some("t-0001".into());
    s.picker = Some(crate::view::prompts::Picker { target: crate::view::prompts::Target::Coordinator, sel: 0, instant: true });
    settle_field(s);
}

/// The New project dialog with long context chips: a repository with a long name, a deep file
/// inside it (shown relative to it) and a deep file outside it (home as "~").
pub(super) fn long_values_dialog(s: &mut UiState) {
    new_project(s);
    let repo = "/Users/you/Developer/clients/northwind/storefront-checkout-monorepo-2026";
    s.new_project.name = rune::TextEdit::new("Northwind checkout redesign");
    s.new_project.goal = rune::TextEdit::new(LONG_GOAL);
    s.new_project.repos = vec![repo.into()];
    s.new_project.files = vec![
        format!("{repo}/docs/architecture/decisions/0042-checkout-payment-provider-abstraction-and-fallbacks.md").into(),
        "/Users/you/Library/Mobile Documents/com~apple~CloudDocs/Planning/2026/Q4/checkout-redesign-research-interview-notes-final-v3.md".into(),
    ];
}
