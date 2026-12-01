//! Fixture scenes for headless captures (`loom --scene NAME --snap out.png --tree out.json`).
//! No hub, no processes, no disk: each scene builds `UiState` directly.

use crate::state::*;
use loom_core::model::*;
use loom_engine::Probe;
use rune::TextEdit;
use rune_kit::diff::DiffState;

mod lane_c;
pub mod phase4;

pub const SCENES: &[(&str, fn(&mut UiState))] = &[
    ("empty", empty),
    ("new-project", new_project),
    ("conversation", conversation),
    ("suggestions", suggestions),
    ("overview-groups", overview_groups),
    ("thread-open", thread_open),
    ("permission", permission),
    ("decision", decision),
    ("context", context),
    ("scheduled", scheduled),
    ("review", review),
    ("settings-general", settings_general),
    ("settings-memory", settings_memory),
    ("settings-usage", settings_usage),
    ("settings-advanced", settings_advanced),
    ("paused", paused),
    ("cli-missing", cli_missing),
    ("route-choice", route_choice),
    // The activity strip in each of its states.
    ("strip-quiet", strip_quiet),
    ("strip-thinking", strip_thinking),
    ("strip-tool", strip_tool),
    ("strip-waiting", strip_waiting),
    ("strip-parked", strip_parked),
    ("strip-finished", strip_finished),
    // A parked thread, opened: its park line and Resume now.
    ("thread-parked", thread_parked),
    // Both composers with queued messages and their state-aware hints.
    ("composer-queue", composer_queue),
    // A thread's checkpoint list, with a revert that was stopped.
    ("thread-checkpoints", thread_checkpoints),
    // The Review page with comments on diff lines: open, resolved, sent, and one being written.
    ("review-comments", review_comments),
    // Q1: a thread handed off from claude to pi, with its packet open and the trail in the header.
    ("handoff-packet", handoff_packet),
    // Q1: a handoff being prepared (the dither field and words).
    ("handoff-preparing", handoff_preparing),
    // Q1: a parked thread offering "Continue on pi" beside Resume now.
    ("parked-handoff", parked_handoff),
    // Q1: the same, with pi missing: the control is disabled and says why.
    ("handoff-unavailable", handoff_unavailable),
    // Q1: the coordinator's handoff suggestion card.
    ("handoff-suggestion", handoff_suggestion),
    // Q2: the compare view with three attempts in different states (the windowed screenshot).
    ("compare", compare),
    // Q2: the Fan out dialog (prompt, count with 3 preselected, the ceiling and dirty-checkout lines).
    ("fanout-dialog", fanout_dialog),
    // Q2: a picked group: the winner merged, the other two archived.
    ("compare-picked", compare_picked),
    // Q2: the group in the Overview and its card in the conversation.
    ("fanout-overview", fanout_overview),
    // Q2: the coordinator's fan-out suggestion card.
    ("fanout-suggestion", fanout_suggestion),
    // Q3: the Import session list: claude and pi, the project folder and others, resumable and read-only.
    ("import-list", lane_c::import_list),
    // Q3: an imported claude session in a linked worktree, opened, with its imported transcript.
    ("import-thread", lane_c::import_thread),
    // Q3: a read-only import: why, the disabled composer and Continue as new thread.
    ("import-readonly", lane_c::import_readonly),
    // ---- phase 3 lane A (Q1 handoff, Q2 fan-out, Q3 import): add above this line ----
    // ----
    // Q4: the prompt picker over each composer, a merge refused by blocking todos, the todo
    // list, Settings > Prompts, and the coordinator's suggested todos.
    ("prompt-picker", lane_b::prompt_picker),
    ("prompt-picker-thread", lane_b::prompt_picker_thread),
    ("review-blocked", lane_b::review_blocked),
    ("context-todos", lane_b::context_todos),
    ("settings-prompts", lane_b::settings_prompts),
    ("todo-suggestions", lane_b::todo_suggestions),
    // Q5: the icon picker in Settings, the sidebar with project icons beside every row state,
    // and the test-notification button.
    ("settings-icon", lane_b::settings_icon),
    ("sidebar-icons", lane_b::sidebar_icons),
    ("settings-notify", lane_b::settings_notify),
    // ---- phase 3 lane B (Q4 prompts + todos, Q5 icons + notifications): add above this line ----
    // R1: two requests, one live card (the open thread's) and two mirror lines.
    ("permission-two", phase4::permission_two),
    // R1: compare with every kind of refused pick (blocking todos, still working, uncommitted).
    ("compare-todos", phase4::compare_todos),
    // R1: the strip with seven segments at once (rendered at 1280 and at 900 x 600).
    ("strip-crowded", phase4::strip_crowded),
    // R2: deliberately long values on every surface that cuts text (each truncation mode).
    ("long-values", phase4::long_values),
    // R2: the New project dialog with long context chips.
    ("long-values-dialog", phase4::long_values_dialog),
    // R3: the thinking state said once (the strip), the sidebar's goals beside it.
    ("say-once", phase4::say_once),
    // R3: conversation cards as dispatch records beside the rail's live state.
    ("dispatch-records", phase4::dispatch_records),
    // R3: the handoff card's "Continued as a new thread" variant.
    ("handoff-continued", phase4::handoff_continued),
    // R3: the handoff card itself, packet closed.
    ("handoff-card", phase4::handoff_card),
    // R4: both composers idle, and both mid-turn (Stop beside Queue, Steer on the thread).
    ("composer-idle", phase4::composer_idle),
    ("composer-midturn", phase4::composer_midturn),
    // R4: the checkpoints tab with one Revert menu open.
    ("checkpoints-menu", phase4::checkpoints_menu),
    // R4: the prompt picker opened by each composer's library button, attached to it.
    ("picker-composer", phase4::picker_composer),
    ("picker-thread-composer", phase4::picker_thread_composer),
    // R4: a stopped revert with its Details line open.
    ("checkpoints-details", phase4::checkpoints_details),
    // R5: the Overview rail with all seven display states.
    ("overview-states", phase4::overview_states),
    // R5: every built-in icon in the sidebar at its own size.
    ("sidebar-icons-all", phase4::sidebar_icons_all),
    // R6: a fresh project with no threads (rail hidden), the same with the rail opened by
    // hand, and thread prose whose inline code falls at a line end.
    ("rail-empty", phase4::rail_empty),
    ("rail-empty-opened", phase4::rail_empty_opened),
    ("code-wrap", phase4::code_wrap),
    // ---- phase 4: add above this line ----
];

