//! Phase 4 scenes (the design critique fixes). R1: one live permission card with its mirror
//! lines, and a crowded strip. R2: long values on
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
    let v = scene_view(s);
    v.threads[2].state = ThreadState::from_old(v.threads[2].state.kind(), "Needs permission: Write");
    v.transcripts.entry("t-0003".into()).or_default().push(item(4, Item::Permission(PermissionAsk { text: "".into(), tool: "Write".into(), id: "req-2".into(), status: ReqStatus::Open, detail: "Write the audited strings\nlibrary/artifacts/t-0003/error-strings.json".into(), scope: None, review: None })));
    settle_field(s);
}

/// Seven things at once: waiting on you, a limit park, a stall, two working threads, the
/// coordinator thinking and a queued thread. Rendered at 1280 and at 900 x 600.
pub(super) fn strip_crowded(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    v.busy = true;
    // t-0001: working but silent for three minutes (a stall).
    v.threads[0].state = ThreadState::Working;
    // t-0003: asks permission.
    v.threads[2].state = ThreadState::from_old(v.threads[2].state.kind(), "Needs permission: Bash");
    // t-0005: parked on the usage limit, resumes by itself.
    v.threads[4].state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: NOW - 900, resets_at: Some(NOW + 2_700), auto: true }));
    let mut extra = thread("t-0007", "Refresh checkout snapshot tests", StateKind::Working, "", "", 60, 0);
    extra.origin = ThreadOrigin::Coordinator;
    v.threads.push(extra);
    v.activity = vec![
        loom_core::activity::ThreadActivity { tid: "t-0001".into(), action: "running pnpm vitest run cart".into(), action_since: NOW - 300, turn_started: NOW - 420, last_event: NOW - 190, queued: 0, steps: None, wait: None, perm_review: None },
        act("t-0002", "editing cart/ApplePayButton.tsx", 72, 4),
        act("t-0007", "running pnpm vitest -u", 31, 6),
    ];
    settle_field(s);
}

// ---- R2: text integrity ----

/// A real thread title, 90 characters.
pub const LONG_TITLE: &str = "Fix the flaky checkout total test that fails when a nightly CI run crosses midnight in UTC";
/// A long branch, longer than the thread header's row at any window: alike at the start,
/// different at the end.
pub const LONG_BRANCH: &str = "loom/checkout-redesign/t-0001-fix-flaky-checkout-total-tests-after-the-nightly-ci-run-crosses-midnight-in-utc-and-the-tax-table-rolls-over-to-the-next-day";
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
    // A long project name, so the toolbar title is cut at 900 even with the queue floating and
    // the centre at its widest (the short demo name fits there).
    s.projects[0].name = LONG_PROJECT.into();
    let v = scene_view(s);
    let t = &mut v.threads[0];
    t.title = LONG_TITLE.into();
    if let Workspace::Worktree { branch, .. } = &mut t.workspace {
        *branch = LONG_BRANCH.into();
    }
    let wt = t.cwd.clone();
    if let Some(t) = v.conv[2].body.text_mut() { *t = LONG_TITLE.into(); }
    let items = v.transcripts.entry("t-0001".into()).or_default();
    // At the end of the transcript, where the thread panel opens scrolled to.
    items.push(tool(9, "Read", &format!("{wt}/{DEEP_FILE}"), ToolStatus::Ok));
    items.push(tool(10, "Read", "/Users/you/Library/Application Support/Loom/projects/checkout-redesign/library/files/research/conversion-2026.csv", ToolStatus::Ok));
    items.push(tool(11, "Bash", &format!("pnpm vitest run {wt}/src/checkout/payments --repeat 50 --reporter verbose --testTimeout 20000"), ToolStatus::Ok));
    s.open_thread = Some("t-0001".into());
    s.open_menu = Some(crate::view::thread::details_menu_key("t-0001"));
    // The run of tool rows 9 to 11 is shown expanded, so each detail row is drawn.
    s.tool_runs_open.insert("t-0001:9".into());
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
    let one = |id: &str, title: &str, state: StateKind, reason: &str| {
        
        ProjectView { threads: vec![thread(id, title, state, reason, "", 120, 0)], ..ProjectView::default() }
    };
    s.views.insert("billing-audit".into(), one("t-0001", "Reconcile the March invoices", StateKind::Idle, ""));
    let mut unread = one("t-0001", "Synonym table", StateKind::ReadyForReview, "");
    unread.attention = true;
    s.views.insert("search-ranking".into(), unread);
    let v = scene_view(s);
    v.conv.push(you(8, "Can you also check why the cart badge count lags behind?"));
    v.busy = true;
    v.threads[2].state = StateKind::Idle.into();
    v.activity = vec![act("t-0002", "editing cart/ApplePayButton.tsx", 72, 4)];
    settle_field(s);
}

