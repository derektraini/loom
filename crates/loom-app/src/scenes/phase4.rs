//! Phase 4 scenes (the design critique fixes). R1: one live permission card with its mirror
//! lines, compare with every kind of refused pick, and a crowded strip. R2: long values on
//! every surface that cuts text, and long context chips in the New project dialog. R3: the
//! thinking state said once (the strip), conversation cards as dispatch records beside the
//! rail, and the handoff card's two lines. R4: both composers idle and mid-turn (the send
//! control carries the Enter rule), the checkpoints tab with a Revert menu open, a stopped
//! revert's details, and the prompt picker attached to each composer. R5: the Overview rail
//! with every one of the seven display states, Settings General with no Save button, the
//! sidebar's project icons at sidebar size, and the merge-refused banner.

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
    // A long project name, so the toolbar title is cut at 900 even with the coordinator pane at
    // its R6 minimum (the short demo name now fits there).
    s.projects[0].name = LONG_PROJECT.into();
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

// ---- R3: say it once ----

/// The coordinator thinks with nothing streamed yet while a thread works in its open panel. The
/// strip is the one place that says so; the conversation shows nothing new; the sidebar's rows
/// show their goals (a busy one, a paused one with its status word, one wrapped to two lines
/// with the unread dot, one without a goal), never activity and never a wordless mark.
pub(super) fn say_once(s: &mut UiState) {
    base(s);
    let mut extra = |slug: &str, name: &str, goal: &str, status: ProjectStatus| {
        let mut p = project();
        p.slug = slug.into();
        p.name = name.into();
        p.goal = goal.into();
        p.status = status;
        p.repos.clear();
        s.projects.push(p);
    };
    extra("design-system", "Design system", "Tokens, type scale and the button family.", ProjectStatus::Paused);
    extra("search-ranking", "Search ranking", LONG_GOAL, ProjectStatus::Active);
    let one = |id: &str, title: &str, state: ThreadState, reason: &str| {
        let mut v = ProjectView::default();
        v.threads = vec![thread(id, title, state, reason, "", 120, 0)];
        v
    };
    s.views.insert("billing-audit".into(), one("t-0001", "Reconcile the March invoices", ThreadState::Idle, ""));
    let mut unread = one("t-0001", "Synonym table", ThreadState::ReadyForReview, "");
    unread.attention = true;
    s.views.insert("search-ranking".into(), unread);
    let v = s.view_mut().unwrap();
    v.conv.push(conv(8, "user", "Can you also check why the cart badge count lags behind?"));
    v.busy = true;
    v.threads[2].state = ThreadState::Idle;
    v.threads[2].reason.clear();
    v.activity = vec![act("t-0002", "editing cart/ApplePayButton.tsx", 72, 4)];
    s.open_thread = Some("t-0002".into());
    settle_field(s);
}

/// Thread cards and a fan-out card in the conversation as dispatch records, beside the rail
/// that carries each thread's live state.
pub(super) fn dispatch_records(s: &mut UiState) {
    fan_base(s);
    s.inspector.set_open(true);
}

/// The handoff card with its packet closed, so its title and subline are in view (in
/// `handoff-packet` the open packet scrolls them above the panel's edge).
pub(super) fn handoff_card(s: &mut UiState) {
    handoff_packet(s);
    s.packets_open.clear();
    settle_field(s);
}

/// A read-only import continued as a new thread: the handoff card's other variant, in the
/// same two-line shape, its packet closed.
pub(super) fn handoff_continued(s: &mut UiState) {
    handoff_packet(s);
    let v = s.view_mut().unwrap();
    let tr = v.transcripts.get_mut("t-0001").unwrap();
    let h = tr.iter_mut().find(|i| i.kind == "handoff").unwrap();
    h.detail = "Continued as a new thread, t-0007. Summary written by pi (haiku), in one call with no tools.".into();
    tr.retain(|i| i.n != 9);
    // The packet closed, so the whole card (both lines and the toggle) is in view.
    s.packets_open.clear();
    settle_field(s);
}

// ---- R4: interaction rules ----

/// Both composers idle: the coordinator free, the open thread ready for review, both drafts
/// typed so each send control is enabled. No hint paragraph under either.
pub(super) fn composer_idle(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    s.draft = TextEdit::new("Which thread is closest to done?");
    s.thread_draft = TextEdit::new("Also run the cart tests once more.");
    settle_field(s);
}

/// Both composers mid-turn: the coordinator is working (Stop beside Queue) and the open thread
/// is running a turn on claude (Steer).
pub(super) fn composer_midturn(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0002".into());
    // The tool row carries the absolute path the CLI reports, inside this thread's worktree.
    let cwd = s.thread("t-0002").map(|t| t.cwd.clone()).unwrap_or_default();
    let v = s.view_mut().unwrap();
    v.busy = true;
    v.conv.push(conv(8, "user", "Can you also check why the cart badge count lags behind?"));
    v.activity = vec![act("t-0002", "editing cart/ApplePayButton.tsx", 72, 4)];
    v.transcripts.insert(
        "t-0002".into(),
        vec![
            TranscriptItem { status: "sent".into(), ..item(1, "user", "Implement the Apple Pay button described in library/files/cart-spec.md behind the applePay flag.") },
            item(2, "assistant", "Adding the button component and wiring it into the cart footer."),
            tool(3, "Edit", &format!("{cwd}/src/cart/ApplePayButton.tsx"), "running"),
        ],
    );
    s.draft = TextEdit::new("And the badge on mobile too.");
    s.thread_draft = TextEdit::new("Use the existing PayButton styles.");
    settle_field(s);
}