pub const NOW: i64 = 1_796_000_000;

// Phase 3 lane B scenes live in their own file (keeps the two lanes' edits apart).
mod lane_b;

fn probe_ok() -> Probe {
    Probe { provider: "claude".into(), path: Some("/Users/you/.local/bin/claude".into()), source: "login-shell".into(), version: Some("2.1.326 (Claude Code)".into()), signed_in: Some(true), account: None, problems: vec![] }
}

fn project() -> Project {
    Project {
        id: "p-demo".into(),
        slug: "checkout-redesign".into(),
        name: "Checkout redesign".into(),
        icon: String::new(),
        goal: "Ship the new checkout flow without regressing conversion.".into(),
        status: ProjectStatus::Active,
        created: NOW - 86_400,
        coordinator: AgentChoice { provider: "claude".into(), model: "opus".into(), effort: "low".into() },
        threads: AgentChoice { provider: "claude".into(), model: "opus".into(), effort: "medium".into() },
        permission_mode: "acceptEdits".into(),
        max_parallel_threads: 2,
        require_go_ahead: false,
        auto_continue_on_limit: true,
        memory_enabled: true,
        notifications: NotifyMode::Default,
        pull_requests: false,
        repos: vec![Repo { name: "storefront".into(), path: "/Users/you/Developer/storefront".into(), base: "main".into(), use_worktree: true, setup_cmd: "npm ci".into() }],
        env: [("TZ".to_owned(), "UTC".to_owned())].into_iter().collect(),
        next_thread: 7,
        fuse_day: 0,
        fuse_count: 0,
    }
}

fn thread(id: &str, title: &str, state: ThreadState, reason: &str, report: &str, age: i64, ahead: u32) -> ThreadMeta {
    let slug = slugify(title, 28);
    ThreadMeta {
        id: id.into(),
        title: title.into(),
        state,
        reason: reason.into(),
        provider: "claude".into(),
        native_session_id: "00000000-0000-4000-8000-000000000000".into(),
        model: "opus".into(),
        effort: "medium".into(),
        kind: "code".into(),
        repo: Some("storefront".into()),
        base: Some("main".into()),
        base_oid: Some("a1b2c3d".into()),
        branch: Some(format!("loom/checkout-redesign/{id}-{slug}")),
        cwd: format!("/Users/you/Developer/Worktrees/loom/checkout-redesign/storefront/{id}-{slug}"),
        origin: "coordinator".into(),
        created: NOW - age - 600,
        updated: NOW - age,
        resolved_at: None,
        turns: 2,
        started: true,
        memory_rev: String::new(),
        context_hash: String::new(),
        git: GitFacts { ahead, dirty: false, landed: false },
        last_report: report.into(),
        cost_checkpoint_usd: 0.0,
        limit_resets_at: None,
        run_seq: 1,
        pending_prompt: false,
        allowed_tools: Vec::new(),
        prepared: true,
        limit_continued: false,
        limit_park: None,
        reseed: false,
        checkpoint_tree: None,
        segments: Vec::new(),
        seed_packet: None,
        fanout: None,
        pr: None,
        archived: false,
        work_secs: 0,
        imported: None,
    }
}

fn conv(n: u64, kind: &str, text: &str) -> ConvEntry {
    ConvEntry { n, ts: NOW - 3600 + n as i64 * 60, kind: kind.into(), text: text.into(), thread: None, items: vec![], turn: None, status: String::new(), asked: String::new() }
}

fn item(n: u64, kind: &str, text: &str) -> TranscriptItem {
    TranscriptItem { n, ts: NOW - 600 + n as i64 * 10, kind: kind.into(), text: text.into(), tool: String::new(), id: String::new(), status: String::new(), detail: String::new(), ..Default::default() }
}

/// The worktree of the demo's first thread (`thread("t-0001", "Fix flaky checkout total test", …)`).
/// Tool rows carry absolute paths, as the CLI reports them; the view shows them relative.
pub const T1_CWD: &str = "/Users/you/Developer/Worktrees/loom/checkout-redesign/storefront/t-0001-fix-flaky-checkout-total-tes";

fn tool(n: u64, name: &str, detail: &str, status: &str) -> TranscriptItem {
    TranscriptItem { tool: name.into(), id: format!("tu-{n}"), status: status.into(), detail: detail.into(), ..item(n, "tool", "") }
}