/// Thread cards in the conversation as dispatch records, beside the queue that carries each
/// thread's live state.
pub(super) fn dispatch_records(s: &mut UiState) {
    base(s);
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
/// same two-line shape, its packet closed. The new thread is named by its title.
pub(super) fn handoff_continued(s: &mut UiState) {
    handoff_packet(s);
    let v = scene_view(s);
    v.threads.push(thread("t-0007", "Continue the flaky checkout fix", StateKind::Working, "", "", 60, 0));
    let tr = v.transcripts.entry("t-0001".into()).or_default();
    if let Some(Item::Handoff { detail, .. }) = tr.iter_mut().map(|i| &mut i.body).find(|b| matches!(b, Item::Handoff { .. })) {
        *detail = "Continued as a new thread, t-0007. Summary written by pi (claude-haiku-5-5), in one call with no tools.".into();
    }
    tr.retain(|i| i.n != 9);
    // The packet closed, so the whole card (both lines and the toggle) is in view.
    s.packets_open.clear();
    settle_field(s);
}

// ---- R4: interaction rules ----

/// A composer idle: the coordinator free, the open thread ready for review, both drafts typed so
/// each send control is enabled. No hint paragraph under either. One composer shows at a time:
/// the coordinator's here, the thread's in `composer_idle_thread`.
pub(super) fn composer_idle(s: &mut UiState) {
    base(s);
    s.draft = TextEdit::new("Which thread is closest to done?");
    s.thread_draft = TextEdit::new("Also run the cart tests once more.");
    settle_field(s);
}

/// A composer mid-turn: the coordinator is working (Stop beside Queue) and the thread is
/// running a turn (Steer, in `composer_midturn_thread`).
pub(super) fn composer_midturn(s: &mut UiState) {
    base(s);
    // The tool row carries the absolute path the CLI reports, inside this thread's worktree.
    let cwd = s.thread("t-0002").map(|t| t.cwd.clone()).unwrap_or_default();
    let v = scene_view(s);
    v.busy = true;
    v.conv.push(you(8, "Can you also check why the cart badge count lags behind?"));
    v.activity = vec![act("t-0002", "editing cart/ApplePayButton.tsx", 72, 4)];
    v.transcripts.insert(
        "t-0002".into(),
        vec![
            user(1, "Implement the Apple Pay button described in library/files/cart-spec.md behind the applePay flag.", Delivery::Sent),
            said(2, "Adding the button component and wiring it into the cart footer."),
            tool(3, "Edit", &format!("{cwd}/src/cart/ApplePayButton.tsx"), ToolStatus::Running),
        ],
    );
    s.draft = TextEdit::new("And the badge on mobile too.");
    s.thread_draft = TextEdit::new("Use the existing PayButton styles.");
    settle_field(s);
}

/// The same moment with the thread open in the centre: its composer, not the coordinator's.
pub(super) fn composer_idle_thread(s: &mut UiState) {
    composer_idle(s);
    s.open_thread = Some("t-0001".into());
}

pub(super) fn composer_midturn_thread(s: &mut UiState) {
    composer_midturn(s);
    s.open_thread = Some("t-0002".into());
}

/// The checkpoints tab (Start and four more) with checkpoint 3's Revert menu open.
pub(super) fn checkpoints_menu(s: &mut UiState) {
    thread_checkpoints(s);
    scene_view(s).revert_blocked = None;
    s.open_menu = Some("checkpoint-menu:3".into());
}

/// A revert stopped by files changed outside the thread, its Details line open: the hub's
/// full explanation under the one sentence.
pub(super) fn checkpoints_details(s: &mut UiState) {
    thread_checkpoints(s);
    s.disclosures.revert_details = true;
}

// ---- R5: language, settings, icons, light ----

/// The right rail with all display states: waiting on you, ready for review, a limit park that
/// needs a manual resume, working, queued, merging, and done.
pub(super) fn overview_states(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    v.threads.push(thread("t-0007", "Roll out price API flag", StateKind::Landing, "", "Flag default flipped in staging config.", 60, 1));
    let mut parked = thread("t-0008", "Translate checkout errors", StateKind::WaitingOnYou, "Usage limit reached", "", 1_500, 0);
    parked.state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: NOW - 1_500, resets_at: None, auto: false }));
    v.threads.push(parked);
    s.open_overview(OverviewTab::Plan);
    s.inspector.set_open(true);
    settle_field(s);
}