/// The checkpoints tab (Start and four more) with checkpoint 3's Revert menu open.
pub(super) fn checkpoints_menu(s: &mut UiState) {
    thread_checkpoints(s);
    s.view_mut().unwrap().revert_blocked = None;
    s.open_menu = Some("checkpoint-menu:3".into());
}

/// A revert stopped by files changed outside the thread, its Details line open: the hub's
/// full explanation under the one sentence.
pub(super) fn checkpoints_details(s: &mut UiState) {
    thread_checkpoints(s);
    s.revert_details = true;
}

/// The prompt picker opened by the coordinator composer's library button.
pub(super) fn picker_composer(s: &mut UiState) {
    super::lane_b::prompt_picker(s);
    s.picker = Some(crate::view::prompts::Picker { target: crate::view::prompts::Target::Coordinator, sel: 0, instant: false });
}

/// The prompt picker opened by the thread composer's library button.
pub(super) fn picker_thread_composer(s: &mut UiState) {
    super::lane_b::prompt_picker_thread(s);
    s.picker = Some(crate::view::prompts::Picker { target: crate::view::prompts::Target::Thread, sel: 1, instant: false });
}

// ---- R5: language, settings, icons, light ----

/// The Overview rail with all seven display states: waiting on you, ready for review, a limit
/// park that needs a manual resume, working, queued, merging, and two threads that are done
/// (one idle, one resolved: both read "Done").
pub(super) fn overview_states(s: &mut UiState) {
    base(s);
    let v = s.view_mut().unwrap();
    v.threads.push(thread("t-0007", "Roll out price API flag", ThreadState::Landing, "", "Flag default flipped in staging config.", 60, 1));
    let mut parked = thread("t-0008", "Translate checkout errors", ThreadState::WaitingOnYou, "Usage limit reached", "", 1_500, 0);
    parked.limit_park = Some(LimitPark { since: NOW - 1_500, resets_at: None, auto: false });
    v.threads.push(parked);
    s.inspector.set_open(true);
    settle_field(s);
}

/// Every built-in icon in the sidebar at its own 16 points: the six letter-marks (muted toward
/// the accent family) and the four tiles (a coarse check, a sparse diagonal, a dense gradient
/// and a ring), one project each.
pub(super) fn sidebar_icons_all(s: &mut UiState) {
    base(s);
    let first = s.projects[0].clone();
    let names = ["Checkout redesign", "Telemetry", "Growth experiments", "Annual report", "Release notes", "Support macros", "Weave", "Twill", "Dusk", "Halo"];
    s.projects = loom_core::icons::ICONS
        .iter()
        .zip(names)
        .enumerate()
        .map(|(i, (icon, name))| {
            let mut p = first.clone();
            if i > 0 {
                p.slug = loom_core::model::slugify(name, 30);
                p.repos.clear();
            }
            p.name = if icon.id.starts_with("tile-") { format!("{name} tile") } else { name.to_owned() };
            p.goal = String::new();
            p.icon = icon.id.to_owned();
            p
        })
        .collect();
    settle_field(s);
}

// ---- R6: space and navigation ----

/// A project that has just been created: the coordinator has said hello and there are no
/// threads, so the rail is hidden and the conversation has the width.
pub(super) fn rail_empty(s: &mut UiState) {
    base(s);
    let p = &mut s.projects[0];
    p.slug = "pricing-page".into();
    p.name = "Pricing page".into();
    p.goal = "Rewrite the pricing page around the three new plans.".into();
    s.current = Some("pricing-page".into());
    let mut v = ProjectView::default();
    v.conv = vec![
        conv(1, "user", "Here's the plan matrix for the new pricing page. Where should we start?"),
        conv(2, "coordinator", "I read the plan matrix and the current page in `site/pricing/`. Two things can start in parallel: the plan cards and the comparison table. Say the word and I'll start a thread for each."),
    ];
    v.threads_loaded = true;
    s.views.insert("pricing-page".into(), v);
    s.inspector.set_open(true);
    s.entry_seq += 1;
    s.fit_rail();
    settle_field(s);
}

/// The same fresh project with the rail opened by hand: the Overview's empty Threads tab, with
/// Context and Scheduled beside it.
pub(super) fn rail_empty_opened(s: &mut UiState) {
    rail_empty(s);
    s.toggle_rail();
}

/// The thread panel at the standard width with prose whose inline code falls at a line end:
/// the code moves to the next line whole.
pub(super) fn code_wrap(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    let v = s.view_mut().unwrap();
    v.transcripts.insert(
        "t-0001".into(),
        vec![
            TranscriptItem { status: "sent".into(), ..item(1, "user", "The checkout total test fails about one run in five. Find out why and fix it.") },
            item(2, "assistant", CODE_WRAP_PROSE),
        ],
    );
    v.activity.clear();
    settle_field(s);
}

/// The project's name in `long-values`.
pub const LONG_PROJECT: &str = "Northwind checkout redesign for the spring release";

/// The prose in `code-wrap`: its first code span sits at the end of a line in the thread panel
/// at 1280 x 800, where break-anywhere layout would split it.
pub const CODE_WRAP_PROSE: &str = "The total is computed twice: once in the cart summary and once at checkout, where the formatter is built with `new Intl.NumberFormat(locale)` for every line item. Caching the formatter per locale makes the totals agree.";