/// The shared demo project: a conversation, six threads across every group, a library, memory.
fn base(s: &mut UiState) {
    s.fixture = true;
    s.probed = true;
    s.probes = vec![probe_ok(), Probe { provider: "pi".into(), problems: vec!["not installed".into()], ..Probe::default() }];
    let p = project();
    let slug = p.slug.clone();
    let mut other = project();
    other.slug = "billing-audit".into();
    other.name = "Billing audit".into();
    other.goal = String::new();
    other.repos.clear();
    s.projects = vec![p, other];
    s.current = Some(slug.clone());

    let mut v = ProjectView::default();
    let mut card1 = conv(3, "thread_card", "Fix flaky checkout total test");
    card1.thread = Some("t-0001".into());
    card1.asked = "The checkout total test fails about one run in five. Find out why and fix it; run it 50 times before you report.".into();
    let mut card2 = conv(4, "thread_card", "Add Apple Pay button to cart");
    card2.thread = Some("t-0002".into());
    card2.asked = "Add the Apple Pay button to the cart page, following library/files/cart-spec.md.".into();
    v.conv = vec![
        conv(1, "user", "The checkout total test fails about one run in five, and we still need the Apple Pay button in the cart. Can you get both going?"),
        conv(2, "coordinator", "I've split this into two threads:\n\n- **Fix flaky checkout total test** is looking at the rounding path in `cart/total.ts`.\n- **Add Apple Pay button to cart** is starting from the design in `library/files/cart-spec.md`.\n\nI'll tell you when either needs you."),
        card1,
        card2,
        conv(5, "user", "What did we decide about the release date?"),
        conv(6, "coordinator", "Friday. It moved from Wednesday so the payments review can finish first (saved in project memory under *Release moved to Friday*)."),
        conv(7, "system", "Saved to memory: Checkout tests need TZ=UTC"),
    ];
    v.threads = vec![
        thread("t-0001", "Fix flaky checkout total test", ThreadState::ReadyForReview, "", "Pinned the test clock and fixed a half-cent rounding bug in cart/total.ts. 3 files changed, tests pass 50/50 runs.", 240, 2),
        thread("t-0002", "Add Apple Pay button to cart", ThreadState::Working, "", "", 20, 0),
        thread("t-0003", "Audit payment error copy", ThreadState::WaitingOnYou, "Which locale list should I use: the 12 launch locales or all 31?", "Collected every payment error string; need to know which locales to check.", 900, 0),
        thread("t-0004", "Migrate cart to new price API", ThreadState::Queued, "Waiting for a free worker slot", "", 30, 0),
        thread("t-0005", "Summarize last quarter's checkout incidents", ThreadState::Idle, "", "Wrote incidents-q3.md to the library: 4 incidents, 2 caused by currency rounding.", 7_200, 0),
        thread("t-0006", "Bump stripe-js to 9.2", ThreadState::Resolved, "Merged", "Bumped stripe-js and updated the two call sites that used the removed confirm overload.", 90_000, 1),
    ];
    v.threads[4].kind = "research".into();
    v.threads[4].repo = None;
    v.threads[4].branch = None;
    v.library = vec![
        LibItem { id: "f-1".into(), path: "files/cart-spec.md".into(), origin: "user".into(), thread: None, size: 18_432, sha256: "0".repeat(64), added: NOW - 80_000 },
        LibItem { id: "f-2".into(), path: "files/research/conversion-2026.csv".into(), origin: "user".into(), thread: None, size: 482_113, sha256: "1".repeat(64), added: NOW - 79_000 },
        LibItem { id: "f-3".into(), path: "artifacts/t-0005/incidents-q3.md".into(), origin: "thread".into(), thread: Some("t-0005".into()), size: 6_204, sha256: "2".repeat(64), added: NOW - 7_000 },
        LibItem { id: "f-4".into(), path: "artifacts/t-0003/error-strings.json".into(), origin: "thread".into(), thread: Some("t-0003".into()), size: 22_870, sha256: "3".repeat(64), added: NOW - 900 },
    ];
    v.memory_index = "# Project memory\n\n- [Release moved to Friday](decisions.md#release-moved-to-friday) — release day is Friday\n- [Checkout tests need TZ=UTC](pitfalls.md#checkout-tests-need-tz-utc) — cart total tests assume UTC\n- [Shorter updates](preferences.md#shorter-updates) — keep status updates to two sentences\n".into();
    v.memory_files = vec![
        ("decisions.md".into(), "# Decisions\n\n## Release moved to Friday\n<!-- loom: kind=decision; hook=release day is Friday -->\n\nThe release moved from Wednesday to Friday so the payments review can finish first.\n".into()),
        ("pitfalls.md".into(), "# Pitfalls\n\n## Checkout tests need TZ=UTC\n<!-- loom: kind=pitfall; hook=cart total tests assume UTC -->\n\nRun the cart total tests with TZ=UTC or the midnight rollover case fails.\n".into()),
        ("preferences.md".into(), "# Preferences\n\n## Shorter updates\n<!-- loom: kind=preference; hook=keep status updates to two sentences -->\n\nKeep status updates to two sentences.\n".into()),
    ];
    v.memory_history = 2;
    v.instructions = "Use pnpm, not npm. Every change needs a test. Never touch the legacy `checkout-v1/` folder.".into();
    v.usage = vec![
        UsageRow { ts: NOW - 3000, scope: "coordinator".into(), thread: None, provider: "claude".into(), model: "opus".into(), input: 4_210, output: 380, cache_read: 21_400, cache_write: 3_100, cost_usd: Some(0.0412) },
        UsageRow { ts: NOW - 2000, scope: "thread".into(), thread: Some("t-0001".into()), provider: "claude".into(), model: "opus".into(), input: 18_300, output: 6_120, cache_read: 412_000, cache_write: 38_000, cost_usd: Some(0.8731) },
        UsageRow { ts: NOW - 1000, scope: "thread".into(), thread: Some("t-0003".into()), provider: "claude".into(), model: "opus".into(), input: 9_800, output: 2_240, cache_read: 133_000, cache_write: 12_500, cost_usd: Some(0.3122) },
    ];
    v.meters = RateMeters { status: "allowed".into(), resets_at: Some(NOW + 7_200), five_hour: Some(0.37), seven_day: Some(0.12), seen_at: NOW - 180, provider: "claude".into(), five_hour_resets_at: Some(NOW + 7_200), seven_day_resets_at: Some(NOW + 352_800) };
    s.limits = vec![v.meters.clone()];
    v.schedules = vec![Schedule { id: "s-001".into(), title: "Weekly dependency report".into(), prompt: "List outdated dependencies in storefront and say which are safe to bump.".into(), cron: "0 9 * * 1".into(), enabled: true, last_run: Some(NOW - 400_000), next_run: Some(NOW + 200_000) }];
    v.transcripts.insert(
        "t-0001".into(),
        vec![
            TranscriptItem { status: "sent".into(), ..item(1, "user", "The checkout total test (`cart/total.test.ts`) fails about one run in five. Find the cause and fix it. Keep the fix small and add a regression test.") },
            item(2, "assistant", "I'll reproduce the failure first, then look at how the total is rounded."),
            tool(3, "Bash", "pnpm vitest run cart/total.test.ts --repeat 20", "ok"),
            tool(4, "Read", &format!("{T1_CWD}/src/cart/total.ts"), "ok"),
            item(5, "assistant", "The failure only happens when the run crosses midnight UTC: the test builds a cart with `new Date()` and the tax table is keyed by day. There is also a real bug: half-cent amounts round down in `applyTax`."),
            tool(6, "Edit", &format!("{T1_CWD}/src/cart/total.ts"), "ok"),
            tool(7, "Bash", "pnpm vitest run cart --repeat 50", "ok"),
            TranscriptItem { status: "done".into(), ..item(8, "report", "Pinned the test clock and fixed a half-cent rounding bug in `cart/total.ts`. 3 files changed.\n\nVerified: pnpm vitest run cart --repeat 50 → 50 passed") },
        ],
    );
    v.transcripts.insert(
        "t-0003".into(),
        vec![
            TranscriptItem { status: "sent".into(), ..item(1, "user", "Audit the payment error copy for tone and accuracy.") },
            tool(2, "Grep", "payment.*error", "ok"),
            TranscriptItem { status: "needs_input".into(), ..item(3, "report", "Collected every payment error string.\n\n**Question:** Which locale list should I use: the 12 launch locales or all 31?") },
        ],
    );
    // The one working thread is mid-turn, in a tool.
    v.activity = vec![act("t-0002", "editing cart/ApplePayButton.tsx", 72, 4)];
    s.views.insert(slug, v);
    s.views.insert("billing-audit".into(), ProjectView::default());
    settle_field(s);
}