/// Every built-in icon in the sidebar at its own 16 points: the six letter-marks (muted toward
/// the accent family) and the four tiles (a coarse check, a sparse diagonal, a dense gradient
/// and a ring), one project each.
pub(super) fn sidebar_icons_all(s: &mut UiState) {
    base(s);
    let first = s.projects[0].clone();
    let names = [
        ("Checkout redesign", "layers"),
        ("Telemetry", "terminal"),
        ("Growth experiments", "leaf"),
        ("Annual report", "chart"),
        ("Release notes", "rocket"),
        ("Support macros", "mail"),
        ("Design Ops", "palette"),
        ("QA Suite", "bug"),
        ("Rune Kit", "sparkles"),
        ("Home Lab", "home"),
    ];
    s.projects = loom_core::icons::TINTS
        .iter()
        .zip(names)
        .enumerate()
        .map(|(i, (tint, (name, sym)))| {
            let mut p = first.clone();
            if i > 0 {
                p.slug = loom_core::model::slugify(name, 30);
                p.repos.clear();
            }
            p.name = name.to_owned();
            p.goal = String::new();
            p.icon = loom_core::icons::format_id(sym, tint.id);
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
    let v = ProjectView {
        conv: vec![
            you(1, "Here's the plan matrix for the new pricing page. Where should we start?"),
            reply(2, "I read the plan matrix and the current page in `site/pricing/`. Two things can start in parallel: the plan cards and the comparison table. Say the word and I'll start a thread for each."),
        ],
        threads_load: crate::state::ThreadsLoad::Loaded,
        ..ProjectView::default()
    };
    s.views.insert("pricing-page".into(), v);
    s.inspector.set_open(true);
    s.entry_seq += 1;
    s.fit_rail();
    settle_field(s);
}

/// The same fresh project with the Overview sheet opened: its empty Threads tab, with Context,
/// Scheduled and Usage beside it.
pub(super) fn rail_empty_opened(s: &mut UiState) {
    rail_empty(s);
    s.open_overview(OverviewTab::Plan);
}

/// The thread in the centre at the standard width with prose whose inline code falls at a line end:
/// the code moves to the next line whole.
pub(super) fn code_wrap(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    v.transcripts.insert(
        "t-0001".into(),
        vec![
            user(1, "The checkout total test fails about one run in five. Find out why and fix it.", Delivery::Sent),
            said(2, CODE_WRAP_PROSE),
        ],
    );
    v.activity.clear();
    settle_field(s);
}

/// The project's name in `long-values`.
pub const LONG_PROJECT: &str = "Northwind checkout redesign for the spring release, with the Apple Pay and Klarna rollout in every storefront locale";

/// The prose in `code-wrap`: its first code span sits at the end of a line in the thread
/// at 1280 x 800, where break-anywhere layout would split it.
pub const CODE_WRAP_PROSE: &str = "The total is computed twice: once in the cart summary and once at checkout, where the currency formatter is rebuilt again and again from scratch with `new Intl.NumberFormat(locale)` for every line item. Caching the formatter per locale makes the totals agree.";

fn sample_principles() -> (Vec<loom_core::principles::PrincipleView>, usize, String) {
    use loom_core::principles::{PrincipleEntry, PrincipleSource, PrincipleView};
    let entries = vec![
        PrincipleView {
            entry: PrincipleEntry {
                id: "design-rules".into(), title: "Design Rules".into(),
                source: PrincipleSource::RepoFile { repo: "storefront".into(), rel_path: "DESIGN.md".into() },
                always_inject: true, digest: "Quiet Loom · Five Inks · Mix 2 28 pt state_tile · 1 Contrast button/region · 0 px CLS · Undo over confirm".into(),
                custom_digest: false, full_bytes: 105_267, content_hash: "aabbccdd11223344".into(), updated_at: NOW - 120, seq: 1,
            },
            abs_path: "/Users/you/code/storefront/DESIGN.md".into(), display_path: "storefront/DESIGN.md".into(),
            missing: false, stale: false, current_bytes: 105_267,
        },
        PrincipleView {
            entry: PrincipleEntry {
                id: "threat-model".into(), title: "Threat Model".into(),
                source: PrincipleSource::RepoFile { repo: "storefront".into(), rel_path: "THREAT_MODEL.md".into() },
                always_inject: true, digest: "Never auto-merge · Untrusted repo files are data · Sandbox blocks network and signing · Hub signs at Land".into(),
                custom_digest: false, full_bytes: 14_540, content_hash: "556677889900aabb".into(), updated_at: NOW - 900, seq: 2,
            },
            abs_path: "/Users/you/code/storefront/THREAT_MODEL.md".into(), display_path: "storefront/THREAT_MODEL.md".into(),
            missing: false, stale: true, current_bytes: 14_820,
        },
        PrincipleView {
            entry: PrincipleEntry {
                id: "product-principles".into(), title: "Product Principles".into(),
                source: PrincipleSource::ProjectDoc { file: "product.md".into() },
                always_inject: true, digest: "Coordinator is home · Local-first · Prototype HTML before Rust · Dogfood daily".into(),
                custom_digest: false, full_bytes: 3_180, content_hash: "1122334455667788".into(), updated_at: NOW - 60, seq: 3,
            },
            abs_path: "/Users/you/Library/Application Support/Loom/projects/checkout-redesign/principles/product.md".into(), display_path: "principles/product.md".into(),
            missing: false, stale: false, current_bytes: 3_180,
        },
    ];
    let preview = "## Lasting principles\n\nConstitutional project docs (bounded digest; read the full file on demand):\n\n- **Design Rules** (`storefront/DESIGN.md`, 102.8 KB): Quiet Loom · Five Inks · Mix 2 28 pt state_tile\n- **Threat Model** (`storefront/THREAT_MODEL.md`, 14.2 KB): Never auto-merge · Hub signs at Land\n".to_owned();
    let len = preview.len();
    (entries, len, preview)
}

/// Option 1A post-failure "What was missing?" diagnostic: Mix 2 card in `thread-notices` +
/// 1-line missing hint in Right Rail Failed card + fixed 2-line sibling `In progress` row.
pub(super) fn thread_diagnostic(s: &mut UiState) {
    use loom_core::diagnostics::{DiagnosticFix, DiagnosticTier, FixTarget, ThreadDiagnostic};
    base(s);
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    v.threads[0].title = "Add WebSocket reconnect backoff".into();
    v.threads[0].prepared = false;
    v.threads[0].state = ThreadState::Failed {
        why: format!("{} vitest: command not found", loom_core::model::SETUP_FAILED),
        retry: None,
    };
    v.threads[1].state = ThreadState::Working;
    v.activity = vec![act("t-0002", "editing cart/ApplePayButton.tsx", 42, 3)];
    v.diagnostics.insert(
        "t-0001".into(),
        ThreadDiagnostic {
            tid: "t-0001".into(),
            tier: DiagnosticTier::Local,
            elapsed_ms: 2,
            fixes: vec![DiagnosticFix {
                id: "setup:storefront:npm-ci".into(),
                headline: "What was missing: Repository setup command".into(),
                explanation: "Worktree started without node_modules. Adding npm ci fixes this thread and all future worktrees.".into(),
                target_badge: "Repo · setup_cmd".into(),
                patch_location: "Project Settings › Repositories › storefront › setup_cmd".into(),
                patch_preview: "+ npm ci".into(),
                apply_resume_label: "Add to setup_cmd & Resume".into(),
                rail_hint: "Missing: npm ci in setup_cmd".into(),
                target: FixTarget::SetupCmd { repo: "storefront".into(), command: "npm ci".into() },
            }],
            ai_pending: false,
            ai_error: None,
            failure_sig: "Failed|setup_failed|".into(),
        },
    );
    settle_field(s);
}

/// Option 2A Lasting Principles shelf in Project Settings › General between Instructions and Memory.
pub(super) fn settings_principles(s: &mut UiState) {
    base(s);
    let (entries, digest_bytes, digest_preview) = sample_principles();
    let v = scene_view(s);
    v.principles = entries;
    v.principles_digest_bytes = digest_bytes;
    v.principles_digest_preview = digest_preview;
    s.screen = Screen::Settings;
    s.settings_tab = SettingsTab::General;
    settle_field(s);
}

/// Overview › Files tab with pinned Lasting Principles group + Tooling notes with 1-click fix.
pub(super) fn overview_principles(s: &mut UiState) {
    base(s);
    let (entries, digest_bytes, digest_preview) = sample_principles();
    let v = scene_view(s);
    v.principles = entries;
    v.principles_digest_bytes = digest_bytes;
    v.principles_digest_preview = digest_preview;
    v.friction.push(FrictionEntry {
        ts: NOW - 300,
        thread: "t-0001".into(),
        turn: 2,
        what: "vitest: command not found in new worktree".into(),
        evidence: "sh: vitest: command not found; node_modules missing".into(),
    });
    s.open_overview(OverviewTab::Context);
    settle_field(s);
}