fn act(tid: &str, action: &str, running: i64, on_action: i64) -> loom_core::activity::ThreadActivity {
    loom_core::activity::ThreadActivity { tid: tid.into(), action: action.into(), action_since: NOW - on_action, turn_started: NOW - running, last_event: NOW - 1, queued: 0 }
}

/// A fixture has no frames to ease through: put the dither field at rest in its state's mode.
fn settle_field(s: &mut UiState) {
    s.field = crate::dither::Field::at(crate::strip::model(s).mode);
}

/// The demo project with every thread at rest: the strip's starting point for its own scenes.
fn strip_base(s: &mut UiState) {
    base(s);
    let v = s.view_mut().unwrap();
    for t in &mut v.threads {
        if !matches!(t.state, ThreadState::Resolved | ThreadState::ReadyForReview) {
            t.state = ThreadState::Idle;
            t.reason.clear();
        }
    }
    v.activity.clear();
}

fn strip_quiet(s: &mut UiState) {
    strip_base(s);
    settle_field(s);
}

fn strip_thinking(s: &mut UiState) {
    strip_base(s);
    let v = s.view_mut().unwrap();
    v.conv.push(conv(8, "user", "Can you also check why the cart badge count lags behind?"));
    v.busy = true;
    settle_field(s);
}

fn strip_tool(s: &mut UiState) {
    strip_base(s);
    let v = s.view_mut().unwrap();
    v.threads[1].state = ThreadState::Working;
    v.threads[3].state = ThreadState::Queued;
    v.threads[3].reason = "Waiting for a free worker slot".into();
    v.activity = vec![act("t-0002", "running pnpm vitest run cart", 134, 21)];
    settle_field(s);
}

fn strip_waiting(s: &mut UiState) {
    permission(s);
    s.open_thread = None;
    let v = s.view_mut().unwrap();
    v.activity.clear();
    settle_field(s);
}

fn strip_parked(s: &mut UiState) {
    strip_base(s);
    let v = s.view_mut().unwrap();
    v.threads[1].state = ThreadState::WaitingOnYou;
    v.threads[1].reason = "Usage limit reached".into();
    v.threads[1].limit_park = Some(LimitPark { since: NOW - 4_500, resets_at: Some(NOW + 2_700), auto: true });
    v.threads[1].limit_resets_at = Some(NOW + 2_700);
    v.transcripts.insert(
        "t-0002".into(),
        vec![
            TranscriptItem { status: "sent".into(), ..item(1, "user", "Implement the Apple Pay button described in library/files/cart-spec.md behind the applePay flag.") },
            tool(2, "Edit", "/src/cart/ApplePayButton.tsx", "ok"),
            item(3, "system", "Usage limit reached. It resets Nov 29 at 3:40 PM. This thread is parked; Loom will resume it shortly after the reset, and nothing will be re-sent."),
        ],
    );
    s.limits = vec![RateMeters { status: "rejected".into(), resets_at: Some(NOW + 2_700), five_hour: Some(1.0), seven_day: Some(0.46), seen_at: NOW - 4_500, provider: "claude".into(), five_hour_resets_at: Some(NOW + 2_700), seven_day_resets_at: Some(NOW + 352_800) }];
    settle_field(s);
}

fn thread_parked(s: &mut UiState) {
    strip_parked(s);
    s.open_thread = Some("t-0002".into());
}

// ---- Q1 handoff scenes -----------------------------------------------------------------------

fn probe_pi() -> Probe {
    Probe { provider: "pi".into(), path: Some("/Users/you/.local/node/bin/pi".into()), source: "path".into(), version: Some("1.7.0".into()), signed_in: Some(true), account: None, problems: vec![] }
}

/// Fix flaky checkout total test (t-0001), two turns on claude so far.
fn handoff_turns() -> Vec<TranscriptItem> {
    vec![
        TranscriptItem { status: "sent".into(), ..item(1, "user", "The checkout total test fails about one run in five. Find out why and fix it.") },
        tool(2, "Bash", "pnpm vitest run src/cart --repeat 20", "ok"),
        item(3, "assistant", "It fails when the run crosses midnight UTC: `cartTotal` reads the date for the tax table. Pinning the clock and fixing a half-cent rounding bug."),
        TranscriptItem { status: "done".into(), ..item(4, "report", "Pinned the test clock and fixed a half-cent rounding bug in cart/total.ts. 3 files changed, tests pass 50/50 runs.") },
        TranscriptItem { status: "sent".into(), ..item(5, "user", "Good. Keep the rounding change behind the roundingV2 flag for now.") },
        tool(6, "Edit", &format!("{T1_CWD}/src/cart/total.ts"), "ok"),
        TranscriptItem { status: "done".into(), ..item(7, "report", "The rounding change is behind roundingV2 (default off). Tests pass with the flag on and off.") },
    ]
}

fn handoff_packet(s: &mut UiState) {
    base(s);
    s.probes = vec![probe_ok(), probe_pi()];
    s.open_thread = Some("t-0001".into());
    let items = handoff_turns();
    let summary = loom_core::handoff::Summary {
        goal: "Make the checkout total test pass reliably.".into(),
        decisions: vec!["Pin the test clock: the failure comes from runs that cross midnight UTC.".into(), "Keep the rounding change behind the roundingV2 flag, default off (the user asked).".into()],
        state: "Fixed and committed on loom/checkout-redesign/t-0001-fix-flaky-checkout-total-test: the pinned clock, the rounding fix behind roundingV2, and a regression test. Tests pass 50/50 with the flag on and off.".into(),
        open_questions: vec!["When should roundingV2 be turned on by default?".into()],
    };
    let packet = loom_core::handoff::packet(&loom_core::handoff::PacketParts { from: "claude", to: "pi", title: "Fix flaky checkout total test", instructions: "Run `pnpm test` before every report. Never push.", summary: &summary, generated: true, items: &items });
    let mut tr = items;
    tr.push(TranscriptItem { id: "claude".into(), tool: "pi".into(), status: "done".into(), detail: "Summary written by pi (haiku), in one call with no tools.".into(), ..item(8, "handoff", &packet) });
    tr.push(TranscriptItem { status: "sent".into(), ..item(9, "user", "Add a changelog entry for the fix.") });
    let v = s.view_mut().unwrap();
    let t = &mut v.threads[0];
    t.segments = vec![
        Segment { provider: "claude".into(), native_session_id: "00000000-0000-4000-8000-000000000000".into(), since: NOW - 840, since_turn: 0, since_n: 0 },
        Segment { provider: "pi".into(), native_session_id: "11111111-0000-4000-8000-000000000000".into(), since: NOW - 120, since_turn: 2, since_n: 8 },
    ];
    t.provider = "pi".into();
    t.model = "haiku".into();
    t.native_session_id = "11111111-0000-4000-8000-000000000000".into();
    t.state = ThreadState::Working;
    v.transcripts.insert("t-0001".into(), tr);
    v.activity.retain(|a| a.tid != "t-0001");
    s.packets_open.insert("t-0001:8".into());
    s.notes.push(StripNote { slug: "checkout-redesign".into(), tid: "t-0001".into(), text: "handed off from claude to pi".into(), tone: crate::strip::Tone::Normal, finished: false, whole: true, at: 0.0, until: 1.0e9 });
    settle_field(s);
}

fn handoff_preparing(s: &mut UiState) {
    base(s);
    s.probes = vec![probe_ok(), probe_pi()];
    s.open_thread = Some("t-0001".into());
    let mut tr = handoff_turns();
    tr.push(TranscriptItem { id: "claude".into(), tool: "pi".into(), status: "preparing".into(), ..item(8, "handoff", "") });
    let v = s.view_mut().unwrap();
    v.transcripts.insert("t-0001".into(), tr);
    s.notes.push(StripNote { slug: "checkout-redesign".into(), tid: "t-0001".into(), text: "preparing the handoff to pi".into(), tone: crate::strip::Tone::Normal, finished: false, whole: false, at: 0.0, until: 1.0e9 });
    settle_field(s);
}

fn parked_handoff(s: &mut UiState) {
    thread_parked(s);
    s.probes = vec![probe_ok(), probe_pi()];
}

fn handoff_unavailable(s: &mut UiState) {
    // The base fixture's pi probe says "not installed".
    thread_parked(s);
}

fn handoff_suggestion(s: &mut UiState) {
    strip_parked(s);
    s.probes = vec![probe_ok(), probe_pi()];
    let v = s.view_mut().unwrap();
    v.conv.push(conv(8, "user", "Is the Apple Pay thread stuck?"));
    v.conv.push(conv(9, "coordinator", "It is parked on your claude usage limit until 3:40 PM. pi could pick it up now if you want."));
    let mut card = conv(10, "handoff_suggestion", "Parked on the usage limit for another 45 minutes; pi could continue it now.");
    card.thread = Some("t-0002".into());
    card.status = "open".into();
    v.conv.push(card);
}

fn thread_checkpoints(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    s.thread_tab = ThreadTab::Checkpoints;
    let cp = |id: u64, turn: u32, kind: &str, summary: &str, files: u32, age: i64| loom_core::checkpoint::Checkpoint {
        id,
        ts: NOW - age,
        turn,
        kind: kind.into(),
        summary: summary.into(),
        files_changed: files,
        transcript_n: id * 3,
        oid: Some(format!("{id:040x}")),
        refname: Some(format!("refs/loom/checkpoints/checkout-redesign/t-0001/{turn:04}")),
        native_session_id: "00000000-0000-4000-8000-000000000000".into(),
        session_turns: turn,
        started: turn > 0,
        cost_checkpoint_usd: 0.0,
        state: ThreadState::ReadyForReview,
        reason: String::new(),
        provider: String::new(),
    };
    let v = s.view_mut().unwrap();
    v.checkpoints.insert(
        "t-0001".into(),
        CheckpointList {
            items: vec![
                cp(1, 0, "start", "Start of the thread", 0, 2_400),
                cp(2, 1, "turn", "Reproduced the flaky run and pinned the test clock.", 2, 1_500),
                cp(3, 2, "turn", "Pinned the test clock and fixed a half-cent rounding bug in cart/total.ts. 3 files changed, tests pass 50/50 runs.", 3, 240),
                cp(4, 2, "before_revert", "Before reverting files to turn 1", 0, 60),
                cp(5, 3, "turn", "Added a regression test that runs the total across midnight in UTC.", 1, 30),
            ],
            files_note: None,
        },
    );
    let changed = vec!["src/cart/total.ts".to_owned(), "notes.txt".to_owned()];
    v.revert_blocked = Some(RevertBlock { tid: "t-0001".into(), text: loom_core::checkpoint::conflict_text(&changed), changed });
    settle_field(s);
}

fn composer_queue(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0002".into());
    let v = s.view_mut().unwrap();
    v.busy = true;
    v.conv.push(conv(8, "user", "Can you also check why the cart badge count lags behind?"));
    v.held = vec![
        HeldMessage { id: 1, text: "And tell me which of the two threads is closer to done.".into(), ts: NOW - 20 },
        HeldMessage { id: 2, text: "Remind me to bump the changelog before the release.".into(), ts: NOW - 5 },
    ];
    v.activity = vec![loom_core::activity::ThreadActivity { queued: 2, ..act("t-0002", "editing cart/ApplePayButton.tsx", 72, 4) }];
    v.transcripts.insert(
        "t-0002".into(),
        vec![
            TranscriptItem { status: "sent".into(), ..item(1, "user", "Implement the Apple Pay button described in library/files/cart-spec.md behind the applePay flag.") },
            item(2, "assistant", "Adding the button component and wiring it into the cart footer."),
            tool(3, "Edit", "/src/cart/ApplePayButton.tsx", "running"),
            TranscriptItem { status: "sent".into(), detail: "steered".into(), ..item(4, "user", "Use the existing PayButton styles, not new ones.") },
            TranscriptItem { status: "queued".into(), ..item(5, "user", "When that is done, add a Storybook story for it.") },
            TranscriptItem { status: "queued".into(), ..item(6, "user", "Then run the cart tests.") },
        ],
    );
    settle_field(s);
}

fn strip_finished(s: &mut UiState) {
    strip_base(s);
    s.notes.push(StripNote { slug: "checkout-redesign".into(), tid: "t-0001".into(), text: "finished: ready for review".into(), tone: crate::strip::Tone::Good, finished: true, whole: false, at: 0.0, until: 1.0e9 });
    settle_field(s);
}

fn empty(s: &mut UiState) {
    s.fixture = true;
    s.probed = true;
    s.probes = vec![probe_ok()];
}

fn new_project(s: &mut UiState) {
    empty(s);
    s.new_project.open = true;
    s.new_project.name = TextEdit::new("Checkout redesign");
    s.new_project.goal = TextEdit::new("Ship the new checkout flow without regressing conversion.");
    s.new_project.repos = vec!["/Users/you/Developer/storefront".into()];
    s.new_project.files = vec!["/Users/you/Documents/cart-spec.md".into()];
}

fn conversation(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
}

fn suggestions(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = s.view_mut().unwrap();
    v.conv.drain(2..);
    v.conv[0].text = "Take a look at the storefront repo and tell me where to start.".into();
    v.conv[1].text = "I looked at the repository layout and the open TODOs. Here are three places to start; nothing runs until you start it.".into();
    let mut sug = conv(3, "suggestions", "");
    sug.status = "open".into();
    sug.items = vec![
        Suggestion { title: "Fix flaky checkout total test".into(), prompt: "cart/total.test.ts fails intermittently. Find the cause, fix it and add a regression test.".into(), repo: Some("storefront".into()), kind: None, started: Some("t-0001".into()), ..Suggestion::default() },
        Suggestion { title: "Add Apple Pay button to cart".into(), prompt: "Implement the Apple Pay button described in library/files/cart-spec.md behind the applePay flag.".into(), repo: Some("storefront".into()), kind: None, started: None, ..Suggestion::default() },
        Suggestion { title: "Summarize last quarter's checkout incidents".into(), prompt: "Read the incident notes in the library and write a one-page summary of causes.".into(), repo: None, kind: Some("research".into()), started: None, ..Suggestion::default() },
    ];
    let mut prop = conv(4, "proposal", "Use pnpm, not npm.\nEvery change needs a test.\nNever touch the legacy `checkout-v1/` folder.\nKeep status updates to two sentences.");
    prop.status = "open".into();
    v.conv.push(sug);
    v.conv.push(prop);
}

fn overview_groups(s: &mut UiState) {
    base(s);
    let v = s.view_mut().unwrap();
    v.threads.push(thread("t-0007", "Roll out price API flag", ThreadState::Landing, "", "Flag default flipped in staging config.", 60, 1));
}

fn thread_open(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
}

/// A thread's question with options: its card above the conversation composer.
fn decision(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = s.view_mut().unwrap();
    let items = v.transcripts.get_mut("t-0003").unwrap();
    let card = items.iter_mut().find(|i| i.kind == "report").unwrap();
    card.question = "Which locale list should I use?".into();
    card.options = vec![
        loom_core::report::Choice { label: "The 12 launch locales".into(), description: "Covers launch markets; done today".into() },
        loom_core::report::Choice { label: "All 31 locales".into(), description: "Complete, but about two more hours of checking".into() },
    ];
    card.recommended = Some(0);
}

fn permission(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0002".into());
    let v = s.view_mut().unwrap();
    v.threads[1].state = ThreadState::WaitingOnYou;
    v.threads[1].reason = "Needs permission: Bash".into();
    v.transcripts.insert(
        "t-0002".into(),
        vec![
            TranscriptItem { status: "sent".into(), ..item(1, "user", "Implement the Apple Pay button described in library/files/cart-spec.md behind the applePay flag.") },
            item(2, "assistant", "I'll add the button component and wire it into the cart footer. First I need the Apple Pay JS types."),
            tool(3, "Read", "/Users/you/Library/Application Support/Loom/projects/checkout-redesign/library/files/cart-spec.md", "ok"),
            TranscriptItem { tool: "Bash".into(), id: "req-1".into(), status: "open".into(), detail: "Install the Apple Pay JS type definitions\npnpm add -D @types/applepayjs".into(), ..item(4, "permission", "") },
        ],
    );
    v.activity.clear();
    settle_field(s);
}

fn context(s: &mut UiState) {
    base(s);
    s.tab = OverviewTab::Context;
}

fn scheduled(s: &mut UiState) {
    base(s);
    s.tab = OverviewTab::Scheduled;
}

const DIFF: &str = "diff --git a/src/cart/total.ts b/src/cart/total.ts\nindex 3f1a2bc..9d4e5f1 100644\n--- a/src/cart/total.ts\n+++ b/src/cart/total.ts\n@@ -12,9 +12,10 @@ export function applyTax(subtotal: number, rate: number): number {\n   if (rate === 0) return subtotal;\n   const tax = subtotal * rate;\n-  // Truncates half cents: 10.005 became 10.00\n-  return subtotal + Math.floor(tax * 100) / 100;\n+  // Round half cents up, in integer cents, so 10.005 becomes 10.01\n+  const cents = Math.round((tax + Number.EPSILON) * 100);\n+  return subtotal + cents / 100;\n }\n \n export function cartTotal(items: Item[], rate: number): number {\ndiff --git a/src/cart/total.test.ts b/src/cart/total.test.ts\nindex 77aa001..c0ffee2 100644\n--- a/src/cart/total.test.ts\n+++ b/src/cart/total.test.ts\n@@ -1,8 +1,14 @@\n import { applyTax, cartTotal } from './total';\n+import { vi } from 'vitest';\n \n describe('cart total', () => {\n+  beforeEach(() => {\n+    vi.useFakeTimers();\n+    vi.setSystemTime(new Date('2026-03-01T12:00:00Z'));\n+  });\n+\n   it('adds tax', () => {\n-    expect(applyTax(100, 0.2)).toBe(120);\n+    expect(applyTax(10.05, 0.1)).toBe(11.06);\n   });\n });\n";

fn review(s: &mut UiState) {
    base(s);
    s.screen = Screen::Review;
    s.review = Some(Review { tid: "t-0001".into(), empty: false, blocker: None, merge_cmd: "git -C '/Users/you/Developer/storefront' checkout main && git -C '/Users/you/Developer/storefront' merge --no-ff loom/checkout-redesign/t-0001-fix-flaky-checkout-total-test".into() });
    s.diff = DiffState::new(rune_kit::diff::parse(DIFF));
}

fn review_comments(s: &mut UiState) {
    review(s);
    let c = |id: u64, path: &str, side: &str, line: u32, text: &str, state: &str, sent: bool| loom_core::comments::DiffComment {
        id,
        path: path.into(),
        side: side.into(),
        line,
        end_line: line,
        line_text: String::new(),
        text: text.into(),
        state: state.into(),
        created: NOW - 900,
        sent: sent.then_some(NOW - 300),
    };
    s.view_mut().unwrap().comments.insert(
        "t-0001".into(),
        vec![
            c(1, "src/cart/total.ts", "new", 15, "Number.EPSILON does not rescue every half-cent case. Do the whole sum in integer cents and divide once at the end.", "open", false),
            c(2, "src/cart/total.test.ts", "new", 7, "Pick a date that is not a DST boundary anywhere.", "resolved", true),
            c(3, "src/cart/format.ts", "new", 3, "This helper is unused now; remove it.", "open", true),
        ],
    );
    s.comment_draft = Some(CommentDraft { path: "src/cart/total.test.ts".into(), side: "new".into(), line: 12, end_line: 12, line_text: "    expect(applyTax(10.05, 0.1)).toBe(11.06);".into() });
    s.comment_edit = TextEdit::new("Add the 10.005 case from the bug report too.");
    s.sync_annotations();
}

fn settings(s: &mut UiState, tab: SettingsTab) {
    base(s);
    s.load_settings_drafts();
    s.screen = Screen::Settings;
    s.settings_tab = tab;
}

fn settings_general(s: &mut UiState) {
    settings(s, SettingsTab::General);
}

fn settings_memory(s: &mut UiState) {
    settings(s, SettingsTab::Memory);
    let body = s.view().unwrap().memory_files[0].1.clone();
    s.memory_file = Some("decisions.md".into());
    s.memory_edit = TextEdit::new(body);
}

fn settings_usage(s: &mut UiState) {
    settings(s, SettingsTab::Usage);
}

fn settings_advanced(s: &mut UiState) {
    settings(s, SettingsTab::Advanced);
}

fn paused(s: &mut UiState) {
    base(s);
    s.projects[0].status = ProjectStatus::Paused;
    let v = s.view_mut().unwrap();
    v.threads[1].state = ThreadState::Idle;
    v.threads[1].reason = "Paused".into();
}

fn cli_missing(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    s.probes = vec![Probe { provider: "claude".into(), problems: vec!["not found on PATH, in your login shell, or in the usual install folders".into()], ..Probe::default() }];
}

fn route_choice(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = s.view_mut().unwrap();
    v.stuck = Some("Claude's replies aren't getting through (the reply was not a valid envelope).".into());
    let mut rc = conv(8, "route_choice", "Also make the Apple Pay button respect the dark theme.");
    rc.status = "open".into();
    v.conv.push(conv(8, "user", "Also make the Apple Pay button respect the dark theme."));
    rc.n = 9;
    v.conv.push(rc);
    s.route_pick = Some(9);
}

// ---- Q2: fan-out compare ----------------------------------------------------------------------

const FAN_PROMPT: &str = "Make cart total calculation exact: no floating-point rounding anywhere between line items and the order total. Keep the public API of cart/total.ts unchanged and add tests for half-cent cases.";

fn fan_member(i: usize, state: ThreadState, report: &str, ahead: u32, dirty: bool, work: i64) -> ThreadMeta {
    let id = format!("t-{:04}", 6 + i);
    let mut t = thread(&id, &format!("Exact cart totals ({i} of 3)"), state, "", report, 120 + i as i64 * 30, ahead);
    t.fanout = Some("f-001".into());
    t.origin = "fanout".into();
    t.git.dirty = dirty;
    t.work_secs = work;
    t.turns = if state == ThreadState::Working { 0 } else { 1 };
    t
}

fn fan_candidate(t: &ThreadMeta, i: usize, adds: usize, dels: usize, files: &[&str], cost: Option<f64>) -> loom_core::fanout::Candidate {
    loom_core::fanout::Candidate {
        tid: t.id.clone(),
        title: t.title.clone(),
        index: i,
        state: t.state,
        reason: String::new(),
        additions: adds,
        deletions: dels,
        files: files.iter().map(|f| f.to_string()).collect(),
        summary: t.last_report.clone(),
        elapsed_secs: t.work_secs,
        cost_usd: cost,
        branch: t.branch.clone().unwrap_or_default(),
        ahead: t.git.ahead,
        dirty: t.git.dirty,
        archived: t.archived,
        from_checkpoint: false,
        note: String::new(),
        winner: false,
        pick_block: None,
        merge_note: None,
        file_lines: vec![],
    }
}

/// The demo project with a fan-out of three running: one finished, one working, one finished
/// with uncommitted work.
fn fan_base(s: &mut UiState) {
    base(s);
    let members = vec![
        fan_member(1, ThreadState::ReadyForReview, "Moved every amount to integer cents (a Cents newtype) and divide once when formatting. 14 new tests for half-cent cases; all 212 pass.", 2, false, 412),
        fan_member(2, ThreadState::Working, "", 1, false, 268),
        fan_member(3, ThreadState::ReadyForReview, "Switched the arithmetic to decimal.js with banker's rounding at the order total. Tests pass; the lockfile change is not committed yet.", 1, true, 355),
    ];
    let mut c = vec![
        fan_candidate(&members[0], 1, 148, 37, &["src/cart/cents.ts", "src/cart/total.ts", "src/cart/total.test.ts", "src/cart/format.ts"], Some(0.6142)),
        fan_candidate(&members[1], 2, 61, 12, &["src/cart/total.ts", "src/cart/round.ts"], Some(0.3307)),
        fan_candidate(&members[2], 3, 92, 41, &["package.json", "pnpm-lock.yaml", "src/cart/total.ts", "src/cart/total.test.ts", "src/cart/tax.ts", "src/cart/discounts.ts", "src/cart/format.ts", "src/cart/types.ts"], Some(0.5288)),
    ];
    // Per-file numbers, as the hub reads them from each attempt's diff.
    c[0].file_lines = vec![("src/cart/cents.ts".into(), 64, 0), ("src/cart/total.ts".into(), 31, 29), ("src/cart/total.test.ts".into(), 48, 2), ("src/cart/format.ts".into(), 5, 6)];
    c[1].file_lines = vec![("src/cart/total.ts".into(), 22, 12), ("src/cart/round.ts".into(), 39, 0)];
    c[2].file_lines = vec![("package.json".into(), 1, 0), ("pnpm-lock.yaml".into(), 38, 0), ("src/cart/total.ts".into(), 24, 21), ("src/cart/total.test.ts".into(), 19, 4), ("src/cart/tax.ts".into(), 4, 6), ("src/cart/discounts.ts".into(), 3, 5), ("src/cart/format.ts".into(), 2, 3), ("src/cart/types.ts".into(), 1, 2)];
    c[1].pick_block = Some("Still working.".into());
    c[2].merge_note = Some("It has uncommitted changes, so the merge will refuse until it commits them.".into());
    let v = s.view_mut().unwrap();
    v.threads.extend(members);
    v.fanouts = vec![FanoutGroup { id: "f-001".into(), title: "Exact cart totals".into(), prompt: FAN_PROMPT.into(), repo: "storefront".into(), base: "main".into(), base_oid: "9f3c2e1a7b".into(), count: 3, members: vec!["t-0007".into(), "t-0008".into(), "t-0009".into()], status: "active".into(), winner: None, created: NOW - 900, updated: NOW - 60, ended: None, notes: Default::default(), reopened: vec![] }];
    v.candidates.insert("f-001".into(), c);
    v.running = 2;
    v.activity.push(act("t-0008", "running pnpm vitest run src/cart", 268, 12));
    let mut card = conv(9, "fanout_card", "Exact cart totals");
    card.thread = Some("f-001".into());
    card.status = "active".into();
    card.items = (7..=9).map(|n| Suggestion { title: format!("Attempt {}", n - 6), started: Some(format!("t-{n:04}")), ..Suggestion::default() }).collect();
    v.conv.push(conv(8, "user", "Try a few ways to make cart totals exact and let me pick."));
    v.conv.push(card);
    settle_field(s);
}

fn compare(s: &mut UiState) {
    fan_base(s);
    s.compare = Some("f-001".into());
    s.screen = Screen::Compare;
}

fn fanout_dialog(s: &mut UiState) {
    base(s);
    s.view_mut().unwrap().dirty_repos = vec!["storefront".into()];
    s.view_mut().unwrap().running = 1;
    s.fanout_dialog = FanoutDialog { open: true, prompt: TextEdit::new(FAN_PROMPT), ..FanoutDialog::default() };
}

fn compare_picked(s: &mut UiState) {
    fan_base(s);
    let v = s.view_mut().unwrap();
    for t in v.threads.iter_mut().filter(|t| t.fanout.is_some()) {
        t.state = ThreadState::Resolved;
        t.turns = 1;
        if t.id == "t-0007" {
            t.reason = "Merged".into();
        } else {
            t.archived = true;
            t.reason = "Archived: another attempt was picked".into();
        }
    }
    v.threads[7].last_report = "Rounded once at the line-item level with a shared roundHalfEven helper. Tests pass.".into();
    v.threads[7].work_secs = 301;
    let g = &mut v.fanouts[0];
    g.status = "picked".into();
    g.winner = Some("t-0007".into());
    g.ended = Some(NOW - 30);
    let c = v.candidates.get_mut("f-001").unwrap();
    for x in c.iter_mut() {
        x.state = ThreadState::Resolved;
        x.merge_note = None;
        if x.tid == "t-0007" {
            x.winner = true;
            x.pick_block = Some("This attempt was picked and merged.".into());
        } else {
            x.archived = true;
            x.from_checkpoint = true;
            x.pick_block = Some("This fan-out is over.".into());
            let branch = x.branch.clone();
            x.note = format!("Worktree removed; branch {branch} and 3 checkpoints kept.");
        }
    }
    c[1].summary = "Rounded once at the line-item level with a shared roundHalfEven helper. Tests pass.".into();
    c[1].elapsed_secs = 301;
    v.activity.retain(|a| a.tid != "t-0008");
    v.running = 0;
    s.compare = Some("f-001".into());
    s.screen = Screen::Compare;
    settle_field(s);
}

fn fanout_overview(s: &mut UiState) {
    fan_base(s);
    s.inspector.set_open(true);
}

fn fanout_suggestion(s: &mut UiState) {
    base(s);
    let v = s.view_mut().unwrap();
    v.conv.push(conv(8, "user", "Cart totals are still off by a cent sometimes. What should we do?"));
    v.conv.push(conv(9, "coordinator", "There are at least two sound approaches (integer cents throughout, or a decimal library). This is a good case for trying both and comparing."));
    let mut card = conv(10, "fanout_suggestion", "");
    card.status = "open".into();
    card.items = vec![Suggestion { title: "Exact cart totals".into(), prompt: FAN_PROMPT.into(), repo: Some("storefront".into()), count: Some(3), ..Suggestion::default() }];
    v.conv.push(card);
}
