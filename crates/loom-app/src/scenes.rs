//! Fixture scenes for headless captures (`loom --scene NAME --snap out.png --tree out.json`).
//! No hub, no processes, no disk: each scene builds `UiState` directly.

use crate::state::*;
use loom_core::model::*;
use loom_engine::Probe;
use rune::TextEdit;

mod board;
mod image_scenes;
mod lane_c;
mod terminal;
mod truth;
pub mod phase4;

/// Builds one scene on a fresh state.
type SceneFn = fn(&mut UiState);

pub const SCENES: &[(&str, SceneFn)] = &[
    ("empty", empty),
    ("empty-probing", empty_probing),
    ("empty-pi-missing", empty_pi_missing),
    ("empty-pi-auth", empty_pi_auth),
    ("empty-pi-broken", empty_pi_broken),
    ("empty-offline", empty_offline),
    ("empty-perm-denied", empty_perm_denied),
    ("empty-loomctl-conflict", empty_loomctl_conflict),
    ("loom-settings-loomctl-conflict", loom_settings_loomctl_conflict),
    ("welcome-fresh", welcome_fresh),
    ("welcome-threads", welcome_threads),
    // T2.4: the Cmd+K palette with every kind of row.
    ("palette-open", palette_open),
    ("palette-messages", palette_messages),
    ("palette-fallback", palette_fallback),
    ("new-project", new_project),
    ("conversation", conversation),
    // Two toasts, a short one and one that wraps, each with its Dismiss button.
    ("toast", toast),
    // Thread reports and answered questions arriving back to back, as in a long-running project.
    ("conv-reports", conv_reports),
    // Away Summary card (high-volume catch_up with top-5 disclosure + Needs-you rail cards).
    ("away-summary", away_summary),
    ("away-summary-quiet", away_summary_quiet),
    // Live Cross-Project Triage (Option B): Right Rail `All · N` mode and urgency-first `⌘K`.
    ("cross-project-all", cross_project_all),
    ("cross-project-palette", cross_project_palette),
    // Cross-project Coordinator messaging (t-0429): Card B, in-flight Strand, 24 pt receipts, Settings > Workflow.
    ("cross-project-card-b", cross_project_card_b),
    ("cross-project-inflight", cross_project_inflight),
    ("cross-project-receipt", cross_project_receipt),
    ("settings-cross-project", settings_cross_project),
    // The Coordinator board's In progress group, and outcome lines of every kind.
    ("board-progress", board::board_progress),
    ("outcome-lines", board::outcome_lines),
    ("outcome-lines-folded", board::outcome_lines_folded),
    ("outcome-lines-folded-open", board::outcome_lines_folded_open),
    // A turn ending under the board, for `--script`/`--at` captures: the row flies into its line.
    ("board-turn-end", board::board_turn_end),
    // The `@` thread picker over the coordinator composer.
    ("mention-menu", mention_menu),
    // File references in messages: code that names an existing file or folder and Markdown file
    // links are links; code that names nothing there stays code.
    ("path-links", path_links),
    ("path-links-thread", path_links_thread),
    ("long-path-links", long_path_links),
    ("long-path-links-thread", long_path_links_thread),
    ("suggestions", suggestions),
    ("sidebar-signals", sidebar_signals),
    ("overview-groups", overview_groups),
    ("thread-open", thread_open),
    ("thread-context-popover", thread_context_popover),
    ("thread-ports", thread_ports),
    ("thread-unread", thread_unread),
    ("thread-steps", thread_steps),
    ("thread-steps-long", thread_steps_long),
    // Runs of tool calls folded into one summary row each; the second run is expanded.
    ("thread-tool-runs", thread_tool_runs),
    // The activity rail: phase labels, a failed run's red dot and worded tag, the running head.
    ("thread-activity-rail", thread_activity_rail),
    // A running command's output as a log card (the 14 reference lines), under a folded run.
    ("thread-log-card", thread_log_card),
    // The bottom terminal pane under a thread, replaying a recorded byte stream; it follows the theme.
    ("terminal-open", terminal::terminal_open),
    ("terminal-split", terminal::terminal_split),
    ("permission", permission),
    ("permission-scope-outside", permission_scope_outside),
    ("permission-ai-reviewed", permission_ai_reviewed),
    ("decision", decision),
    ("research-decision", research_decision),
    ("research-decision-staged", research_decision_staged),
    ("research-decision-closed", research_decision_closed),
    // The "Needs you" queue, with the coordinator and with a thread open, and its worst-case rows.
    ("queue", queue),
    ("queue-thread", queue_thread),
    ("queue-worst", queue_worst),
    ("queue-float", queue_float),
    // The right rail's Ready to land section: collapsed, expanded, long transcript, and After-chain + peer-wait showcase.
    ("board-ready", board::board_ready),
    ("board-ready-expanded", board::board_ready_expanded),
    ("board-ready-long", board::board_ready_long),
    ("ready-chain", board::ready_chain),
    ("ready-stack", board::ready_stack),
    ("land-queue", board::land_queue),
    ("thread-stack-popover", board::thread_stack_popover),
    ("stall-card", stall_card),
    ("transient-retry", transient_retry),
    ("thread-model-paused", thread_model_paused),
    ("settings-memory-review", settings_memory_review),
    ("thread-quiet", thread_quiet),
    ("pi-permission-waiting", pi_permission_waiting),
    ("context", context),
    ("overview-files", overview_files),
    ("overview-files-images", overview_files_images),
    ("overview-plan", overview_plan),
    ("overview-plan-empty", overview_plan_empty),
    ("overview-plan-worst", overview_plan_worst),
    ("overview-plan-refresh", overview_plan_refresh),
    ("constellation", constellation),
    ("constellation-weave", constellation_weave),
    ("constellation-cold-start", constellation_cold_start),
    ("constellation-synthesizing", constellation_synthesizing),
    ("constellation-bg-weaving", constellation_bg_weaving),
    ("constellation-bg-arrived", constellation_bg_arrived),
    ("constellation-bg-error", constellation_bg_error),
    ("whats-new", whats_new),
    ("review", review),
    // UX review PR B: Review before its diff, Done that never landed, and Merge pressed;
    // a message drawn at once, Send again, a cold thread, and a permission card answered.
    ("review-loading", truth::review_loading),
    ("review-marked-done", truth::review_marked_done),
    ("review-merge-pressed", truth::review_merge_pressed),
    ("conv-send-again", truth::conv_send_again),
    ("thread-loading", truth::thread_loading),
    ("permission-sending", truth::permission_sending),
    ("failed-fixes", truth::failed_fixes),
    // Open PR on Review: idle, and how a press ended.
    ("review-pr", review_pr),
    ("review-pr-done", review_pr_done),
    ("review-pr-failed", review_pr_failed),
    ("review-pr-merge", review_pr_merge),
    ("review-pr-signing", review_pr_signing),
    ("review-pr-draft", review_pr_draft),
    ("review-pr-merged", review_pr_merged),
    ("review-pr-stack", board::review_pr_stack),
    // The skipped-test check's findings on Review: informational, the merge stays live.
    ("review-silenced", review_silenced),
    // Modified existing tests receipt on Review (expanded): informational, the merge stays live.
    ("review-modified-tests", review_modified_tests),
    // Per-turn verification artifact gallery + expanded Cargo test failure drill-down on Review.
    ("review-artifacts", review_artifacts),
    ("settings-general", settings_general),
    ("settings-agents", settings_agents),
    ("settings-workflow", settings_workflow),
    // The pre_tool policy script on Workflow: set, and a path that cannot be one.
    ("settings-pre-tool", settings_pre_tool),
    ("settings-reset-all", settings_reset_all),
    ("settings-environment", settings_environment),
    // Settings IA phase 4: the app-wide instructions and variables a project inherits.
    ("settings-environment-layers", settings_environment_layers),
    ("settings-grants", settings_grants),
    ("settings-memory", settings_memory),
    ("settings-usage", settings_usage),
    ("settings-manage", settings_manage),
    // Loom Settings (app-wide): each tab with a project open, and General with no project at all.
    ("loom-settings", loom_settings_general),
    ("loom-settings-agents", loom_settings_agents),
    // Agents > Models: pi's 21 models by backend, with some hidden (one of them a default in use).
    ("loom-settings-models", loom_settings_models),
    ("loom-settings-workflow", loom_settings_workflow),
    ("loom-settings-workflow-layers", loom_settings_workflow_layers),
    ("loom-settings-usage", loom_settings_usage),
    ("loom-settings-usage-empty", loom_settings_usage_empty),
    // Appearance pinned to Light: drawn light even under a dark system theme (`--theme dark`).
    ("loom-settings-appearance-light", loom_settings_appearance_light),
    ("loom-settings-advanced", loom_settings_advanced),
    ("loom-settings-tot", loom_settings_tot),
    ("loom-settings-no-project", loom_settings_no_project),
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
    // Each composer with queued messages and its state-aware send control.
    ("composer-queue", composer_queue),
    ("composer-queue-thread", composer_queue_thread),
    // A thread's checkpoint list, with a revert that was stopped.
    ("thread-checkpoints", thread_checkpoints),
    // The Review page with comments on diff lines: open, resolved, sent, moved, adrift, and draft.
    ("review-comments", review_comments),
    // Review page with explain-first diff ordering: core/config open above collapsed test/lockfile.
    ("review-explain-first", review_explain_first),
    ("review-nit-edit", review_nit_edit),
    // Start fresh: a pi thread on a new pi session, with its handoff packet open.
    ("handoff-packet", handoff_packet),
    // Start fresh being prepared (the dither field and words).
    ("handoff-preparing", handoff_preparing),
    // A legacy thread that ran on claude: read-only, with its banner and Continue as new thread.
    ("thread-legacy", thread_legacy),
    ("pi-model-switch-parked", pi_model_switch_parked),
    ("pi-model-pending", pi_model_pending),
    ("pi-model-menu", pi_model_menu),
    // Models hidden in Loom Settings leave the composer model picker while the thread's own hidden
    // model stays, and Manage models… remains in its footer.
    ("pi-model-menu-curated", pi_model_menu_curated),
    ("thread-midturn-model-switch", thread_midturn_model_switch),
    ("coord-midturn-model-switch", coord_midturn_model_switch),
    // Q3: an imported pi session in a linked worktree, opened, with its imported transcript.
    ("import-thread", lane_c::import_thread),
    // Q3: a read-only import: why, the disabled composer and Continue as new thread.
    ("import-readonly", lane_c::import_readonly),
    // ----
    // Q4 / Safeguards S3: the prompt picker over each composer, the Review page's safeguards
    // (mixed: verified + stale + needs you + failed; all verified; empty; row menu open),
    // Settings > Prompts, and the coordinator's suggested checks.
    ("review-checks", lane_b::review_checks),
    ("review-checks-done", lane_b::review_checks_done),
    ("review-checks-empty", lane_b::review_checks_empty),
    ("review-checks-menu", lane_b::review_checks_menu),
    // Option 2+ Async Pre-Land Advisor: Review receipt (findings + clean) and Thread receipt.
    ("review-advisor-findings", lane_b::review_advisor_findings),
    ("review-advisor-clean", lane_b::review_advisor_clean),
    ("thread-advisor-receipt", lane_b::thread_advisor_receipt),
    // Option A Advisor controls + scoped Model & Signal-Bar Effort popovers.
    ("composer-model-deck", lane_b::composer_model_deck),
    ("composer-effort-popover", lane_b::composer_effort_popover),
    ("composer-advisor-popover", lane_b::composer_advisor_popover),
    ("composer-usage-popover", lane_b::composer_usage_popover),
    ("thread-advisor-same-model", lane_b::thread_advisor_same_model),
    ("thread-advisor-running", lane_b::thread_advisor_running),
    // YOLO / Auto-pilot Option A UI: Coordinator deck popover, Tripped/ReadyToSign boundaries, and Thread strip popover.
    ("autopilot-popover", lane_b::autopilot_popover),
    ("autopilot-tripped", lane_b::autopilot_tripped),
    ("autopilot-thread", lane_b::autopilot_thread),
    // Crowded thread header + 40 pt strip (short project name + long title + all strip pills).
    ("thread-header-crowded", lane_b::thread_header_crowded),
    // Safeguards S4: thread strip chip (warning, success, popover) and report-card receipts.
    ("thread-safeguards-warn", lane_b::thread_safeguards_warn),
    ("thread-safeguards-done", lane_b::thread_safeguards_done),
    ("thread-safeguards-popover", lane_b::thread_safeguards_popover),
    ("thread-report-receipts", lane_b::thread_report_receipts),
    ("delete-check-undo", lane_b::delete_check_undo),
    ("check-suggestions", lane_b::check_suggestions),
    // Q5: the icon picker in Settings, the sidebar with project icons beside every row state,
    // and the test-notification button.
    ("settings-icon", lane_b::settings_icon),
    ("sidebar-icons", lane_b::sidebar_icons),
    ("sidebar-status", lane_b::sidebar_status),
    // Pinning and filtering the project list: a short list with one pin (no filter field), a
    // long list (filter field and Sort above it), and a filter nothing matches.
    ("sidebar-pinned", lane_b::sidebar_pinned),
    ("sidebar-many", lane_b::sidebar_many),
    ("sidebar-filter-empty", lane_b::sidebar_filter_empty),
    ("sidebar-slim", lane_b::sidebar_slim),
    ("sidebar-hidden", lane_b::sidebar_hidden),
    ("settings-notify", lane_b::settings_notify),
    // R1: two requests, one live card (the open thread's) and two mirror lines.
    ("permission-two", phase4::permission_two),
    // Option 1A + 2A: post-failure 'What was missing?' diagnostic + Lasting Principles shelf.
    ("thread-diagnostic", phase4::thread_diagnostic),
    ("settings-principles", phase4::settings_principles),
    ("overview-principles", phase4::overview_principles),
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
    // R4: each composer idle, and mid-turn (Stop beside Queue on the coordinator, Steer on the thread).
    ("composer-idle", phase4::composer_idle),
    ("composer-midturn", phase4::composer_midturn),
    ("composer-idle-thread", phase4::composer_idle_thread),
    ("composer-midturn-thread", phase4::composer_midturn_thread),
    // R4: the checkpoints tab with one Revert menu open.
    ("checkpoints-menu", phase4::checkpoints_menu),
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
    // T2.2: GenUI cards of builds that had them, stored on a coordinator reply and on a report,
    // shown as their plain-text fallback.
    ("stored-cards", stored_cards),
    // T2.5: agent prose with a status pill of each tone (error, warning, success, danger).
    ("status-pills", status_pills),
    // pi-emphasis style: pills of every group with icons and details, lead labels, scan marks.
    ("emphasis-reply", emphasis_reply),
    // T2.6: a save that did not go through, said beside its control, and a long conversation
    // scrolled up from its end with "Latest" over it.
    ("write-error-inline", write_error_inline),
    ("long-transcript-scrolled", long_transcript_scrolled),
    // T2.3: citations of agent prose. A selection shows only the floating Cite chip; the chip
    // opens the Cite popover. Layout A shows one composer at a time, so the popover scene is the
    // open thread with its citation, and the coordinator scene has two numbered citations.
    ("prose-cite-chip", prose_cite_chip),
    ("prose-cite-chip-coordinator", prose_cite_chip_coordinator),
    ("prose-annotations", prose_annotations),
    ("prose-annotations-coordinator", prose_annotations_coordinator),
    // Pasted images: tiles in the coordinator composer and in a sent message, tiles in a thread,
    // and the clean read-only image viewer.
    ("image-composer", image_scenes::image_composer),
    ("image-thread", image_scenes::image_thread),
    ("image-viewer", image_scenes::image_viewer),
    ("image-viewer-chat", image_scenes::image_viewer_chat),
    ("html-viewer-chat", image_scenes::html_viewer_chat),
    ("coord-artifacts", image_scenes::coord_artifacts),
    // #3: generative UI: a coordinator reply with an `openui` block (every component, computed
    // totals, buttons) and a malformed block that falls back to plain code.
    ("openui", openui),
    // A generated view's button marked `confirm:`: the dialog it opens before anything runs.
    ("openui-confirm", openui_confirm),
    ("openui-phase1-viz", openui_phase1_viz),
    ("openui-metrics-long", openui_metrics_long),
    ("openui-phase1-interactive", openui_phase1_interactive),
    ("openui-phase2-forms", openui_phase2_forms),
    ("openui-polish", openui_polish),
    ("mermaid", mermaid),
    // Loom Dev › Rebuild & Relaunch: a compile error in a toast with its excerpt (dev bundles
    // only; prod never draws the button or the toast).
    ("dev-build-failed", dev_build_failed),
    ("tour-guide", tour_guide),
    ("tour-review", tour_review),
    ("coordinator-btw", coordinator_btw),
    ("review-declared-writes", review_declared_writes),
];

fn dev_build_failed(s: &mut UiState) {
    let lines = [
        "   Compiling loom-app v0.1.0 (/Users/me/Developer/loom/crates/loom-app)",
        "error[E0425]: cannot find value `widht` in this scope",
        "   --> crates/loom-app/src/view/sidebar.rs:212:31",
        "    |",
        "212 |         let row = col().w(widht).gap(4.0);",
        "    |                           ^^^^^ help: a local variable with a similar name exists: `width`",
        "",
        "For more information about this error, try `rustc --explain E0425`.",
        "error: could not compile `loom-app` (lib) due to 1 previous error",
    ];
    let lines_vec: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    base(s);
    let info = crate::devbuild::DevInfo { repo: "/Users/me/Developer/loom".into(), target: None, path: None };
    s.dev = Some(crate::devbuild::Dev::new(info));
    crate::devbuild::build_failed_toast(s, &lines_vec);
}

fn tour_guide(s: &mut UiState) {
    base(s);
    let mut sim = loom_core::tour::TourSim::new(NOW);
    sim.step = 2;
    sim.coord_sent = true;
    s.tour = Some(sim);
    s.current = Some(loom_core::tour::TOUR_SLUG.into());
    s.inspector.set_open(true);
    crate::view::tour::sync_view(s);
    settle_field(s);
}

fn tour_review(s: &mut UiState) {
    tour_guide(s);
    if let Some(sim) = s.tour.as_mut() { sim.step = 4; }
    crate::view::tour::sync_view(s);
    s.open_thread = Some(loom_core::tour::THREAD_RATE_LIMIT.into());
    s.screen = Screen::Review;
    s.send(loom_core::hub::Command::LoadReview { slug: loom_core::tour::TOUR_SLUG.into(), tid: loom_core::tour::THREAD_RATE_LIMIT.into() });
}

pub const NOW: i64 = 1_796_000_000;

// Phase 3 lane B scenes live in their own file (keeps the two lanes' edits apart).
mod lane_b;

fn project() -> Project {
    Project {
        id: "p-demo".into(),
        slug: "checkout-redesign".into(),
        name: "Checkout redesign".into(),
        icon: String::new(),
        goal: "Ship the new checkout flow without regressing conversion.".into(),
        status: ProjectStatus::Active,
        created: NOW - 86_400,
        // A project from before Loom defaults: every setting is its own value (an override).
        coordinator: Some(AgentChoice { provider: "pi".into(), model: "google/gemini-4-argon".into(), effort: "low".into() }),
        threads: Some(AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "medium".into() }),
        advisor: Some(AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "high".into() }),
        advisor_review: Some(AdvisorReview::CrossModel),
        permission_mode: Some(PermissionMode::AcceptEdits),
        max_parallel_threads: Some(2),
        require_go_ahead: Some(false),
        auto_continue_on_limit: Some(true),
        memory_enabled: Some(true),
        notifications: Some(NotifyMode::Default),
        pull_requests: Some(false),
        pr_landing_mode: None,
        safeguard_nudge: Some(true),
        autopilot: None,
        autopilot_advisor_threshold: None,
        autopilot_max_loops: None,
        autopilot_fix_verification: None,
        autopilot_rebase_policy: None,
        repos: vec![Repo { name: "storefront".into(), path: "/Users/you/Developer/storefront".into(), base: "main".into(), use_worktree: true, setup_cmd: "npm ci".into(), teardown_cmd: String::new() }],
        env: [("TZ".to_owned(), "UTC".to_owned())].into_iter().collect(),
        next_thread: 7,
        fuse_day: 0,
        fuse_count: 0,
        always_allow_tools: Vec::new(),
        outside_grants: Vec::new(),
        permission_policy: Default::default(),
        pre_tool: None,
        worktree_root: None,
        freeze_new_threads: false,
        prompt_snapshots: false,
        land_in_order: false,
        is_tour: false,
        cross_project_policy: None,
        trusted_query_pairs: Vec::new(),
    }
}

fn thread(id: &str, title: &str, state: StateKind, reason: &str, report: &str, age: i64, ahead: u32) -> ThreadMeta {
    let slug = loom_core::model::slugify_words(title, 28);
    ThreadMeta {
        id: id.into(),
        title: title.into(),
        state: ThreadState::from_old(state, reason),
        provider: "pi".into(),
        native_session_id: "00000000-0000-4000-8000-000000000000".into(),
        model: "anthropic/claude-opus-5-5".into(),
        effort: "medium".into(),
        workspace: Workspace::Worktree { repo: "storefront".into(), branch: format!("loom/checkout-redesign/{id}-{slug}"), base: "main".into(), base_oid: Some("a1b2c3d".into()) },
        cwd: format!("/Users/you/Developer/Worktrees/loom/checkout-redesign/storefront/{id}-{slug}"),
        origin: ThreadOrigin::Coordinator,
        created: NOW - age - 600,
        updated: NOW - age,
        turns: 2,
        started: true,
        git: GitFacts { ahead, dirty: false, landed: false, head: None },
        last_report: report.into(),
        run_seq: 1,
        prepared: true,
        ..ThreadMeta::default()
    }
}

fn conv(n: u64, body: ConvBody) -> ConvEntry {
    ConvEntry { n, ts: NOW - 3600 + n as i64 * 60, body }
}

/// A message the user sent the coordinator.
fn you(n: u64, text: &str) -> ConvEntry {
    conv(n, ConvBody::User { text: text.into(), attachments: Vec::new() })
}

/// The coordinator's reply.
fn reply(n: u64, text: &str) -> ConvEntry {
    conv(n, ConvBody::Coordinator { text: text.into(), turn: 0, event: String::new(), ui: Vec::new() })
}

/// A note from Loom in the conversation.
fn note(n: u64, text: &str) -> ConvEntry {
    conv(n, ConvBody::System { text: text.into(), interrupted: None, memory_diff: None })
}

fn item(n: u64, body: Item) -> TranscriptItem {
    TranscriptItem { n, ts: NOW - 600 + n as i64 * 10, body }
}

/// A message to the thread's agent and how far it got.
fn user(n: u64, text: &str, status: Delivery) -> TranscriptItem {
    item(n, Item::User { text: text.into(), status, steer: None })
}

/// The agent's words.
fn said(n: u64, text: &str) -> TranscriptItem {
    item(n, Item::Assistant { text: text.into() })
}

fn report(n: u64, status: loom_core::report::ReportStatus, text: &str) -> TranscriptItem {
    item(n, Item::Report(TurnReport { text: text.into(), status, question: String::new(), options: Vec::new(), multi_select: false, recommended: None, picked: None, decision: None, safeguards: Vec::new(), detail: String::new(), ui: Vec::new() }))
}

/// The worktree of the demo's first thread (`thread("t-0001", "Fix flaky checkout total test", …)`).
/// Tool rows carry absolute paths, as the CLI reports them; the view shows them relative.
pub const T1_CWD: &str = "/Users/you/Developer/Worktrees/loom/checkout-redesign/storefront/t-0001-fix-flaky-checkout-total";

fn tool(n: u64, name: &str, detail: &str, status: ToolStatus) -> TranscriptItem {
    ran(n, name, detail, status, "")
}

/// A tool call with its output.
fn ran(n: u64, name: &str, detail: &str, status: ToolStatus, output: &str) -> TranscriptItem {
    item(n, Item::Tool(ToolCall { text: output.into(), tool: name.into(), id: format!("tu-{n}"), status, detail: detail.into(), step: String::new(), duration_ms: None, exit_code: None }))
}

/// The shared demo project: a conversation, six threads across every group, a library, memory.
fn base(s: &mut UiState) {
    s.harness.fixture = true;
    s.startup.probed = true;
    s.probes = vec![probe_pi_models()];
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
    populate_base_conv_and_threads(&mut v);
    populate_base_knowledge_and_usage(&mut v);
    v.routing = base_routing_inspector();
    populate_base_transcripts(&mut v);
    v.activity = vec![act("t-0002", "editing cart/ApplePayButton.tsx", 72, 4)];
    s.views.insert(slug, v);
    s.views.insert("billing-audit".into(), ProjectView::default());
    settle_field(s);
}

fn populate_base_conv_and_threads(v: &mut ProjectView) {
    let card1 = conv(3, ConvBody::ThreadCard { text: "Fix flaky checkout total test".into(), thread: "t-0001".into(), asked: "The checkout total test fails about one run in five. Find out why and fix it; run it 50 times before you report.".into() });
    let card2 = conv(4, ConvBody::ThreadCard { text: "Add Apple Pay button to cart".into(), thread: "t-0002".into(), asked: "Add the Apple Pay button to the cart page, following library/files/cart-spec.md.".into() });
    v.conv = vec![
        you(1, "The checkout total test fails about one run in five, and we still need the Apple Pay button in the cart. Can you get both going?"),
        reply(2, "I've split this into two threads:\n\n- **Fix flaky checkout total test** is looking at the rounding path in `cart/total.ts`.\n- **Add Apple Pay button to cart** is starting from the design in `library/files/cart-spec.md`.\n\nI'll tell you when either needs you."),
        card1,
        card2,
        you(5, "What did we decide about the release date?"),
        reply(6, "Friday. It moved from Wednesday so the payments review can finish first (saved in project memory under *Release moved to Friday*)."),
        note(7, "Saved to memory: Checkout tests need TZ=UTC"),
    ];
    v.threads = vec![
        thread("t-0001", "Fix flaky checkout total test", StateKind::ReadyForReview, "", "Pinned the test clock and fixed a half-cent rounding bug in cart/total.ts. 3 files changed, tests pass 50/50 runs.", 240, 2),
        thread("t-0002", "Add Apple Pay button to cart", StateKind::Working, "", "", 20, 0),
        thread("t-0003", "Audit payment error copy", StateKind::WaitingOnYou, "Which locale list should I use: the 12 launch locales or all 31?", "Collected every payment error string; need to know which locales to check.", 900, 0),
        thread("t-0004", "Migrate cart to new price API", StateKind::Queued, "Waiting for a free worker slot", "", 30, 0),
        thread("t-0005", "Summarize last quarter's checkout incidents", StateKind::Idle, "", "Wrote incidents-q3.md to the library: 4 incidents, 2 caused by currency rounding.", 7_200, 0),
        thread("t-0006", "Bump stripe-js to 9.2", StateKind::Resolved, "Merged", "Bumped stripe-js and updated the two call sites that used the removed confirm overload.", 90_000, 1),
    ];
    v.threads[4].workspace = Workspace::Research;
}

fn populate_base_knowledge_and_usage(v: &mut ProjectView) {
    v.library = vec![
        LibItem { id: "f-1".into(), path: "files/cart-spec.md".into(), origin: "user".into(), thread: None, size: 18_432, sha256: "0".repeat(64), added: NOW - 80_000, versions: Vec::new() },
        LibItem { id: "f-2".into(), path: "files/research/conversion-2026.csv".into(), origin: "user".into(), thread: None, size: 482_113, sha256: "1".repeat(64), added: NOW - 79_000, versions: Vec::new() },
        LibItem { id: "f-3".into(), path: "artifacts/t-0005/incidents-q3.md".into(), origin: "thread".into(), thread: Some("t-0005".into()), size: 6_204, sha256: "2".repeat(64), added: NOW - 7_000, versions: Vec::new() },
        LibItem { id: "f-4".into(), path: "artifacts/t-0003/error-strings.json".into(), origin: "thread".into(), thread: Some("t-0003".into()), size: 22_870, sha256: "3".repeat(64), added: NOW - 900, versions: Vec::new() },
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
        UsageRow { ts: NOW - 3000, scope: "coordinator".into(), thread: None, provider: "pi".into(), model: "google/gemini-4-argon".into(), input: 4_210, output: 380, cache_read: 21_400, cache_write: 3_100, cost_usd: Some(0.0412), effort: Some("low".into()), duration_ms: Some(1_420), routed_by: Some(loom_core::model::RoutedBy::Default), context_tokens: Some(29_090), context_window: Some(1_000_000), phase: None },
        UsageRow { ts: NOW - 2000, scope: "thread".into(), thread: Some("t-0001".into()), provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), input: 18_300, output: 6_120, cache_read: 412_000, cache_write: 38_000, cost_usd: Some(0.8731), effort: Some("high".into()), duration_ms: Some(42_500), routed_by: Some(loom_core::model::RoutedBy::Coordinator), context_tokens: Some(84_000), context_window: Some(200_000), phase: Some(loom_core::model::TurnPhase::Worker) },
        UsageRow { ts: NOW - 1000, scope: "thread".into(), thread: Some("t-0003".into()), provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), input: 9_800, output: 2_240, cache_read: 133_000, cache_write: 12_500, cost_usd: Some(0.3122), effort: Some("medium".into()), duration_ms: Some(18_200), routed_by: Some(loom_core::model::RoutedBy::Default), context_tokens: Some(52_000), context_window: Some(200_000), phase: Some(loom_core::model::TurnPhase::Worker) },
    ];
}

fn base_routing_inspector() -> loom_core::routing::RoutingInspectorView {
    use loom_core::routing::{Archetype, ArchetypeSummary, ModelSummary, PartitionStatus, RoutingInspectorView};
    RoutingInspectorView {
        paused: false,
        calibration_brief: "<routing_calibration model=\"gemini-4-argon\">\n- multi-file-core: medium under-routed (+1.8, 6/9 rework); prefer high.\n- ui-frontend: medium clean (10/10).\n</routing_calibration>".into(),
        models: vec![
            ModelSummary {
                provider: "pi".into(),
                model: "gemini-4-argon".into(),
                status: PartitionStatus::Calibrated,
                total_samples: 19,
                active: true,
                archetypes: vec![
                    ArchetypeSummary { archetype: Archetype::MultiFileCore, samples: 9, ewma_score: 1.8, clean_count: 3, rework_count: 6, dominant_effort: Some("medium".into()), avg_cost_usd: Some(0.42), recent_clean_switches: 0 },
                    ArchetypeSummary { archetype: Archetype::UiFrontend, samples: 10, ewma_score: 0.1, clean_count: 10, rework_count: 0, dominant_effort: Some("medium".into()), avg_cost_usd: Some(0.24), recent_clean_switches: 0 },
                ],
            },
            ModelSummary {
                provider: "claude".into(),
                model: "claude-sonnet-5-6".into(),
                status: PartitionStatus::WarmingUp,
                total_samples: 4,
                active: false,
                archetypes: vec![ArchetypeSummary { archetype: Archetype::Research, samples: 4, ewma_score: 0.0, clean_count: 4, rework_count: 0, dominant_effort: Some("medium".into()), avg_cost_usd: Some(0.18), recent_clean_switches: 4 }],
            },
        ],
        rules: "# Project routing rules\n\n- Keep mechanical git threads at low effort.\n".into(),
        rules_history: 1,
    }
}

fn populate_base_transcripts(v: &mut ProjectView) {
    v.transcripts.insert(
        "t-0001".into(),
        vec![
            user(1, "The checkout total test (`cart/total.test.ts`) fails about one run in five. Find the cause and fix it. Keep the fix small and add a regression test.", Delivery::Sent),
            said(2, "I'll reproduce the failure first, then look at how the total is rounded."),
            tool(3, "Bash", "pnpm vitest run cart/total.test.ts --repeat 20", ToolStatus::Ok),
            tool(4, "Read", &format!("{T1_CWD}/src/cart/total.ts"), ToolStatus::Ok),
            said(5, "The failure only happens when the run crosses midnight UTC: the test builds a cart with `new Date()` and the tax table is keyed by day. There is also a real bug: half-cent amounts round down in `applyTax`."),
            tool(6, "Edit", &format!("{T1_CWD}/src/cart/total.ts"), ToolStatus::Ok),
            tool(7, "Bash", "pnpm vitest run cart --repeat 50", ToolStatus::Ok),
            report(8, loom_core::report::ReportStatus::Done, "Pinned the test clock and fixed a half-cent rounding bug in `cart/total.ts`. 3 files changed.\n\nVerified: pnpm vitest run cart --repeat 50 → 50 passed"),
        ],
    );
    v.transcripts.insert(
        "t-0003".into(),
        vec![
            user(1, "Audit the payment error copy for tone and accuracy.", Delivery::Sent),
            tool(2, "Grep", "payment.*error", ToolStatus::Ok),
            report(3, loom_core::report::ReportStatus::NeedsInput, "Collected every payment error string.\n\n**Question:** Which locale list should I use: the 12 launch locales or all 31?"),
        ],
    );
}

fn act(tid: &str, action: &str, running: i64, on_action: i64) -> loom_core::activity::ThreadActivity {
    loom_core::activity::ThreadActivity { tid: tid.into(), action: action.into(), action_since: NOW - on_action, turn_started: NOW - running, last_event: NOW - 1, queued: 0, steps: None, wait: None, perm_review: None }
}

/// A fixture has no frames to ease through: put the dither field at rest in its state's mode.
fn settle_field(s: &mut UiState) {
    s.field = crate::dither::Field::at(crate::strip::model(s).mode);
}

fn scene_view(s: &mut UiState) -> &mut ProjectView {
    let slug = s.current.clone().unwrap_or_else(|| "checkout-redesign".to_owned());
    s.views.entry(slug).or_default()
}
fn set_text(slot: Option<&mut String>, text: impl Into<String>) { if let Some(t) = slot { *t = text.into(); } }

/// The demo project with every thread at rest: the strip's starting point for its own scenes.
fn strip_base(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    for t in &mut v.threads {
        if !matches!(t.state, ThreadState::Resolved { .. } | ThreadState::ReadyForReview { .. }) {
            t.state = StateKind::Idle.into();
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
    let v = scene_view(s);
    v.conv.push(you(8, "Can you also check why the cart badge count lags behind?"));
    v.busy = true;
    settle_field(s);
}

fn strip_tool(s: &mut UiState) {
    strip_base(s);
    let v = scene_view(s);
    v.threads[1].state = ThreadState::Working;
    v.threads[3].state = ThreadState::from_old(StateKind::Queued, "Waiting for a free worker slot");
    v.activity = vec![act("t-0002", "running pnpm vitest run cart", 134, 21)];
    settle_field(s);
}

fn strip_waiting(s: &mut UiState) {
    permission(s);
    s.open_thread = None;
    let v = scene_view(s);
    v.activity.clear();
    settle_field(s);
}

fn strip_parked(s: &mut UiState) {
    strip_base(s);
    let v = scene_view(s);
    v.threads[1].state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: NOW - 4_500, resets_at: Some(NOW + 2_700), auto: true }));
    v.transcripts.insert(
        "t-0002".into(),
        vec![
            user(1, "Implement the Apple Pay button described in library/files/cart-spec.md behind the applePay flag.", Delivery::Sent),
            tool(2, "Edit", "/src/cart/ApplePayButton.tsx", ToolStatus::Ok),
            item(3, Item::System { text: String::from("Usage limit reached. It resets Nov 29 at 3:40 PM. This thread is parked; Loom will resume it shortly after the reset, and nothing will be re-sent."), mark: None })
        ],
    );
    settle_field(s);
}

fn thread_parked(s: &mut UiState) {
    strip_parked(s);
    s.open_thread = Some("t-0002".into());
}

// ---- Q1 handoff scenes -----------------------------------------------------------------------

fn probe_pi() -> Probe {
    Probe { provider: "pi".into(), path: Some("/Users/you/.local/node/bin/pi".into()), source: "path".into(), version: Some("1.7.0".into()), signed_in: Some(true), problems: vec![], models: vec![], model_thinking: Default::default() }
}

/// pi with three models and their exact thinking levels, as its probe reports them.
fn probe_pi_models() -> Probe {
    let lv = |l: &[&str]| l.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
    let models = vec!["anthropic/claude-opus-5-5".to_owned(), "anthropic/claude-haiku-5-5".to_owned(), "google/gemini-4-argon".to_owned()];
    let thinking = [
        ("anthropic/claude-opus-5-5", lv(&["minimal", "low", "medium", "high", "xhigh", "max"])),
        ("anthropic/claude-haiku-5-5", lv(&["off", "minimal", "low", "medium", "high", "xhigh", "max"])),
        ("google/gemini-4-argon", lv(&["low", "medium", "high", "xhigh"])),
    ];
    Probe { version: Some("1.7.0".into()), models, model_thinking: thinking.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(), ..probe_pi() }
}

/// A pi thread parked on its usage limit, with "Switch model" open: other models carry on the
/// interrupted turn in the same session.
fn pi_model_switch_parked(s: &mut UiState) {
    strip_parked(s);
    let v = scene_view(s);
    let t = &mut v.threads[1];
    t.effort = "medium".into();
    t.state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: NOW - 600, resets_at: None, auto: true }));
    s.open_thread = Some("t-0002".into());
    s.open_menu = Some("thread-switch-model:t-0002".into());
}

/// A working pi thread with a model chosen for after this turn, the model it ran on before, and
/// the note pi left when it lowered the effort for the new model.
fn pi_model_pending(s: &mut UiState) {
    pi_model_pending_state(s);
}

/// The trimmed thread overflow `⋯` menu: workflow & workspace actions only (no redundant model
/// or effort lists).
fn pi_model_menu(s: &mut UiState) {
    pi_model_pending_state(s);
    let tid = s.open_thread.clone().unwrap_or_default();
    s.open_menu = Some(format!("thread-menu:{tid}"));
}

/// pi with every model it lists: twelve Claude and nine Gemini.
fn probe_pi_many() -> Probe {
    let claude = ["haiku-4-5", "opus-4-1", "sonnet-4-6", "sonnet-5", "sonnet-5-5", "haiku-5-5", "opus-4-5", "opus-4-6", "opus-4-7", "opus-4-8", "opus-5", "opus-5-5"];
    let gemini = ["2-5-pro", "2-5-flash-lite", "2-5-flash", "3-1-pro-preview", "4-argon", "4-carbon", "4-hydrogen", "4-neon", "3-1-flash-lite"];
    let mut p = probe_pi_models();
    p.models = claude.iter().map(|m| format!("anthropic/claude-{m}")).chain(gemini.iter().map(|m| format!("google/gemini-{m}"))).collect();
    p
}

/// The models a person who works on Opus and Neon hides: the older Claude and Gemini models.
fn hide_older_models(a: &mut loom_core::hub::AppSettings) {
    let hide = ["claude-haiku-4-5", "claude-opus-4-1", "claude-sonnet-4-6", "claude-sonnet-5", "claude-opus-4-5", "claude-opus-4-6", "claude-opus-4-7", "claude-opus-4-8", "gemini-2.5-pro", "gemini-2.5-flash-lite", "gemini-2.5-flash", "gemini-3.1-flash-lite"];
    a.cfg.hidden_models = hide.iter().map(|m| if m.starts_with("claude") { format!("anthropic/{m}") } else { format!("google/{m}") }).collect();
}

/// The composer model picker with the older models hidden. The thread runs on Opus 4.8, which is
/// hidden, so it stays in its place, selected, with Manage models… in the footer.
fn pi_model_menu_curated(s: &mut UiState) {
    base(s);
    s.probes = vec![probe_pi_many()];
    let mut a = app_settings();
    hide_older_models(&mut a);
    s.app_settings = Some(a);
    let v = scene_view(s);
    let t = &mut v.threads[0];
    t.model = "anthropic/claude-opus-4-8".into();
    t.effort = "medium".into();
    t.pending_model = None;
    let tid = t.id.clone();
    s.open_thread = Some(tid);
    s.open_menu = Some(crate::view::model_deck::THREAD_MODEL_MENU.into());
}

/// Working thread with a mid-turn model/effort switch queued and the composer model popover open,
/// offering Cancel, Apply after turn, and Force stop & resume in both the popover and banner.
fn thread_midturn_model_switch(s: &mut UiState) {
    pi_model_pending_state(s);
    s.probes = vec![probe_pi_models()];
    s.open_menu = Some(crate::view::model_deck::THREAD_MODEL_MENU.into());
}

/// Busy Coordinator after changing Coordinator model/effort mid-turn, offering Revert / Cancel,
/// Apply after turn, and Force stop & re-run in both the popover and banner.
fn coord_midturn_model_switch(s: &mut UiState) {
    base(s);
    s.probes = vec![probe_pi_models()];
    s.projects[0].coordinator = Some(AgentChoice {
        provider: "pi".into(),
        model: "anthropic/claude-opus-5-5".into(),
        effort: "high".into(),
    });
    let v = scene_view(s);
    v.busy = true;
    v.coord_running = Some(AgentChoice {
        provider: "pi".into(),
        model: "google/gemini-4-argon".into(),
        effort: "low".into(),
    });
    v.stream = "Reviewing the open release checks…".into();
    s.open_menu = Some(crate::view::model_deck::COORD_MODEL_MENU.into());
    settle_field(s);
}

fn pi_model_pending_state(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    let t = &mut v.threads[0];
    t.state = ThreadState::Working;
    t.model = "google/gemini-4-argon".into();
    t.effort = "low".into();
    t.model_trail = vec!["anthropic/claude-haiku-5-5".into()];
    t.thinking_levels = ["low", "medium", "high", "xhigh"].map(String::from).to_vec();
    t.model_notice = Some("Effort set to low: Gemini 4 Argon has no minimal.".into());
    t.pending_model = Some(loom_core::model::PendingModel { model: "anthropic/claude-opus-5-5".into(), effort: "medium".into() });
    let tid = t.id.clone();
    s.open_thread = Some(tid);
}

/// Fix flaky checkout total test (t-0001), two turns so far.
fn handoff_turns() -> Vec<TranscriptItem> {
    vec![
        user(1, "The checkout total test fails about one run in five. Find out why and fix it.", Delivery::Sent),
        tool(2, "Bash", "pnpm vitest run src/cart --repeat 20", ToolStatus::Ok),
        said(3, "It fails when the run crosses midnight UTC: `cartTotal` reads the date for the tax table. Pinning the clock and fixing a half-cent rounding bug."),
        report(4, loom_core::report::ReportStatus::Done, "Pinned the test clock and fixed a half-cent rounding bug in cart/total.ts. 3 files changed, tests pass 50/50 runs."),
        user(5, "Good. Keep the rounding change behind the roundingV2 flag for now.", Delivery::Sent),
        tool(6, "Edit", &format!("{T1_CWD}/src/cart/total.ts"), ToolStatus::Ok),
        report(7, loom_core::report::ReportStatus::Done, "The rounding change is behind roundingV2 (default off). Tests pass with the flag on and off."),
    ]
}

/// A pi thread that started fresh: a new pi session in the same thread and worktree, briefed with
/// the handoff packet, which is open.
fn handoff_packet(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    let items = handoff_turns();
    let summary = loom_core::handoff::Summary {
        goal: "Make the checkout total test pass reliably.".into(),
        decisions: vec!["Pin the test clock: the failure comes from runs that cross midnight UTC.".into(), "Keep the rounding change behind the roundingV2 flag, default off (the user asked).".into()],
        state: "Fixed and committed on loom/checkout-redesign/t-0001-fix-flaky-checkout-total-test: the pinned clock, the rounding fix behind roundingV2, and a regression test. Tests pass 50/50 with the flag on and off.".into(),
        open_questions: vec!["When should roundingV2 be turned on by default?".into()],
    };
    let packet = loom_core::handoff::packet(&loom_core::handoff::PacketParts { from: "pi", to: "pi", title: "Fix flaky checkout total test", instructions: "Run `pnpm test` before every report. Never push.", summary: &summary, generated: true, items: &items });
    let mut tr = items;
    tr.push(item(8, Item::Handoff { text: String::from(&packet), from: "pi".into(), to: "pi".into(), status: HandoffStatus::Done, detail: "Summary written by pi (claude-haiku-5-5), in one call with no tools.".into() }));
    tr.push(user(9, "Add a changelog entry for the fix.", Delivery::Sent));
    let v = scene_view(s);
    let t = &mut v.threads[0];
    t.segments = vec![
        Segment { provider: "pi".into(), native_session_id: "00000000-0000-4000-8000-000000000000".into(), since: NOW - 840, since_turn: 0, since_n: 0 },
        Segment { provider: "pi".into(), native_session_id: "11111111-0000-4000-8000-000000000000".into(), since: NOW - 120, since_turn: 2, since_n: 8 },
    ];
    t.native_session_id = "11111111-0000-4000-8000-000000000000".into();
    t.state = ThreadState::Working;
    v.transcripts.insert("t-0001".into(), tr);
    v.activity.retain(|a| a.tid != "t-0001");
    s.packets_open.insert("t-0001:8".into());
    s.notes.push(StripNote { slug: "checkout-redesign".into(), tid: "t-0001".into(), text: "started fresh on pi".into(), tone: crate::strip::Tone::Normal, finished: false, whole: true, at: 0.0, until: 1.0e9 });
    settle_field(s);
}

fn handoff_preparing(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    let mut tr = handoff_turns();
    tr.push(item(8, Item::Handoff { text: "".into(), from: "pi".into(), to: "pi".into(), status: HandoffStatus::Preparing, detail: String::new() }));
    let v = scene_view(s);
    v.transcripts.insert("t-0001".into(), tr);
    s.notes.push(StripNote { slug: "checkout-redesign".into(), tid: "t-0001".into(), text: "preparing the handoff to pi".into(), tone: crate::strip::Tone::Normal, finished: false, whole: false, at: 0.0, until: 1.0e9 });
    settle_field(s);
}

/// A thread that ran on claude before Loom ran only pi: stopped and read-only. Its banner says
/// why, Continue as new thread carries it on in a fresh pi thread, and the composer is disabled with the reason.
fn thread_legacy(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    let t = &mut v.threads[0];
    t.provider = "claude".into();
    t.model = "opus".into();
    t.state = StateKind::Stopped.into();
    v.transcripts.insert("t-0001".into(), handoff_turns());
    settle_field(s);
}

/// Stalled threads in the queue: one retrying the API (Stop turn) and one overdue planned wait
/// (Open thread), with the stalled thread also open in the centre showing its inline stall banner.
fn stall_card(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    v.stalls.insert(
        "t-0002".into(),
        loom_core::stall::Stall {
            tid: "t-0002".into(),
            kind: loom_core::stall::StallKind::RetryingApi { status: Some(529), provider: "pi".into() },
            since: NOW - 25 * 60,
        },
    );
    v.threads.push(thread("t-0007", "Run nightly evals", StateKind::Working, "", "", 40 * 60, 0));
    v.stalls.insert(
        "t-0007".into(),
        loom_core::stall::Stall {
            tid: "t-0007".into(),
            kind: loom_core::stall::StallKind::PlannedWaitOverran { job: "the eval run".into(), until: NOW - 8 * 60 },
            since: NOW - 8 * 60,
        },
    );
    s.open_thread = Some("t-0002".into());
}

/// A thread stopped by a transient 529 overloaded error with an automatic retry scheduled in 60 s:
/// sits quietly in In progress in the queue and explains when Loom retries in the thread header.
fn transient_retry(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    let retry_at = NOW + 60;
    let reason = loom_core::transient::scheduled_text(loom_core::transient::Kind::Overloaded, "pi", retry_at);
    let mut t = thread("t-0002", "Add Apple Pay button to cart", StateKind::Failed, "", "", 30, 1);
    t.state = ThreadState::Failed { why: reason, retry: Some(Retry { at: retry_at, cause: loom_core::transient::Kind::Overloaded.cause_for("pi"), stopped_at: NOW }) };
    v.threads[1] = t;
    v.transcripts.insert("t-0002".into(), vec![
        user(1, "Add the Apple Pay button to the cart page, following library/files/cart-spec.md.", Delivery::Sent),
        said(2, "I'll inspect `src/cart/CartPage.tsx` and wire the Apple Pay session check."),
        TranscriptItem { n: 3, ts: NOW, body: Item::System { text: loom_core::transient::transcript_waiting_text(retry_at), mark: Some(SystemMark::RetryScheduled) } },
    ]);
    s.open_thread = Some("t-0002".into());
}

fn thread_model_paused(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    let paused_until = NOW + 600;
    let reason = loom_core::transient::model_paused_reason(paused_until);
    let mut t = thread("t-0002", "Add Apple Pay button to cart", StateKind::Queued, "", "", 30, 1);
    t.state = ThreadState::Queued { why: reason };
    v.threads[1] = t;
    v.transcripts.insert("t-0002".into(), vec![
        user(1, "Add the Apple Pay button to the cart page, following library/files/cart-spec.md.", Delivery::Pending),
        item(2, Item::System { text: "pi was busy. Loom will not try again.".into(), mark: None }),
    ]);
    s.open_thread = Some("t-0002".into());
}

fn settings_memory_review(s: &mut UiState) {
    settings(s, SettingsTab::General);
    let v = scene_view(s);
    v.memory_files = vec![
        ("decisions.md".into(), "# Decisions\n\n## Checkout rounding policy\n<!-- loom: kind=decision; hook=round totals to nearest cent; paths=src/legacy/cart.ts; source=t-0001; source_turn=3; confidence=high -->\n\nRound line totals before tax.\n".into()),
        ("pitfalls.md".into(), "# Pitfalls\n\n## Apple Pay merchant session\n<!-- loom: kind=pitfall; hook=validate merchant domain; paths=src/payments/old_apple_pay.ts; source=t-0002; source_turn=2; confidence=medium -->\n\nValidate the merchant domain on staging.\n".into()),
        ("preferences.md".into(), "# Preferences\n\n## Keep copy concise\n<!-- loom: kind=preference; hook=use short sentences -->\n\nUse short sentences.\n".into()),
    ];
    v.memory_lint = vec![
        loom_core::memory::MemoryLintFinding {
            kind: loom_core::memory::MemoryLintKind::DeadPath,
            file: "decisions.md".into(),
            title: "Checkout rounding policy".into(),
            detail: "dead path glob `src/legacy/cart.ts` matches 0 files".into(),
        },
        loom_core::memory::MemoryLintFinding {
            kind: loom_core::memory::MemoryLintKind::DeadPath,
            file: "pitfalls.md".into(),
            title: "Apple Pay merchant session".into(),
            detail: "dead path glob `src/payments/old_apple_pay.ts` matches 0 files".into(),
        },
    ];
}
/// thread Details popover open with "Quiet reports" turned on.
fn thread_quiet(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    v.threads[1].quiet = true;
    s.open_thread = Some("t-0002".into());
    s.open_menu = Some(crate::view::thread::details_menu_key("t-0002"));
}

/// A pi thread whose `bash` call waits on the tool gate: the permission card, `Waiting on you`,
/// and no running tool row (the gate holds the tool until the user answers).
fn pi_permission_waiting(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    let cmd = "pnpm add -D @types/applepayjs";
    let t = thread("t-0002", "Add Apple Pay button to cart", StateKind::WaitingOnYou, "Needs permission: Bash", "", 60, 1);
    v.threads[1] = t;
    v.transcripts.insert("t-0002".into(), vec![
        user(1, "Add the Apple Pay button to the cart page, following library/files/cart-spec.md.", Delivery::Sent),
        said(2, "I'll add the Apple Pay JS types first."),
        item(3, Item::Permission(PermissionAsk { text: "".into(), tool: "bash".into(), id: "pi-gate-1".into(), status: ReqStatus::Open, detail: cmd.into(), scope: Some(loom_core::scope::ScopeReach::Inside), review: None })),
    ]);
    v.activity.clear();
    s.open_thread = Some("t-0002".into());
    settle_field(s);
}

fn thread_checkpoints(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    s.checkpoints = Some("t-0001".into());
    let cp = |id: u64, turn: u32, kind: loom_core::checkpoint::CheckpointKind, summary: &str, files: u32, age: i64| loom_core::checkpoint::Checkpoint {
        id,
        ts: NOW - age,
        turn,
        kind,
        summary: summary.into(),
        files_changed: files,
        transcript_n: id * 3,
        oid: Some(format!("{id:040x}")),
        refname: Some(format!("refs/loom/checkpoints/checkout-redesign/t-0001/{turn:04}")),
        native_session_id: "00000000-0000-4000-8000-000000000000".into(),
        session_turns: turn,
        started: turn > 0,
        cost_checkpoint_usd: 0.0,
        state: StateKind::ReadyForReview.into(),
        provider: String::new(),
    };
    let v = scene_view(s);
    v.checkpoints.insert(
        "t-0001".into(),
        CheckpointList {
            items: vec![
                cp(1, 0, loom_core::checkpoint::CheckpointKind::Start, "Start of the thread", 0, 2_400),
                cp(2, 1, loom_core::checkpoint::CheckpointKind::Turn, "Reproduced the flaky run and pinned the test clock.", 2, 1_500),
                cp(3, 2, loom_core::checkpoint::CheckpointKind::Turn, "Pinned the test clock and fixed a half-cent rounding bug in cart/total.ts. 3 files changed, tests pass 50/50 runs.", 3, 240),
                cp(4, 2, loom_core::checkpoint::CheckpointKind::BeforeRevert, "Before reverting files to turn 1", 0, 60),
                cp(5, 3, loom_core::checkpoint::CheckpointKind::Turn, "Added a regression test that runs the total across midnight in UTC.", 1, 30),
            ],
            files_note: None,
            turn_changes: vec![
                loom_core::checkpoint::TurnChangeRecord {
                    turn: 1,
                    ts: NOW - 1_500,
                    declared_writes: vec!["src/cart/total.test.ts".into()],
                    omitted: 0,
                },
                loom_core::checkpoint::TurnChangeRecord {
                    turn: 2,
                    ts: NOW - 240,
                    declared_writes: vec!["src/cart/total.ts".into(), "src/cart/total.test.ts".into(), "src/cart/currency.ts".into()],
                    omitted: 0,
                },
                loom_core::checkpoint::TurnChangeRecord {
                    turn: 3,
                    ts: NOW - 30,
                    declared_writes: vec!["src/cart/total.test.ts".into()],
                    omitted: 0,
                },
            ],
        },
    );
    let changed = vec!["src/cart/total.ts".to_owned(), "notes.txt".to_owned()];
    v.revert_blocked = Some(RevertBlock { tid: "t-0001".into(), text: loom_core::checkpoint::conflict_text(&changed), changed });
    settle_field(s);
}

fn composer_queue(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    v.busy = true;
    v.conv.push(you(8, "Can you also check why the cart badge count lags behind?"));
    v.held = vec![
        HeldMessage { id: 1, text: "And tell me which of the two threads is closer to done.".into(), ts: NOW - 20, attachments: vec![] },
        HeldMessage { id: 2, text: "Remind me to bump the changelog before the release.".into(), ts: NOW - 5, attachments: vec![] },
    ];
    v.activity = vec![loom_core::activity::ThreadActivity { queued: 2, ..act("t-0002", "editing cart/ApplePayButton.tsx", 72, 4) }];
    v.transcripts.insert(
        "t-0002".into(),
        vec![
            user(1, "Implement the Apple Pay button described in library/files/cart-spec.md behind the applePay flag.", Delivery::Sent),
            said(2, "Adding the button component and wiring it into the cart footer."),
            tool(3, "Edit", "/src/cart/ApplePayButton.tsx", ToolStatus::Running),
            item(4, Item::User { text: "Use the existing PayButton styles, not new ones.".into(), status: Delivery::Sent, steer: Some(Steer::Steered) }),
            user(5, "When that is done, add a Storybook story for it.", Delivery::Queued),
            user(6, "Then run the cart tests.", Delivery::Queued),
        ],
    );
    settle_field(s);
}

/// The same queued messages with the thread open in the centre: its composer, not the coordinator's.
fn composer_queue_thread(s: &mut UiState) {
    composer_queue(s);
    s.open_thread = Some("t-0002".into());
}

fn strip_finished(s: &mut UiState) {
    strip_base(s);
    s.notes.push(StripNote { slug: "checkout-redesign".into(), tid: "t-0001".into(), text: "finished: ready for review".into(), tone: crate::strip::Tone::Good, finished: true, whole: false, at: 0.0, until: 1.0e9 });
    settle_field(s);
}

fn empty(s: &mut UiState) {
    s.harness.fixture = true;
    s.startup.probed = true;
    s.probes = vec![probe_pi_models()];
    s.loomctl_status = Some(crate::cli_install::LoomctlStatus::Installed {
        link: "/opt/homebrew/bin/loomctl".into(),
        target: "/Applications/Loom.app/Contents/MacOS/loomctl".into(),
    });
}

fn empty_probing(s: &mut UiState) {
    s.harness.fixture = true;
    s.startup.probed = false;
    s.probes.clear();
}

fn empty_pi_missing(s: &mut UiState) {
    s.harness.fixture = true;
    s.startup.probed = true;
    s.probes = vec![Probe { provider: "pi".into(), problems: vec!["not installed".into()], ..Default::default() }];
}

fn empty_pi_auth(s: &mut UiState) {
    s.harness.fixture = true;
    s.startup.probed = true;
    s.probes = vec![Probe {
        provider: "pi".into(),
        path: Some("/opt/homebrew/bin/pi".into()),
        source: "path".into(),
        version: Some("1.8.0".into()),
        signed_in: Some(false),
        problems: vec!["the anthropic provider has no available models (run `pi` to sign in or configure a provider)".into()],
        ..Default::default()
    }];
}

fn empty_pi_broken(s: &mut UiState) {
    s.harness.fixture = true;
    s.startup.probed = true;
    s.probes = vec![Probe {
        provider: "pi".into(),
        path: Some("/usr/local/bin/pi".into()),
        source: "path".into(),
        problems: vec!["exited with code 127 (missing shared library)".into()],
        ..Default::default()
    }];
}

fn empty_offline(s: &mut UiState) {
    s.harness.fixture = true;
    s.startup.probed = true;
    s.probes = vec![Probe {
        provider: "pi".into(),
        problems: vec!["offline: cannot reach Homebrew or the provider".into()],
        ..Default::default()
    }];
}

fn empty_perm_denied(s: &mut UiState) {
    s.harness.fixture = true;
    s.startup.probed = true;
    s.probes = vec![Probe {
        provider: "pi".into(),
        problems: vec!["macOS permission denied (Operation not permitted)".into()],
        ..Default::default()
    }];
}

fn empty_loomctl_conflict(s: &mut UiState) {
    s.harness.fixture = true;
    s.startup.probed = true;
    s.probes = vec![probe_pi_models()];
    s.loomctl_status = Some(crate::cli_install::LoomctlStatus::Conflict {
        existing: "/opt/homebrew/bin/loomctl".into(),
        points_to: Some("/Applications/OtherLoom/Loom.app/Contents/MacOS/loomctl".into()),
    });
}

/// A project just made, before its first message: the name, the goal, how Loom works, and ways
/// to start that fill the composer.
fn welcome_fresh(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    s.rail.auto_hidden = true;
    let v = scene_view(s);
    v.conv.clear();
    v.threads.clear();
    v.activity.clear();
    v.busy = false;
    v.stream.clear();
}

/// An empty conversation in a project whose threads already run: where they stand, in words.
fn welcome_threads(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    v.conv.clear();
    v.busy = false;
    v.stream.clear();
    // With the queue hidden, the home says where the threads stand (beside the queue it would
    // repeat it).
    s.inspector.set_open(false);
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

/// Three toasts over the conversation: a short one, one long enough to wrap beside its close
/// button, and one with a path that has no spaces to break at.
fn toast(s: &mut UiState) {
    conversation(s);
    s.toast("Saved to the library.");
    s.toast("Nothing was reverted. That checkpoint no longer exists, so the files stay as they are.");
    s.toast("Schedules now run while Loom is closed. Agent: ~/Library/LaunchAgents/dev.loom.scheduler.0123abcd.plist");
}

/// Five coordinator replies to thread reports in a row, two of them pointing at question cards
/// that were answered since. Only the last reply is still open.
fn conv_reports(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let report = |n: u64, text: &str| conv(n, ConvBody::Coordinator { text: text.into(), turn: 0, event: "thread_reports".into(), ui: Vec::new() });
    let answered = |n: u64, tid: &str, asked: &str, pick: &str| conv(n, ConvBody::DecisionReceipt { text: pick.into(), thread: tid.into(), asked: asked.into() });
    let v = scene_view(s);
    v.conv = vec![
        you(1, "Fix the flaky checkout total test and audit the payment error copy."),
        report(2, "**Fix flaky checkout total test** (`t-0001`) [[Needs you]] found two causes and recommends **Pin the clock**.\n\n**What I need from you** [[Needs you]]\n\n- Pick an option on the **Fix flaky checkout total test** (`t-0001`) card."),
        answered(3, "t-0001", "Which fix should I keep?", "Pin the clock"),
        report(4, "**Fix flaky checkout total test** (`t-0001`) [[Done]]: pinned the test clock and fixed a half-cent rounding bug in `cart/total.ts`.\n\n**What I need from you** [[Needs you]]\n\n- Review `t-0001`'s branch when you are ready to merge it."),
        report(5, "**Audit payment error copy** (`t-0003`) [[Needs you]] collected every payment error string. It recommends **The 12 launch locales**.\n\n**What I need from you** [[Needs you]]\n\n- Pick an option on the **Audit payment error copy** (`t-0003`) card."),
        answered(6, "t-0003", "Which locale list should I use?", "The 12 launch locales"),
        report(7, "**Fix flaky checkout total test** (`t-0001`) [[Needs you]] ran the test 50 times and is ready to merge into `main`.\n\n**What I need from you** [[Needs you]]\n\n- Merge **Fix flaky checkout total test** from its review panel."),
        report(8, "Both threads are [[Done]] and ready to review:\n\n- **Fix flaky checkout total test** (`t-0001`): 3 files changed, 50 of 50 runs pass.\n- **Audit payment error copy** (`t-0003`): checked the 12 launch locales; 4 strings need a translator.\n\n**What I need from you** [[Needs you]]\n\n- Merge **Fix flaky checkout total test** from its review panel."),
    ];
}

/// The program the `openui` scene's reply carries: all eleven components, the three built-ins
/// and both actions.
pub const OPENUI_DEMO: &str = r#"root = Card([head, status, Row([facts, checks], gap: 24), costs, bar, actions], title: "Checkout redesign")
head = Heading("Release 2.4 readiness", level: 2)
status = Row([Badge("On track", tone: "success"), Badge("1 blocker", tone: "warning"), Text("Two of three threads are ready for review.", tone: "muted")], wrap: true)
facts = Stack([KeyValue([["Owner", "Ana"], ["Ships", "Friday"], ["Threads", @Count(lines)]])], gap: 4)
checks = Checklist([{label: "Flaky total test fixed", checked: true}, {label: "Apple Pay button", checked: true}, {label: "Payment copy audit", checked: false}])
lines = [{thread: "t-0001", status: "Ready for review", usd: 1.84}, {thread: "t-0002", status: "Working", usd: 3.1}, {thread: "t-0003", status: "Waiting on you", usd: 0.66}]
costs = Table(["Thread", "Status", {label: "Cost (USD)", align: "end"}], [["t-0001", "Ready for review", 1.84], ["t-0002", "Working", 3.1], ["t-0003", "Waiting on you", 0.66], ["Total", "", @Round(@Sum(lines, "usd"), 2)]])
bar = Progress(2, max: 3, label: "Ready for review")
actions = Row([Button("Merge the ready ones", @ToAssistant("Merge the threads that are ready for review"), variant: "contrast"), Button("Open the spec", @OpenUrl("https://example.com/cart-spec"), variant: "outline"), Button("Not now", @ToAssistant("Hold the release"), variant: "ghost")])"#;

fn openui(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    v.conv.drain(1..);
    if let Some(t) = v.conv[0].body.text_mut() { *t = "Where are we on the release?".into(); }
    v.conv.push(reply(2, &format!("Here is where the release stands:\n\n```openui\n{OPENUI_DEMO}\n```\n\nThe second block below names a component Loom does not have, so it stays plain code:\n\n```openui\nroot = Chart([1, 2, 3])\n```\n")));
}

fn openui_confirm(s: &mut UiState) {
    openui(s);
    let slug = s.current.clone().unwrap_or_default();
    s.confirm = Some(crate::state::Confirm::OpenUi {
        target: crate::view::openui::ActionTarget::Coordinator { slug },
        action: loom_core::openui::Action::ToAssistant("Merge the threads that are ready for review".into()),
        label: "Merge the ready ones".into(),
        danger: false,
        confirm: "Merges t-0001 and t-0002 into main. The third thread keeps running.".into(),
        card: None,
    });
}

fn openui_phase1_viz(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    v.conv.drain(1..);
    if let Some(t) = v.conv[0].body.text_mut() {
        *t = "Show me the release health and test metrics.".into();
    }
    let program = r#"root = Card([notice, metrics, charts1, charts2, charts3], title: "Release 2.4 Telemetry")
notice = Notice("Canary error rate is slightly elevated in eu-west-1.", tone: "warning", title: "Canary Watch")
metrics = Metrics([{label: "Pass Rate", value: "99.4%", delta: "+0.6%", tone: "success", sparkline: [96.2, 97.1, 98.0, 98.8, 99.4]}, {label: "P95 Latency", value: "142 ms", delta: "-18 ms", tone: "success", sparkline: [184, 172, 165, 151, 142]}, {label: "Open Bugs", value: "3", delta: "+1", tone: "warning", sparkline: [1, 2, 2, 2, 3]}])
charts1 = Row([barchart, linechart], gap: 12)
barchart = BarChart([{label: "Auth", value: 42}, {label: "Cart", value: 68}, {label: "Pay", value: 54}, {label: "Search", value: 31}], height: 80)
linechart = LineChart(["Mon", "Tue", "Wed", "Thu", "Fri"], [180, 165, 158, 149, 142], height: 80, unit: "ms")
charts2 = Row([sharebar, donut, ring], gap: 12)
sharebar = ShareBar([{label: "Passed", value: 184, tone: "success"}, {label: "Skipped", value: 12, tone: "warning"}, {label: "Failed", value: 4, tone: "danger"}])
donut = DonutChart([{label: "Unit", value: 120, tone: "success"}, {label: "Int", value: 64, tone: "accent"}, {label: "E2E", value: 16, tone: "warning"}], center: "200")
ring = Ring(88, max: 100, label: "Coverage", tone: "success")
charts3 = Row([barlist, areachart, steps], gap: 12)
barlist = BarList([{label: "cart/total.ts", value: 42}, {label: "pay/stripe.ts", value: 29}, {label: "auth/session.ts", value: 18}])
areachart = AreaChart(["09:00", "10:00", "11:00", "12:00"], [12, 28, 22, 41], height: 80)
steps = Steps([{title: "Build", status: "done"}, {title: "Test", status: "done"}, {title: "Canary", status: "active"}, {title: "Prod", status: "pending"}])"#;
    v.conv.push(reply(2, &format!("```openui\n{program}\n```\n")));
}

fn openui_metrics_long(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    v.conv.drain(1..);
    if let Some(t) = v.conv[0].body.text_mut() {
        *t = "Compare TasteLab against Loom's native UI kit.".into();
    }
    let program = r#"root = Card([verdict, kpis, standalone], title: "TasteLab × Loom Verdict", badge: "Cherry-pick")
verdict = Metrics([
  {label: "TasteLab Stack", value: "Rust + Axum"},
  {label: "Core Fit", value: "Pre-Rust HTML"},
  {label: "Main Clash", value: "Blocks MCP 15m"},
  {label: "Recommended", value: "Native Kit (~1-2h)"}
])
kpis = Metrics([
  {label: "Pass Rate", value: "99.4%", delta: "+0.6%", tone: "success"},
  {label: "P95 Latency", value: "142 ms", delta: "-18 ms", tone: "success"},
  {label: "Open Bugs", value: "3", delta: "+1", tone: "warning"}
])
standalone = Row([
  Metric("Unbroken Token", "v2026.12.21-release-candidate-0123456789", delta: "+12%", tone: "warning"),
  Metric("Long Verdict", "Native Kit (~1-2h) with zero overflow", delta: "OK", tone: "success")
], gap: 8)"#;
    v.conv.push(reply(2, &format!("```openui\n{program}\n```\n")));
}

fn openui_phase1_interactive(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let slug = s.current.clone().unwrap_or_default();
    let v = scene_view(s);
    v.conv.drain(1..);
    if let Some(t) = v.conv[0].body.text_mut() {
        *t = "Which rollout strategy should we use?".into();
    }
    let program = r#"root = Card([tabs, disc, tbl, choice, sugs], title: "Rollout Decision")
tabs = Tabs([{label: "Overview", content: Text("Three regions ready for staged rollout.")}, {label: "Checklist", content: Text("All preflight checks passed.")}])
disc = Disclosure("Preflight details", Text("Migrations verified on staging; rollback snapshot taken."), open: true)
tbl = DataTable(["Region", "Status", "Traffic"], [["us-east-1", "Healthy", "50%"], ["eu-west-1", "Canary", "10%"], ["ap-south-1", "Pending", "0%"]], searchable: true, page_size: 2, striped: true)
choice = Choice([{label: "Promote canary to 100%", description: "Proceed with full rollout across all regions.", badge: "Recommended", variant: "contrast", message: "Promote canary to 100%"}, {label: "Hold at 10% canary", description: "Keep monitoring eu-west-1 for 30 more minutes.", message: "Hold at 10% canary"}])
sugs = Suggestions([{label: "Check error logs", message: "Show eu-west-1 error logs"}, {label: "Pause alerts", message: "Mute canary alerts for 15m"}])"#;
    v.conv.push(reply(2, &format!("```openui\n{program}\n```\n")));
    let scope = crate::genui::scope_key_for(&slug, None);
    let entry = crate::genui::entry_key_for(&scope, "entry:2");
    let card = format!("{scope}:entry:2:openui:0");
    s.genui_cards.mark_answered(&scope, &entry, &card, "Promote canary to 100%".into(), "Promote canary to 100%".into());
}

/// Open (unanswered) Choice rows in all three weights, status pills in table cells, a toned card
/// badge, and a short table without the Copy CSV header.
fn openui_polish(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    v.conv.drain(1..);
    if let Some(t) = v.conv[0].body.text_mut() {
        *t = "Where does the rollout stand?".into();
    }
    let program = r#"root = Card([tbl, files, choice, sugs], title: "Rollout status", badge: "At risk", badge_tone: "warning")
tbl = Table(["Check", "Result", "Note"], [["Unit tests", "Passed", "418 of 418"], ["Canary", "[[In progress 40%]]", "eu-west-1"], ["Notarize", "Pending", "Waits for approval"], ["Smoke", "Failed", "[[Needs you]]"]], compact: true)
files = Table(["File", "Lines"], [["cart/total.ts", 42], ["pay/stripe.ts", 29], ["auth/session.ts", 18], ["cart/tax.ts", 11], ["pay/refund.ts", 7]])
choice = Choice([{label: "Promote canary to 100%", description: "Rolls out to all regions.", badge: "Recommended", variant: "contrast", message: "Promote"}, {label: "Hold at 10%", description: "Keep watching eu-west-1 for 30 more minutes.", message: "Hold"}, {label: "Roll back", description: "Reverts every region to the last release.", variant: "danger", confirm: "Reverts the release.", message: "Roll back"}], prompt: "Next step")
sugs = Suggestions(["Check error logs", "Pause alerts"])"#;
    v.conv.push(reply(2, &format!("```openui\n{program}\n```\n")));
}

fn openui_phase2_forms(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    v.conv.drain(1..);
    if let Some(t) = v.conv[0].body.text_mut() {
        *t = "Configure the release parameters and deploy.".into();
    }
    let program = r#"root = Card([form], title: "Deploy Configuration", badge: "Phase 2", expandable: true)
form = Form([row1, row2, slider, row3, radio, notes, checks, submit])
row1 = Row([svc, env], gap: 12)
svc = Input("Service", bind: $service, placeholder: "checkout-api", required: true)
env = Select("Environment", ["staging", "canary", "production"], bind: $env, value: "canary")
row2 = Row([mode, replicas], gap: 12)
mode = Segmented("Strategy", ["Rolling", "Blue/Green", "Canary"], bind: $mode, value: "Canary")
replicas = Stepper("Replicas", bind: $replicas, value: 3, min: 1, max: 12)
slider = Slider("Traffic %", bind: $traffic, value: 25, min: 0, max: 100, step: 5, unit: "%")
row3 = Row([dry, notify], gap: 16)
dry = Toggle("Canary first", bind: $canary, value: false)
notify = Checkbox("Notify Slack", bind: $notify, value: true)
radio = Radio("Rollback policy", ["Automatic on 5xx", "Manual approval", "Disabled"], bind: $rollback, value: "Automatic on 5xx")
notes = TextArea("Release notes", bind: $notes, placeholder: "Optional summary for #releases...", rows: 2)
checks = Checklist([{label: "Migrations verified", checked: true}, {label: "Canary dashboards open", checked: false}], bind: $checks)
submit = Submit("Start Deploy", message: "Deploy $service to $env ($replicas replicas)", variant: "contrast")"#;
    v.conv.push(reply(2, &format!("```openui\n{program}\n```\n")));
}

fn mermaid(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    v.conv.drain(1..);
    if let Some(t) = v.conv[0].body.text_mut() {
        *t = "How does the thread flow work?".into();
    }
    v.conv.push(reply(
        2,
        "Here is the thread lifecycle and dispatch sequence:\n\n```mermaid\nflowchart LR\n    Hub --> Worker\n    Worker --> Review\n```\n\nAnd the dispatch sequence:\n\n```mermaid\nsequenceDiagram\n    User->>Coordinator: Ship PR\n    Coordinator->>Hub: Start thread\n```\n\nAn unsupported or malformed block falls back to plain code:\n\n```mermaid\nnot_a_real_diagram ???\n```\n",
    ));
}

/// A home folder on disk with the project's library and a worktree in it, so the paths a
/// message names can resolve. The one scene that writes files: a link exists only if its file does.
fn path_home(s: &mut UiState) -> std::path::PathBuf {
    let home = std::env::temp_dir().join("loom-scene-path-links");
    let project = home.join("projects").join("checkout-redesign");
    let work = home.join("worktrees").join("t-0001");
    for dir in [project.join("library/artifacts/t-0005"), project.join("library/files"), project.join("library/Loom Dev/Application Support"), work.join("src/cart")] {
        let _ = std::fs::create_dir_all(dir);
    }
    for file in [project.join("library/artifacts/t-0005/footer-after.png"), project.join("library/artifacts/t-0005/footer-before.png"), project.join("library/files/cart-spec.md"), project.join("library/Loom Dev/Application Support/compare (1).html"), work.join("src/cart/total.ts")] {
        let _ = std::fs::write(file, "x");
    }
    s.home = home;
    project
}

/// The coordinator composer with `@` typed after a word: every thread of the project, newest
/// first. The thread picked before it is a chip that reads its title.
fn mention_menu(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    s.draft = crate::view::mention::draft_from(s, "Compare @t-0001 with @");
    s.mention.open = Some((crate::compose::Target::Coordinator, 0));
}

fn path_links(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let project = path_home(s);
    let folder = project.join("library/artifacts/t-0005");
    let v = scene_view(s);
    set_text(v.conv[1].body.text_mut(), format!(
        "The snapshots are in `library/artifacts/t-0005/`. These two resolve: `library/artifacts/t-0005/footer-after.png` and `library/files/cart-spec.md:12`.\n\nThese do not, so they stay code: `footer-before.png` (a bare name), `library/artifacts/t-0005/gone.png` and `cartTotal()`.\n\nMarkdown links: [the before snapshot](library/artifacts/t-0005/footer-before.png), [the folder]({}), [the spec](file://{}), [the comparison]({}) and [the docs](https://example.com/docs).",
        folder.display(),
        project.join("library/files/cart-spec.md").display().to_string().replace(' ', "%20"),
        project.join("library/Loom Dev/Application Support/compare (1).html").display(),
    ));
    if let Some(e) = v.conv.iter_mut().rev().find(|e| matches!(e.body, ConvBody::User { .. })) {
        set_text(e.body.text_mut(), "Can you help merge https://github.com/acme/storefront/pull/189 (and check http://localhost:3000/cart)?");
    }
}

fn path_links_thread(s: &mut UiState) {
    base(s);
    let _ = path_home(s);
    let work = s.home.join("worktrees").join("t-0001");
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0001") { t.cwd = work.display().to_string(); }
    let tr = v.transcripts.entry("t-0001".into()).or_default();
    set_text(tr.iter_mut().find(|i| i.n == 1).and_then(|i| i.body.text_mut()), "Check https://github.com/acme/storefront/pull/189, then fix the flaky checkout total test (`cart/total.test.ts`).");
    set_text(tr.iter_mut().find(|i| i.n == 5).and_then(|i| i.body.text_mut()), "Fixed in `src/cart/total.ts:15`: the sum is whole cents now. The note is in `library/files/cart-spec.md`; `src/cart/missing.ts` is not there, and [the file](src/cart/total.ts) is a link too.");
}

const LONG_PATH_PROSE: &str = "Because both projects live on your machine, you can drop a quick note pointing at the artifacts:\n\n\
- **Patch:** `/Users/you/Library/Application Support/Loom/projects/demo-app/library/artifacts/t-0011/parser-config-dynamic-discovery-integration.patch`\n\
- **Plan:** [/Users/you/Library/Application Support/Loom/projects/demo-app/library/artifacts/t-0011/parser-config-dynamic-discovery-integration-plan.md](/Users/you/Library/Application Support/Loom/projects/demo-app/library/artifacts/t-0011/parser-config-dynamic-discovery-integration-plan.md)\n\
- **URL:** https://github.com/derektraini/loom/blob/main/crates/loom-app/src/view/conversation.rs#L1234567890-L1234567999\n\n\
Paragraph with link [/Users/you/Library/Application Support/Loom/projects/demo-app/library/artifacts/t-0011/parser-config-dynamic-discovery-integration.patch](/Users/you/Library/Application Support/Loom/projects/demo-app/library/artifacts/t-0011/parser-config-dynamic-discovery-integration.patch) and inline code `/Users/you/Library/Application Support/Loom/projects/demo-app/library/artifacts/t-0011/parser-config-dynamic-discovery-integration-plan.md`.";

fn long_path_links(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    let next = v.conv.last().map_or(1, |e| e.n + 1);
    v.conv.push(conv(next, ConvBody::Coordinator { text: LONG_PATH_PROSE.into(), turn: 3, event: String::new(), ui: Vec::new() }));
}

fn long_path_links_thread(s: &mut UiState) {
    thread_open(s);
    let Some(tid) = s.open_thread.clone() else { return };
    let v = scene_view(s);
    let tr = v.transcripts.entry(tid).or_default();
    let next = tr.last().map_or(1, |i| i.n + 1);
    tr.push(TranscriptItem { n: next, ts: NOW - 10, body: Item::Assistant { text: LONG_PATH_PROSE.into() } });
}

fn suggestions(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    v.conv.drain(2..);
    if let Some(t) = v.conv[0].body.text_mut() { *t = "Take a look at the storefront repo and tell me where to start.".into(); }
    if let Some(t) = v.conv[1].body.text_mut() { *t = "I looked at the repository layout and the open TODOs. Here are three places to start; nothing runs until you start it.".into(); }
    let sug = conv(3, ConvBody::Suggestions(SuggestionCard { text: String::new(), thread: None, status: CardStatus::Open, items: vec![
        Suggestion { title: "Fix flaky checkout total test".into(), prompt: "cart/total.test.ts fails intermittently. Find the cause, fix it and add a regression test.".into(), repo: Some("storefront".into()), kind: None, started: Some("t-0001".into()), ..Suggestion::default() },
        Suggestion { title: "Add Apple Pay button to cart".into(), prompt: "Implement the Apple Pay button described in library/files/cart-spec.md behind the applePay flag.".into(), repo: Some("storefront".into()), kind: None, started: None, ..Suggestion::default() },
        Suggestion { title: "Summarize last quarter's checkout incidents".into(), prompt: "Read the incident notes in the library and write a one-page summary of causes.".into(), repo: None, kind: Some("research".into()), started: None, ..Suggestion::default() },
    ] }));
    let prop = conv(4, ConvBody::Proposal { text: "Use pnpm, not npm.\nEvery change needs a test.\nNever touch the legacy `checkout-v1/` folder.\nKeep status updates to two sentences.".into(), status: CardStatus::Open });
    v.conv.push(sug);
    v.conv.push(prop);
}

/// Project-row signals: old optional cards only (quiet), a blocked thread, and a message the
/// coordinator could not route (both amber).
fn sidebar_signals(s: &mut UiState) {
    base(s);
    let mut docs = project();
    docs.slug = "docs-site".into();
    docs.name = "Docs site".into();
    docs.goal = String::new();
    s.projects.push(docs);
    let v = scene_view(s);
    v.threads.retain(|t| matches!(t.state, ThreadState::Idle { .. } | ThreadState::Resolved { .. }));
    let mut old = conv(8, ConvBody::Suggestions(SuggestionCard { text: String::new(), thread: None, status: CardStatus::Replaced, items: vec![Suggestion { title: "Fix the README strip text".into(), prompt: "Update README.md.".into(), ..Suggestion::default() }] }));
    old.ts = NOW - 47 * 3600;
    v.conv.push(old);
    let mut sug = conv(9, ConvBody::Suggestions(SuggestionCard { text: String::new(), thread: None, status: CardStatus::Open, items: vec![Suggestion { title: "Bump the Rune pin".into(), prompt: "Move Cargo.toml to the latest Rune rev.".into(), ..Suggestion::default() }] }));
    sug.ts = NOW - 22 * 3600;
    let prop = conv(10, ConvBody::Proposal { text: "Keep status updates to two sentences.".into(), status: CardStatus::Open });
    v.conv.push(sug);
    v.conv.push(prop);
    let billing = ProjectView { threads: vec![thread("t-0001", "Save the weekly status template", StateKind::WaitingOnYou, "Blocked", "", 600, 0)], ..ProjectView::default() };
    s.views.insert("billing-audit".into(), billing);
    let mut docs_v = ProjectView::default();
    let rc = conv(1, ConvBody::RouteChoice { text: "Add a search box to the docs header.".into(), attachments: Vec::new(), route: None });
    docs_v.conv = vec![rc];
    s.views.insert("docs-site".into(), docs_v);
}

fn overview_groups(s: &mut UiState) {
    base(s);
    s.open_overview(OverviewTab::Plan);
    let v = scene_view(s);
    v.threads.push(thread("t-0007", "Roll out price API flag", StateKind::Landing, "", "Flag default flipped in staging config.", 60, 1));
}

fn palette_open(s: &mut UiState) {
    base(s);
    s.palette_open = true;
    s.palette_query = TextEdit::new("");
    s.palette_sel = 0;
}

fn palette_messages(s: &mut UiState) {
    use loom_core::search::{SearchHit, SearchSource, SearchSpeaker};
    base(s);
    s.palette_open = true;
    s.palette_scope = crate::state::PaletteScope::Messages;
    s.palette_query = TextEdit::new("apple pay");
    s.palette_sel = 0;
    s.palette_search.hits = vec![
        SearchHit {
            source: SearchSource::Thread { tid: "t-0001".into(), title: "Add Apple Pay button behind flag".into() },
            entry_n: 3,
            ts: NOW - 180,
            speaker: SearchSpeaker::Assistant,
            snippet: "Wired Apple Pay sheet trigger behind checkout.apple_pay_v2 and verified fallback to card entry on unsupported devices.".into(),
            tier: 2,
        },
        SearchHit {
            source: SearchSource::Coordinator,
            entry_n: 2,
            ts: NOW - 900,
            speaker: SearchSpeaker::Coordinator,
            snippet: "Started two parallel threads: one for the Apple Pay button behind the feature flag, and one to audit price rounding.".into(),
            tier: 2,
        },
        SearchHit {
            source: SearchSource::Coordinator,
            entry_n: 1,
            ts: NOW - 1800,
            speaker: SearchSpeaker::User,
            snippet: "Ship Apple Pay on the checkout screen without regressing existing card-form latency or accessibility.".into(),
            tier: 2,
        },
    ];
}

fn palette_fallback(s: &mut UiState) {
    base(s);
    s.palette_open = true;
    s.palette_scope = crate::state::PaletteScope::All;
    s.palette_query = TextEdit::new("settkngs");
    s.palette_sel = 0;
}

pub(crate) fn thread_open(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
}

/// An open thread at 79% context fill (Waiting Amber) with the 300 pt Context popover open,
/// showing fill, latest + session cache hit, totals, Start fresh, and View last prompt.
fn thread_context_popover(s: &mut UiState) {
    thread_open(s);
    if let Some(p) = s.projects.iter_mut().find(|p| p.slug == "checkout-redesign") {
        p.prompt_snapshots = true;
    }
    if let Some(v) = s.view_mut() {
        v.usage.push(UsageRow {
            ts: NOW - 60,
            scope: "thread".into(),
            thread: Some("t-0001".into()),
            provider: "pi".into(),
            model: "anthropic/claude-opus-5-5".into(),
            input: 14_200,
            output: 4_800,
            cache_read: 128_000,
            cache_write: 11_000,
            cost_usd: Some(0.64),
            effort: Some("high".into()),
            duration_ms: Some(31_400),
            routed_by: Some(loom_core::model::RoutedBy::Coordinator),
            context_tokens: Some(158_000),
            context_window: Some(200_000),
            phase: Some(loom_core::model::TurnPhase::Worker),
        });
        let bd = loom_core::coordinator::prompt::PromptBreakdown::from_buckets(vec![
            loom_core::coordinator::prompt::PromptBucket::from_text("instructions", "instructions", false),
            loom_core::coordinator::prompt::PromptBucket::from_text("contracts", "contracts", false),
            loom_core::coordinator::prompt::PromptBucket::from_text("message_body", "<loom_status/>\nPlease run the checkout tests.", false),
        ]);
        v.prompt_snapshots.insert(
            "t-0001".into(),
            loom_core::coordinator::prompt::PromptSnapshot {
                ts: NOW - 60,
                role: "worker".into(),
                turn: Some(2),
                model: "anthropic/claude-opus-5-5".into(),
                effort: "high".into(),
                system_prompt: None,
                prompt: None,
                brief_path: Some("threads/t-0001/brief.md".into()),
                brief_hash: Some("a1b2c3d4e5f6".into()),
                message_body: Some("<loom_status/>\nPlease run the checkout tests.".into()),
                breakdown: bd,
            },
        );
    }
    s.open_menu = Some(crate::view::model_deck::THREAD_CONTEXT_MENU.to_owned());
}

/// An open thread with active listening ports (`LOOM_PORT_OFFSET = +10`) and the Floating
/// `ports-popover` open showing labeled Web and API services.
fn thread_ports(s: &mut UiState) {
    thread_open(s);
    let slug = s.current.clone().unwrap_or_default();
    if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
        t.port_slot = Some(1);
    }
    let scope = crate::ports::thread_scope_key(&slug, "t-0001");
    s.ports.ports_by_scope.insert(
        scope,
        vec![
            loom_core::procs::ListeningPort {
                port: 3010,
                pid: 48210,
                start_time: Some((1_796_000_000, 123_456)),
                process: "node".into(),
                label: Some("Web".into()),
                from_terminal: true,
            },
            loom_core::procs::ListeningPort {
                port: 8090,
                pid: 48244,
                start_time: Some((1_796_000_004, 654_321)),
                process: "cargo".into(),
                label: Some("API".into()),
                from_terminal: false,
            },
        ],
    );
    s.open_menu = Some(crate::view::thread::details_menu_key("t-0001"));
}

/// An open thread while the coordinator wrote since you last looked: the crumb's unread dot.
fn thread_unread(s: &mut UiState) {
    thread_open(s);
    let slug = s.current.clone().unwrap_or_default();
    let replies = s.view().map_or(0, |v| v.conv.iter().filter(|e| matches!(e.body, ConvBody::Coordinator { .. })).count());
    s.conv_seen.insert(slug, replies.saturating_sub(1));
}

/// A working thread that keeps a task list: the queue's row says the step it is on and "2 of 5",
/// and its header's Steps strip is open on the whole list.
fn thread_steps(s: &mut UiState) {
    with_steps(s, &[
        ("Read the cart spec", "Reading the cart spec"),
        ("Add the Apple Pay button behind its flag", "Adding the Apple Pay button"),
        ("Show it only on supported devices", "Checking supported devices"),
        ("Write the component tests", "Writing the component tests"),
        ("Run the cart test suite", "Running the cart test suite"),
    ], 2);
}

/// A long task list: the open list stops at about six rows and scrolls the rest inside itself.
fn thread_steps_long(s: &mut UiState) {
    with_steps(s, &[
        ("Read the cart spec", "Reading the cart spec"),
        ("Find every place the cart total is drawn", "Finding the cart total views"),
        ("Add the Apple Pay button behind its flag", "Adding the Apple Pay button"),
        ("Show it only on supported devices", "Checking supported devices"),
        ("Fall back to the card form when Apple Pay is unavailable", "Adding the card fallback"),
        ("Pass the merchant id from config", "Passing the merchant id"),
        ("Handle a cancelled payment sheet", "Handling a cancelled sheet"),
        ("Write the component tests", "Writing the component tests"),
        ("Add a snapshot for the dark appearance", "Adding the dark snapshot"),
        ("Run the cart test suite", "Running the cart test suite"),
        ("Update the checkout docs", "Updating the checkout docs"),
        ("Write the report", "Writing the report"),
    ], 3);
}

/// t-0002 keeps `steps`; the first `done` are done and the next one runs in this turn.
fn with_steps(s: &mut UiState, steps: &[(&str, &str)], done: usize) {
    base(s);
    let v = scene_view(s);
    let todos: Vec<_> = steps.iter().enumerate().map(|(i, (content, active))| {
        let status = if i < done { "completed" } else if i == done { "in_progress" } else { "pending" };
        serde_json::json!({"content": content, "activeForm": active, "status": status})
    }).collect();
    let mut list = loom_core::steps::TaskList::default();
    list.apply("TodoWrite", &serde_json::json!({"todos": todos}), NOW - 20);
    let glance = list.glance(Some(NOW - 72));
    if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0002") {
        t.steps = Some(list);
    }
    for a in v.activity.iter_mut().filter(|a| a.tid == "t-0002") {
        a.steps = glance.clone();
    }
    s.open_thread = Some("t-0002".into());
    s.open_menu = Some(crate::view::thread::steps_menu_key("t-0002"));
}

fn thread_tool_runs(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    v.transcripts.insert(
        "t-0001".into(),
        vec![
            user(1, "Find why the dither paints over the composer footer.", Delivery::Sent),
            said(2, "The underweave is already the first child, so the order inside the tree is not the cause. Checking how rune paints pinned children."),
            tool(3, "Bash", r#"cd "t-0005-fix-the-dither-animation-dra" && sed -n 500,540p crates/loom-app/src/view/conversation.rs"#, ToolStatus::Ok),
            tool(4, "Bash", "d=$(ls -d ~/.cargo/git/checkouts/rune-*/7f12372* 2>/dev/null | head -1); echo $d; cat $d/Cargo.toml", ToolStatus::Ok),
            tool(5, "Bash", r#"cd ~/.cargo/git/checkouts/rune-c9b805e9ed8a3730/7f12372 && grep -rn "pub fn pin(" . | head -20"#, ToolStatus::Ok),
            tool(6, "Bash", "cd ~/.cargo/git/checkouts/rune-c9b805e9ed8a3730/7f12372/crates/rune/src && sed -n 700,760p el/layout.rs", ToolStatus::Ok),
            tool(7, "Bash", "cd ~/.cargo/git/checkouts/rune-c9b805e9ed8a3730/7f12372/crates/rune/src && ls runtime", ToolStatus::Ok),
            tool(8, "Bash", "cd ~/.cargo/git/checkouts/rune-c9b805e9ed8a3730/7f12372/crates/rune/src && sed -n 900,960p runtime/paint.rs", ToolStatus::Ok),
            said(9, "Status: the dither is the composer's first child, so the tree order is fine. Now checking whether rune lifts pinned elements."),
            tool(10, "Read", &format!("{T1_CWD}/crates/loom-app/src/dither.rs"), ToolStatus::Ok),
            tool(11, "Grep", "paint_order", ToolStatus::Ok),
            // The edit keeps its line counts after the path, as the hub records them.
            tool(12, "Edit", &format!("{T1_CWD}/crates/loom-app/src/dither.rs · +6 −2"), ToolStatus::Ok),
            ran(13, "Bash", "cargo test -p loom-app dither", ToolStatus::Error, "running 12 tests\ntest dither::contrast ... FAILED\ntest result: FAILED. 8 passed; 4 failed; 0 ignored; 0 measured\nCommand exited with code 101"),
            said(14, "One test failed on the contrast check. Running it again with the new alpha."),
            tool(15, "Bash", "cargo test -p loom-app dither -- --nocapture", ToolStatus::Running),
        ],
    );
    v.activity.clear();
    s.tool_runs_open.insert("t-0001:10".into());
    settle_field(s);
}

/// A working thread's turn on the activity rail: Exploring, Editing and Testing labels where the
/// work changes phase, a failed test run with a red dot and its worded tag, an answered
/// permission card, and the running test as the head.
fn thread_activity_rail(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0001") {
        t.state = ThreadState::Working;
    }
    v.transcripts.insert("t-0001".into(), activity_rail_items());
    v.activity = vec![act("t-0001", "running cargo test -p loom-app dither", 14, 2)];
    settle_field(s);
}

fn activity_rail_items() -> Vec<TranscriptItem> {
    vec![
        user(1, "The dither field fails its contrast check in light mode. Find why and fix it.", Delivery::Sent),
        said(2, "Reading how the field picks its alpha in each theme."),
        tool(3, "Read", &format!("{T1_CWD}/crates/loom-app/src/dither.rs"), ToolStatus::Ok),
        tool(4, "Grep", "light_alpha", ToolStatus::Ok),
        tool(5, "Bash", "rg -n 'still_frame' crates --type rust", ToolStatus::Ok),
        said(6, "The light theme keeps the dark theme's 0.6 alpha, so the dots wash out on the light page. Raising it for light."),
        tool(7, "Edit", &format!("{T1_CWD}/crates/loom-app/src/dither.rs · +6 −2"), ToolStatus::Ok),
        said(8, "Running the dither tests."),
        ran(9, "Bash", "cargo test -p loom-app dither", ToolStatus::Error, "running 12 tests\ntest dither::contrast ... FAILED\ntest result: FAILED. 8 passed; 4 failed; 0 ignored; 0 measured\nCommand exited with code 101"),
        item(10, Item::Permission(PermissionAsk { text: "".into(), tool: "Bash".into(), id: "perm-10".into(), status: ReqStatus::Allowed, detail: "cargo test -p loom-app dither -- --nocapture".into(), scope: None, review: None })),
        said(11, "Four contrast cases still fail at the edges of the field. Running them alone with the new alpha."),
        tool(12, "Bash", "cargo test -p loom-app dither -- --nocapture", ToolStatus::Running),
    ]
}

/// A running command's structured output as a log card: the run stays folded and the card shows
/// under it while the command runs. An earlier passed command keeps its output folded away.
fn thread_log_card(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    let lines = "\
18:23:02 info cleanup · removed 26 stale sessions
18:23:03 error render failed · component=PricingTable · timeout=5923ms
18:23:04 info job queued · job=2815 · queue=default
18:23:05 info cache hit · entry=preview-590 · age=42ms
18:23:06 warn rate limit warning · rpm=81/100 · route=/api/render
18:23:07 info socket connected · client=canvas-02 · ping=12ms
18:23:08 info webhook delivered · status=200 · duration=142ms
18:23:09 error invariant failed · props.items=must be an array
18:23:10 warn slow query · duration=812ms · table=components
18:23:11 info agent run finished · steps=6 · duration=1.8s
18:23:12 info build finished · duration=3.2s · bundle=184kb
18:23:13 warn retry scheduled · attempt=2 · delay=500ms
18:23:14 info cleanup · removed 26 stale sessions
18:23:15 error render failed · component=PricingTable · timeout=5923ms
";
    let v = scene_view(s);
    if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0001") {
        t.state = ThreadState::Working;
    }
    v.transcripts.insert(
        "t-0001".into(),
        vec![
            user(1, "The pricing page fails to render on staging. Watch the worker while you reproduce it.", Delivery::Sent),
            said(2, "Starting the worker against staging and tailing its log while I load the pricing page."),
            ran(3, "Bash", "npm run worker -- --env staging &", ToolStatus::Ok, "worker listening on :4100\n"),
            tool(4, "Bash", "tail -f /var/log/worker.log", ToolStatus::Running),
        ],
    );
    if let Some(t) = v.transcripts.get_mut("t-0001").and_then(|t| t.last_mut()).and_then(|t| t.body.text_mut()) {
        *t = lines.into();
    }
    v.activity = vec![act("t-0001", "running tail -f /var/log/worker.log", 14, 2)];
    settle_field(s);
}

/// A thread's question with options: its card at the top of the queue, answered there.
fn decision(s: &mut UiState) {
    base(s);
    s.inspector.set_open(true);
    s.inspector.set_width(384.0);
    let v = scene_view(s);
    let items = v.transcripts.entry("t-0003".into()).or_default();
    let Some(Item::Report(card)) = items.iter_mut().map(|i| &mut i.body).find(|b| matches!(b, Item::Report(_))) else { return };
    card.question = "Which locale list should I use?".into();
    card.options = vec![
        loom_core::report::Choice { label: "The 12 launch locales".into(), description: "Covers launch markets; done today".into(), destructive: false, follow_up: None },
        loom_core::report::Choice { label: "All 31 locales".into(), description: "Complete, but about two more hours of checking".into(), destructive: false, follow_up: None },
    ];
    card.recommended = Some(0);
}

fn research_decision_options() -> Vec<loom_core::report::Choice> {
    use loom_core::report::Choice;
    vec![
        Choice {
            label: "Option A · Segmented dot ticks".into(),
            description: "Replaces plain '2 of 5' with a 5-segment static dot bar inside the Steps chip.".into(),
            destructive: false,
            follow_up: Some(Suggestion { title: "Implement segmented dot ticks in Steps chip".into(), prompt: "Implement Option A in strip.rs.".into(), repo: Some("storefront".into()), kind: Some("code".into()), ..Suggestion::default() }),
        },
        Choice {
            label: "Option B · Floor-integrated progress edge".into(),
            description: "Encodes completed vs. remaining steps along the existing 6 pt bottom Strand edge.".into(),
            destructive: false,
            follow_up: Some(Suggestion { title: "Implement floor-integrated Strand edge".into(), prompt: "Implement Option B in scope.rs.".into(), repo: Some("storefront".into()), kind: Some("code".into()), ..Suggestion::default() }),
        },
        Choice {
            label: "Option C · Popover-only step rail".into(),
            description: "Keeps the strip tabular and adds a visual bar inside the Steps popover.".into(),
            destructive: false,
            follow_up: Some(Suggestion { title: "Draft popover step rail spec".into(), prompt: "Write popover layout notes.".into(), repo: None, kind: Some("research".into()), ..Suggestion::default() }),
        },
    ]
}

fn setup_research_thread(s: &mut UiState, state: ThreadState, decision: Option<DecisionResolution>) {
    base(s);
    s.inspector.set_open(true);
    s.inspector.set_width(384.0);
    let mut rt = thread("t-0020", "Prototype static Strand progress bar", StateKind::WaitingOnYou, "Which Strand progress option(s) should we build?", "Prototyped 3 static Strand progress treatments.", 240, 0);
    rt.workspace = Workspace::Research;
    rt.state = state;
    let mut second = thread("t-0021", "Compare Q3 pricing tiers", StateKind::WaitingOnYou, "Which packaging direction should we draft next?", "Modeled 3 packaging tiers.", 420, 0);
    second.workspace = Workspace::Research;
    let v = scene_view(s);
    v.threads.insert(0, rt);
    v.threads.insert(1, second);
    v.transcripts.insert("t-0020".into(), vec![
        item(1, Item::User { text: "Explore 3 layout options for a static Strand progress bar and recommend one.".into(), status: Delivery::Sent, steer: None }),
        item(2, Item::Report(TurnReport {
            text: "Prototyped three static Strand progress treatments that keep the strip calm. Choose one or more to implement, stage for later, or close without follow-up.".into(),
            status: loom_core::report::ReportStatus::Done,
            question: "Which Strand progress option(s) should we build?".into(),
            options: research_decision_options(),
            multi_select: true,
            recommended: Some(1),
            picked: None,
            decision,
            safeguards: Vec::new(),
            detail: String::new(),
            ui: Vec::new(),
        })),
    ]);
    v.transcripts.insert("t-0021".into(), vec![
        item(1, Item::Report(TurnReport {
            text: "Modeled three Q3 packaging directions.".into(),
            status: loom_core::report::ReportStatus::Done,
            question: "Which packaging direction should we draft next?".into(),
            options: vec![
                loom_core::report::Choice { label: "Seat-based Pro + Team".into(), description: "Predictable monthly seats.".into(), destructive: false, follow_up: None },
                loom_core::report::Choice { label: "Seat + usage packs".into(), description: "Lower entry seat with top-up packs.".into(), destructive: false, follow_up: None },
            ],
            multi_select: false,
            recommended: Some(0),
            picked: None,
            decision: None,
            safeguards: Vec::new(),
            detail: String::new(),
            ui: Vec::new(),
        })),
    ]);
    s.open_thread = Some("t-0020".into());
}

fn research_decision(s: &mut UiState) {
    setup_research_thread(s, ThreadState::asked("Which Strand progress option(s) should we build?"), None);
    s.decision_picks.insert(crate::view::thread::decision_key("checkout-redesign", "t-0020", 2), vec![0, 1]);
}

fn research_decision_staged(s: &mut UiState) {
    let spawned = vec![DecisionSpawn { option: 0, thread: "t-0001".into() }];
    let res = DecisionResolution::Chosen { picks: vec![0, 1, 2], launch: DecisionLaunchMode::StageInline, spawned, dismissed: vec![2] };
    setup_research_thread(s, ThreadState::Resolved { at: Some(NOW - 30), why: "Decided · 3 options".into() }, Some(res));
}

fn research_decision_closed(s: &mut UiState) {
    setup_research_thread(s, ThreadState::Resolved { at: Some(NOW - 30), why: "Closed without follow-up".into() }, Some(DecisionResolution::ClosedNone));
}

/// The decision scene's question, answered from the queue.
fn queue(s: &mut UiState) {
    decision(s);
}

fn queue_thread(s: &mut UiState) {
    queue(s);
    s.open_thread = Some("t-0001".into());
}

/// break-ui: the worst realistic data at every limit Loom enforces.
fn queue_worst(s: &mut UiState) {
    use loom_core::report::Choice;
    queue(s);
    let v = scene_view(s);
    // The longest decision Loom keeps: 4 options, 40-character labels, 200-character descriptions.
    let items = v.transcripts.entry("t-0003".into()).or_default();
    let Some(Item::Report(card)) = items.iter_mut().map(|i| &mut i.body).find(|b| matches!(b, Item::Report(_))) else { return };
    card.question = "The payment error strings differ between the web checkout and the iOS app for 9 of the 31 locales. Which copy should be the source of truth before I file the translation request?".into();
    card.options = vec![
        Choice { label: "Use the web copy and update iOS strings".into(), description: "The web copy was reviewed by legal in March. I would change 9 iOS string files and open one pull request; the iOS team needs to approve it before the next TestFlight build goes out.".into(), destructive: false, follow_up: None },
        Choice { label: "Use the iOS copy and update web strings".into(), description: "The iOS copy is newer and shorter. I would change the web catalogue for 9 locales; this needs a legal review again because the refund sentence differs in German, French and Japanese.".into(), destructive: false, follow_up: None },
        Choice { label: "Merge both, keep the shorter one per key".into(), description: "Fastest. I keep whichever string is shorter for each key, which can mix tones in one screen. I would list every mixed screen in the report so a person can check them all by eye.".into(), destructive: false, follow_up: None },
        Choice { label: "Ask the localisation team which locale list is right before I go on".into(), description: "Nothing changes now. I write the 9 differences into a table in the library and stop until someone from localisation answers; the translation request waits until then too.".into(), destructive: false, follow_up: None },
    ];
    card.recommended = Some(3);
    // Ready: a report at the 600-character limit, one commit, uncommitted changes.
    v.threads[0].last_report = "Pinned the test clock to 2026-01-01T00:00:00Z and fixed a half-cent rounding bug in applyTax, which rounded 0.005 down instead of to the nearest even cent. Changed src/cart/total.ts, src/cart/tax.ts and src/cart/__tests__/total.test.ts. Ran pnpm vitest run cart --repeat 50: 50 passed. Two things I did not change: the legacy checkout-v1 folder has the same bug (you told me not to touch it), and the snapshot in src/cart/__snapshots__/summary.snap still shows the old rounding, so CI will fail on that file until someone regenerates it with pnpm vitest -u. I left a note in the library about both.".into();
    v.threads[0].git.ahead = 1;
    v.threads[0].git.dirty = true;
    // A failed thread at the 80-character title limit, with a raw, unbreakable error.
    v.threads.push(thread("t-0008", "Investigate why PaymentMethodSelector loses focus after the Apple Pay sheet closes", StateKind::Failed, "pi exited with code 1: API Error: 529 {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"},\"request_id\":\"req_011CXq8sT2uV3wX4yZ5a6b7c\"}", "", 12 * 86_400, 0));
    // A permission request: the queue shows only its reason.
    v.threads.push(thread("t-0009", "Rotate the staging Stripe webhook secret", StateKind::WaitingOnYou, "Needs permission: Bash", "", 40, 0));
    v.transcripts.insert("t-0009".into(), vec![item(1, Item::Permission(PermissionAsk { text: "".into(), tool: "Bash".into(), id: "req-9".into(), status: ReqStatus::Open, detail: "Rotate the staging webhook secret\nstripe webhook_endpoints update we_1PqR8sT2uV3wX4yZ5a6b7c --enabled-events=payment_intent.succeeded".into(), scope: None, review: None }))]);
    // Parked on the usage limit with no reset time: manual resume, no reason text.
    let mut parked = thread("t-0010", "Migrate the remaining 214 cart unit tests from Jest to Vitest", StateKind::WaitingOnYou, "", "", 3_600, 3);
    parked.state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: NOW - 3_600, resets_at: None, auto: false }));
    v.threads.push(parked);
    // Three threads with the same title (told apart by their ids).
    for (i, st) in [StateKind::Working, StateKind::Working, StateKind::Queued].into_iter().enumerate() {
        v.threads.push(thread(&format!("t-001{}", i + 1), "Speed up the cart page first paint", st, if st == StateKind::Queued { "Waiting for a free worker slot" } else { "" }, "", 50 + i as i64, 0));
    }
    // A retry with the same title as a thread that is still working.
    v.threads.push(thread("t-0014", "Add Apple Pay button to cart", StateKind::Queued, "Waiting for a free worker slot", "", 20, 0));
    // A long live action on the working thread, an hour into its turn.
    v.activity = vec![act("t-0002", "editing src/components/checkout/payment/ApplePayButton/ApplePayButton.stories.tsx", 3_960, 4)];
    // A long-lived project: 40 finished threads and 1,284 library files.
    for i in 0..40 {
        v.threads.push(thread(&format!("t-01{i:02}"), &format!("Bump dependency batch {}", i + 1), StateKind::Resolved, "Merged", "Bumped the batch and ran the full test suite.", 100_000 + i as i64 * 3_600, 1));
    }
    let lib = v.library[0].clone();
    for i in 0..1_280 {
        v.library.push(LibItem { id: format!("f-x{i}"), path: format!("files/research/page-{i}.md"), ..lib.clone() });
    }
}

/// The worst case in a narrow window, with the floating queue open.
fn queue_float(s: &mut UiState) {
    queue_worst(s);
    s.queue.overlay = true;
}

fn permission(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0002".into());
    let v = scene_view(s);
    v.threads[1].state = ThreadState::from_old(StateKind::WaitingOnYou, "Needs permission: Bash");
    v.transcripts.insert(
        "t-0002".into(),
        vec![
            user(1, "Implement the Apple Pay button described in library/files/cart-spec.md behind the applePay flag.", Delivery::Sent),
            said(2, "I'll add the button component and wire it into the cart footer. First I need the Apple Pay JS types."),
            tool(3, "Read", "/Users/you/Library/Application Support/Loom/projects/checkout-redesign/library/files/cart-spec.md", ToolStatus::Ok),
            // Answered: it folds to a one-line receipt above the live card.
            item(4, Item::Permission(PermissionAsk { text: "".into(), tool: "Bash".into(), id: "req-0".into(), status: ReqStatus::Allowed, detail: "find ~/Library/Caches -maxdepth 3 -name '*applepay*' -print".into(), scope: Some(loom_core::scope::ScopeReach::AlwaysAsk { reason: "It touches ~/Library/Caches, a system path.".into() }), review: None })),
            item(5, Item::Permission(PermissionAsk { text: "".into(), tool: "Bash".into(), id: "req-1".into(), status: ReqStatus::Open, detail: "Install the Apple Pay JS type definitions\npnpm add -D @types/applepayjs".into(), scope: None, review: None })),
        ],
    );
    v.activity.clear();
    settle_field(s);
}

/// An open card for a call outside the worktree: its one-sentence reason and the narrow grant
/// ("Always allow here"), with no thread-wide allow. Above it, a piped download that was denied:
/// Loom always asks for those, so it offered no grant.
fn permission_scope_outside(s: &mut UiState) {
    use loom_core::scope::{OutsideGrant, ScopeReach};
    base(s);
    s.open_thread = Some("t-0002".into());
    let v = scene_view(s);
    v.threads[1].state = ThreadState::from_old(StateKind::WaitingOnYou, "Needs permission: Write");
    let grant = OutsideGrant::new("Write", "write", "/Users/you/Developer/storefront-docs/notes", "Write to ~/Developer/storefront-docs/notes · Write".into());
    v.transcripts.insert(
        "t-0002".into(),
        vec![
            user(1, "Implement the Apple Pay button and note the decision in the shared docs.", Delivery::Sent),
            said(2, "I'll install the Apple Pay JS types first."),
            item(3, Item::Permission(PermissionAsk { text: "Use pnpm add instead.".into(), tool: "Bash".into(), id: "req-0".into(), status: ReqStatus::Denied, detail: "curl -fsSL https://example.com/install-applepay.sh | sh".into(), scope: Some(ScopeReach::AlwaysAsk { reason: "It pipes a download straight into a shell.".into() }), review: None })),
            said(4, "Understood. I'll add the types with pnpm instead, then write the note."),
            item(5, Item::Permission(PermissionAsk { text: "".into(), tool: "Write".into(), id: "req-1".into(), status: ReqStatus::Open, detail: "/Users/you/Developer/storefront-docs/notes/apple-pay.md · 24 lines".into(), scope: Some(ScopeReach::Outside { reason: "It writes to ~/Developer/storefront-docs/notes/apple-pay.md, outside this thread's worktree.".into(), grant }), review: None })),
        ],
    );
    v.activity.clear();
    settle_field(s);
}

/// AI-reviewed permissions: 24 pt folded receipts (Layer 1 allow, Layer 2 AI allow expanded with
/// Outline override buttons, Layer 0 hard block), 0 Needs-you queue entries, and past-1s in-flight
/// review banner with still Bayer field + words (Single Focal Strand preserved).
fn permission_ai_reviewed(s: &mut UiState) {
    use loom_core::perm_review::{PermReviewMeta, PermissionPolicy, PermissionPreset};
    use loom_core::scope::ScopeReach;
    base(s);
    s.projects[0].permission_policy = PermissionPolicy { reviewer_enabled: true, preset: PermissionPreset::Balanced, ..Default::default() };
    s.open_thread = Some("t-0002".into());
    s.perms_open.insert("t-0002:req-l2".into());
    let v = scene_view(s);
    for t in &mut v.threads {
        if t.state.kind() == StateKind::WaitingOnYou {
            t.state = ThreadState::from(StateKind::Idle);
        }
    }
    v.threads[1].state = ThreadState::Working;
    v.transcripts.insert(
        "t-0002".into(),
        vec![
            user(1, "Add the Apple Pay button to the cart footer and run the local tests.", Delivery::Sent),
            said(2, "Running the local test suite and clearing ephemeral fixtures before checking the build."),
            item(3, Item::Permission(PermissionAsk { text: "Routine local read/test command inside worktree (Layer 1).".into(), tool: "bash".into(), id: "req-l1".into(), status: ReqStatus::AllowedRule, detail: "cargo test -p loom-core --lib".into(), scope: Some(ScopeReach::Inside), review: Some(PermReviewMeta { layer: 1, model: String::new(), duration_ms: 1, cost_usd: None }) })),
            item(4, Item::Permission(PermissionAsk { text: "Deletes ephemeral test fixtures under worktree target/; reversible and inside scope.".into(), tool: "bash".into(), id: "req-l2".into(), status: ReqStatus::AllowedAi, detail: "rm -rf target/tmp-fixtures".into(), scope: Some(ScopeReach::Inside), review: Some(PermReviewMeta { layer: 2, model: "google/gemini-2.5-flash-lite".into(), duration_ms: 410, cost_usd: Some(0.0004) }) })),
            item(5, Item::Permission(PermissionAsk { text: "Blocked by project rule (Block: bash · cargo fmt).".into(), tool: "bash".into(), id: "req-l1-blk".into(), status: ReqStatus::BlockedPolicy, detail: "cargo fmt --all".into(), scope: Some(ScopeReach::Inside), review: Some(PermReviewMeta { layer: 1, model: String::new(), duration_ms: 1, cost_usd: None }) })),
        ],
    );
    v.activity = vec![loom_core::activity::ThreadActivity { perm_review: Some((NOW - 2, "Reviewing bash against Balanced policy".into())), ..act("t-0002", "running a command", 72, 2) }];
    settle_field(s);
}

fn context(s: &mut UiState) {
    base(s);
    s.open_overview(OverviewTab::Context);
}

/// The Files tab: the library, then each thread's files with titles read from the documents, a
/// code thread's changed, new and deleted files, and a long list folded at five.
fn overview_files(s: &mut UiState) {
    base(s);
    use loom_core::files::{Change, FileEntry};
    let f = |root: &str, rel: &str, title: Option<&str>, excerpt: Option<&str>, size: u64, age: i64, change: Option<Change>| FileEntry {
        abs: std::path::PathBuf::from(root).join(rel),
        rel: rel.into(),
        name: rel.rsplit('/').next().unwrap_or(rel).into(),
        title: title.map(Into::into),
        excerpt: excerpt.map(Into::into),
        size,
        modified: NOW - age,
        change,
    };
    let work = "/Users/you/Library/Application Support/Loom/projects/checkout-redesign/threads/t-0005/work";
    let wt = "/Users/you/Developer/Worktrees/storefront/t-0001";
    let wt2 = "/Users/you/Developer/Worktrees/storefront/t-0002";
    let slug = s.current.clone().unwrap_or_default();
    s.files.by_project.insert(
        slug,
        vec![
            (
                "t-0002".into(),
                vec![
                    f(wt2, "cart/ApplePayButton.tsx", None, None, 4_210, 60, Some(Change::New)),
                    f(wt2, "cart/ApplePayButton.test.tsx", None, None, 2_048, 90, Some(Change::New)),
                    f(wt2, "cart/Cart.tsx", None, None, 9_800, 120, Some(Change::Changed)),
                    f(wt2, "cart/flags.ts", None, None, 640, 300, Some(Change::Changed)),
                    f(wt2, "docs/apple-pay.md", Some("Apple Pay in the cart"), Some("Shown on supported devices only, behind the applePay flag."), 1_900, 400, Some(Change::New)),
                    f(wt2, "cart/legacy/PayPal.tsx", None, None, 0, 0, Some(Change::Deleted)),
                    f(wt2, "package.json", None, None, 3_100, 900, Some(Change::Changed)),
                ],
            ),
            (
                "t-0001".into(),
                vec![f(wt, "cart/total.ts", None, None, 5_400, 300, Some(Change::Changed)), f(wt, "cart/total.test.ts", None, None, 3_300, 320, Some(Change::Changed))],
            ),
            (
                "t-0005".into(),
                vec![
                    f(work, "incidents-q3.md", Some("Checkout incidents, Q3"), Some("Four incidents. Two came from rounding currency amounts down after tax."), 6_200, 7_300, None),
                    f(work, "sources/pager-log.csv", None, Some("time,service,severity"), 48_000, 7_500, None),
                    {
                        // A real picture, so its tile shows the image itself.
                        let shot = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/images/queue-dark.png");
                        FileEntry { abs: shot, rel: "screens/queue-dark.png".into(), name: "queue-dark.png".into(), title: None, excerpt: None, size: 412_000, modified: NOW - 7_400, change: None }
                    },
                ],
            ),
        ],
    );
    s.open_overview(OverviewTab::Context);
}

/// The Files tab scrolled to a research thread's files: a document with its title and a picture
/// whose tile shows the image itself.
fn overview_files_images(s: &mut UiState) {
    overview_files(s);
    // Decoded before the frame, as the image scenes do, so the tile shows the picture.
    let shot = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/images/queue-dark.png");
    let _ = s.thumbs.get(&shot).wait();
    s.reveal = Some("files-file:t-0005:screens/queue-dark.png");
}

/// The coordinator's plan for the checkout project.
pub const PLAN_DEMO: &str = "## Goal\n\nShip the new checkout flow without losing conversion: Apple Pay in the cart, exact totals, and payment errors in every launch locale.\n\n## To do\n\n- [ ] Show Apple Pay in the cart for supported devices. — @t-0002\n- [ ] Check every payment error message in the launch locales. — @t-0003\n- [ ] Move the cart to the new price service. — @t-0004\n- [ ] Make the checkout total test pass every time. — @t-0001\n- [ ] Add Developer ID notarization for the checkout helper.\n- [ ] Later: a short tour of the new checkout for support.\n\n## Loose threads\n\n- [ ] Cache HostCheck receipts by content hash | from chat 4d ago: \"skip re-running on clean rebase\"\n- [ ] Subtle completion chime toggle when away | deferred 6d ago\n\n## Done\n\n- [x] Summarise last quarter's checkout incidents. — @t-0005\n- [x] Update the payment library to the current version. — @t-0006\n\n## Decisions\n\n- Totals round half up, to the cent, after tax: two incidents came from rounding down.\n- Apple Pay ships behind a flag until support has the tour.\n";

/// The Overview's Plan tab: progress, the age line with changes since the last look, sections
/// with steps linked to threads (each with its live state), a label, and the marks.
fn overview_plan(s: &mut UiState) {
    base(s);
    let slug = s.current.clone().unwrap_or_default();
    let v = s.views.entry(slug.clone()).or_default();
    v.plan = PLAN_DEMO.to_owned();
    v.plan_meta = loom_core::plan::PlanMeta { updated_at: NOW - 12 * 60, revision: 6 };
    v.plan_doc = loom_core::plan::PlanDocument::parse(PLAN_DEMO);
    v.plan_outcomes = v.plan_doc.outcomes();
    // Last look: before the price-service step existed and before the library update was done.
    let before = PLAN_DEMO.replace("- [ ] Move the cart to the new price service. — @t-0004\n", "").replace("- [x] Update the payment library", "- [ ] Update the payment library");
    s.plan_seen.insert(slug, loom_core::plan::PlanDocument::parse(&before).seen_keys());
    s.open_overview(OverviewTab::Plan);
}

/// The Plan tab before the coordinator has written one.
fn overview_plan_empty(s: &mut UiState) {
    base(s);
    s.open_overview(OverviewTab::Plan);
}

/// Worst-case Plan tab: long multi-clause wrapped task titles and 5+ loose threads.
fn overview_plan_worst(s: &mut UiState) {
    base(s);
    let slug = s.current.clone().unwrap_or_default();
    let worst = "## Goal\n\nShip end-to-end local-first orchestration with deterministic receipt caching, signed PR landing, effort-first Coordinator routing, and keyboard-first triage across 12+ parallel worktrees without dropping below 120 fps on macOS.\n\n## To do\n\n- [ ] Verify that very long multi-clause task descriptions wrap cleanly to two or three lines without ever colliding with the trailing hover actions or shifting row height when the pointer enters — @t-0002\n- [ ] Fix intermittent merge-conflict recovery card focus trap when closing Checkpoints sheet via Escape while a Revert menu is open — @t-0001\n- [ ] Investigate APFS clone-on-write target directory pruning when disk headroom drops below 15 GB across 8 active Rust worktrees\n\n## Loose threads\n\n- [ ] Automatic rebase queue ordering when two threads touch Cargo.lock | from chat 5d ago: \"whenever two PRs bump a crate, serialize those\"\n- [ ] Export project Plan + Decisions as a shareable weekly digest | from chat 1w ago: \"copy a clean Friday summary for Slack\"\n- [ ] Keyboard shortcut to jump straight to Plan tab | from chat 3d ago\n- [ ] Auto-archive stale research work folders after 30 days | deferred 9d ago\n- [ ] Subtle sound/haptic tick on Land completion | deferred 12d ago\n\n## Done\n\n- [x] Shared Vertical Rail Rule and canonical horizontal inset tokens — @t-0005\n\n## Decisions\n\n- Keep Overview sheet at two tabs (Plan | Files).\n";
    let v = s.views.entry(slug.clone()).or_default();
    v.plan = worst.to_owned();
    v.plan_meta = loom_core::plan::PlanMeta { updated_at: NOW - 3 * 3600, revision: 91 };
    v.plan_doc = loom_core::plan::PlanDocument::parse(worst);
    v.plan_outcomes = v.plan_doc.outcomes();
    s.open_overview(OverviewTab::Plan);
}

/// Plan tab showing the inline Coordinator Goal Refresh preview banner (Accept update / Discard).
fn overview_plan_refresh(s: &mut UiState) {
    overview_plan(s);
    let slug = s.current.clone().unwrap_or_default();
    if let Some(v) = s.views.get_mut(&slug) {
        v.plan_goal_proposal = Some("Ship the new checkout flow with Apple Pay in the cart, exact half-up totals, localized payment errors, and notarized helper packaging.".to_owned());
    }
}

const DIFF: &str = "diff --git a/src/cart/total.ts b/src/cart/total.ts\nindex 3f1a2bc..9d4e5f1 100644\n--- a/src/cart/total.ts\n+++ b/src/cart/total.ts\n@@ -12,9 +12,10 @@ export function applyTax(subtotal: number, rate: number): number {\n   if (rate === 0) return subtotal;\n   const tax = subtotal * rate;\n-  // Truncates half cents: 10.005 became 10.00\n-  return subtotal + Math.floor(tax * 100) / 100;\n+  // Round half cents up, in integer cents, so 10.005 becomes 10.01\n+  const cents = Math.round((tax + Number.EPSILON) * 100);\n+  return subtotal + cents / 100;\n }\n \n export function cartTotal(items: Item[], rate: number): number {\ndiff --git a/src/cart/total.test.ts b/src/cart/total.test.ts\nindex 77aa001..c0ffee2 100644\n--- a/src/cart/total.test.ts\n+++ b/src/cart/total.test.ts\n@@ -1,8 +1,14 @@\n import { applyTax, cartTotal } from './total';\n+import { vi } from 'vitest';\n \n describe('cart total', () => {\n+  beforeEach(() => {\n+    vi.useFakeTimers();\n+    vi.setSystemTime(new Date('2026-03-01T12:00:00Z'));\n+  });\n+\n   it('adds tax', () => {\n-    expect(applyTax(100, 0.2)).toBe(120);\n+    expect(applyTax(10.05, 0.1)).toBe(11.06);\n   });\n });\n";

pub(crate) const REVIEW_HEAD: &str = "4f1c2ab9e0d3f7a182c4d5e6f708192a3b4c5d6e";

pub(crate) fn review(s: &mut UiState) {
    base(s);
    if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
        t.git.head = Some(REVIEW_HEAD.into());
    }
    s.open_thread = Some("t-0001".into());
    s.screen = Screen::Review;
    s.review = Some(Review {
        tid: "t-0001".into(),
        merge_cmd: "git -C '/Users/you/Developer/storefront' checkout main && git -C '/Users/you/Developer/storefront' merge --no-ff loom/checkout-redesign/t-0001-fix-flaky-checkout-total-test".into(),
        ..Review::default()
    });
    s.apply_diff_files(rune_kit::diff::parse(DIFF));
}

const EXPLAIN_FIRST_DIFF: &str = "\
diff --git a/package-lock.json b/package-lock.json
index 1111111..2222222 100644
--- a/package-lock.json
+++ b/package-lock.json
@@ -1,4 +1,4 @@
 {
-  \"version\": \"1.0.0\"
+  \"version\": \"1.0.1\"
 }
diff --git a/src/cart/total.test.ts b/src/cart/total.test.ts
index 77aa001..c0ffee2 100644
--- a/src/cart/total.test.ts
+++ b/src/cart/total.test.ts
@@ -1,8 +1,14 @@
 import { applyTax, cartTotal } from './total';
+import { vi } from 'vitest';
 
 describe('cart total', () => {
+  beforeEach(() => {
+    vi.useFakeTimers();
+    vi.setSystemTime(new Date('2026-03-01T12:00:00Z'));
+  });
+
   it('adds tax', () => {
-    expect(applyTax(100, 0.2)).toBe(120);
+    expect(applyTax(10.05, 0.1)).toBe(11.06);
   });
 });
diff --git a/package.json b/package.json
index 3333333..4444444 100644
--- a/package.json
+++ b/package.json
@@ -1,4 +1,4 @@
 {
-  \"version\": \"1.0.0\"
+  \"version\": \"1.0.1\"
 }
diff --git a/src/cart/total.ts b/src/cart/total.ts
index 3f1a2bc..9d4e5f1 100644
--- a/src/cart/total.ts
+++ b/src/cart/total.ts
@@ -12,9 +12,10 @@ export function applyTax(subtotal: number, rate: number): number {
   if (rate === 0) return subtotal;
   const tax = subtotal * rate;
-  // Truncates half cents: 10.005 became 10.00
-  return subtotal + Math.floor(tax * 100) / 100;
+  // Round half cents up, in integer cents, so 10.005 becomes 10.01
+  const cents = Math.round((tax + Number.EPSILON) * 100);
+  return subtotal + cents / 100;
 }
";

/// Review page demonstrating explain-first file ordering: Core (`src/cart/total.ts`) and Config
/// (`package.json`) open above collapsed muted Test and Lockfile files with quiet Faint tier tags.
fn review_explain_first(s: &mut UiState) {
    review(s);
    s.apply_diff_files(rune_kit::diff::parse(EXPLAIN_FIRST_DIFF));
}

/// Review Changes with declared turn writes badged alongside git-only / external file changes.
fn review_declared_writes(s: &mut UiState) {
    review(s);
    if let Some(r) = &mut s.review {
        r.declared_writes = vec!["src/cart/total.ts".into()];
    }
}

/// Coordinator conversation with an ephemeral `/btw` read-only side-question card docked above the composer.
fn coordinator_btw(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    v.btw = Some(crate::state::BtwCard {
        busy: false,
        folded: false,
        question: "Which thread owns the half-cent rounding fix, and is it ready to land?".into(),
        answer: "@t-0001 owns the half-cent rounding fix in `src/cart/total.ts` and is **Ready for review** with 50/50 passing test runs. @t-0002 is still waiting on your permission for the Apple Pay cart button.".into(),
        error: None,
    });
    settle_field(s);
}

/// A thread that modified or deleted lines in existing test files and an inline Rust test block.
fn review_modified_tests(s: &mut UiState) {
    review(s);
    if let Some(r) = &mut s.review {
        r.modified_tests = vec![
            "tests/checkout_test.py:42 (-3/+1)".into(),
            "crates/loom-core/src/advisor.rs:648 (#[cfg(test)], -4/+2)".into(),
            "src/cart/legacy.spec.ts (deleted test file, -28)".into(),
        ];
        r.sections.modified_tests_open = true;
    }
}

/// Review with 2 turns of PNG/SVG visual artifacts and 1 expanded Cargo test failure drill-down.
fn review_artifacts(s: &mut UiState) {
    review(s);
    let paths = image_scenes::review_artifact_files(s);
    if let Some(r) = &mut s.review {
        r.verification = loom_core::artifacts::VerificationBundle {
            turns: vec![
                loom_core::artifacts::TurnArtifacts {
                    turn: 2,
                    items: vec![
                        loom_core::artifacts::VisualArtifact {
                            name: "checkout-dark.png".into(),
                            rel: "checkout-dark.png".into(),
                            abs: paths[0].clone(),
                            turn: 2,
                            size: 48_210,
                        },
                        loom_core::artifacts::VisualArtifact {
                            name: "architecture.svg".into(),
                            rel: "architecture.svg".into(),
                            abs: paths[1].clone(),
                            turn: 2,
                            size: 1_240,
                        },
                    ],
                },
                loom_core::artifacts::TurnArtifacts {
                    turn: 1,
                    items: vec![loom_core::artifacts::VisualArtifact {
                        name: "footer-before.png".into(),
                        rel: "footer-before.png".into(),
                        abs: paths[2].clone(),
                        turn: 1,
                        size: 42_900,
                    }],
                },
            ],
            failures: vec![loom_core::artifacts::TestFailure {
                turn: 2,
                suite: "cargo".into(),
                test_name: "cart::tests::applies_promo_discount".into(),
                location: Some("crates/storefront/src/cart.rs:84".into()),
                summary: "assertion `left == right` failed: expected 1920, got 2000".into(),
                excerpt: "thread 'cart::tests::applies_promo_discount' panicked at crates/storefront/src/cart.rs:84:9:\nassertion `left == right` failed\n  left: 1920\n right: 2000\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace".into(),
                command: "cargo test -p storefront".into(),
                exit_code: Some(101),
            }],
        };
        r.sections.artifacts_open = true;
        r.expanded_failure = Some(0);
    }
}

/// A thread that skipped two old tests and marked one as expected to fail.
fn review_silenced(s: &mut UiState) {
    review(s);
    if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
        t.silenced_tests = vec![
            "src/cart/total.test.ts: it.skip('rounds negative totals', () => {".into(),
            "src/cart/total.test.ts: xit('keeps the discount after tax', () => {".into(),
            "tests/test_checkout.py: @pytest.mark.xfail(reason=\"flaky on CI\")".into(),
        ];
    }
}

fn review_pr(s: &mut UiState) {
    review(s);
    let slug = s.current.clone().unwrap_or_default();
    if let Some(p) = s.projects.iter_mut().find(|p| p.slug == slug) {
        p.pull_requests = Some(true);
    }
}

fn review_pr_with(s: &mut UiState, progress: loom_core::pr::PrProgress) {
    review_pr(s);
    if let Some(v) = s.view_mut() {
        v.pr_progress.insert("t-0001".into(), progress);
    }
}

fn review_pr_done(s: &mut UiState) {
    let url = "https://github.com/you/storefront/pull/42".to_owned();
    review_pr_with(s, loom_core::pr::PrProgress::Done { number: 42, url: url.clone(), opened: true });
    if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
        t.pr = Some(loom_core::pr::PullRequest { comments: Vec::new(), number: 42, url, state: loom_core::pr::PrState::Open, review: Some("Review required".into()), head: None, checked: 0, mergeable: None, base_ref: None, head_ref: None, failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0 });
    }
}

/// A thread whose pull request is open: Merge merges it on GitHub.
fn review_pr_merge(s: &mut UiState) {
    review_pr_live(s, loom_core::pr::PrState::Open);
}

/// Merge PR in flight while host-side Sign-at-Land waits on Touch ID or the signer.
fn review_pr_signing(s: &mut UiState) {
    review_pr_live(s, loom_core::pr::PrState::Open);
    if let Some(v) = s.view_mut() {
        if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0001") {
            t.state = loom_core::model::ThreadState::Landing;
        }
        v.pr_progress.insert("t-0001".into(), loom_core::pr::PrProgress::Signing { count: 2 });
    }
}

/// The same, with the pull request still a draft: Merge is held.
fn review_pr_draft(s: &mut UiState) {
    review_pr_live(s, loom_core::pr::PrState::Draft);
}

/// A thread whose pull request was already merged on GitHub: Merge only marks it merged and
/// fast-forwards the local base, so it says "Mark merged" and nothing is merged again.
fn review_pr_merged(s: &mut UiState) {
    review_pr_live(s, loom_core::pr::PrState::Merged);
}

fn review_pr_live(s: &mut UiState, state: loom_core::pr::PrState) {
    review_pr(s);
    if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == "t-0001")) {
        t.git.ahead = 1;
        t.pr = Some(loom_core::pr::PullRequest { comments: Vec::new(), number: 42, url: "https://github.com/you/storefront/pull/42".into(), state, review: Some("Approved".into()), head: None, checked: 0, mergeable: None, base_ref: None, head_ref: None, failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0 });
    }
}

fn review_pr_failed(s: &mut UiState) {
    review_pr_with(s, loom_core::pr::PrProgress::Failed("git push to origin failed: remote: Permission to you/storefront.git denied.".into()));
}

fn review_comments(s: &mut UiState) {
    review(s);
    if let Some(fi) = s.diff.file_index("src/cart/total.test.ts") {
        s.diff.set_collapsed(fi, false);
    }
    let c = |id: u64, path: &str, side: loom_core::comments::Side, line: u32, line_text: &str, text: &str, state: loom_core::comments::CommentState, sent: bool| loom_core::comments::DiffComment {
        id,
        path: path.into(),
        side,
        line,
        end_line: line,
        line_text: line_text.into(),
        text: text.into(),
        state,
        created: NOW - 900,
        sent: sent.then_some(NOW - 300),
    };
    scene_view(s).comments.insert(
        "t-0001".into(),
        vec![
            c(1, "src/cart/total.ts", loom_core::comments::Side::New, 15, "  const cents = Math.round((tax + Number.EPSILON) * 100);", "Number.EPSILON does not rescue every half-cent case. Do the whole sum in integer cents and divide once at the end.", loom_core::comments::CommentState::Open, false),
            c(4, "src/cart/total.ts", loom_core::comments::Side::New, 12, "  return subtotal + cents / 100;", "Keep the final division in one helper so currency precision stays consistent.", loom_core::comments::CommentState::Open, false),
            c(2, "src/cart/total.test.ts", loom_core::comments::Side::New, 7, "", "Pick a date that is not a DST boundary anywhere.", loom_core::comments::CommentState::Resolved, true),
            c(3, "src/cart/format.ts", loom_core::comments::Side::New, 3, "", "This helper is unused now; remove it.", loom_core::comments::CommentState::Open, true),
        ],
    );
    s.comment_draft = Some(CommentDraft { path: "src/cart/total.ts".into(), side: loom_core::comments::Side::New, line: 17, end_line: 17, line_text: "}".into() });
    s.comment_edit = TextEdit::new("Add the 10.005 case from the bug report too.");
    s.sync_annotations();
}

fn review_nit_edit(s: &mut UiState) {
    review(s);
    s.begin_nit_edit(0, 15);
    if let Some(ne) = &mut s.nit_edit {
        ne.edit = TextEdit::new("  const cents = Math.round(tax * 100 + 1e-9);");
    }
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

/// Settings > Workflow (models section): the coordinator's and the threads' model and effort.
fn settings_agents(s: &mut UiState) {
    settings(s, SettingsTab::Workflow);
}

/// Settings > Workflow: permission mode and grants, threads at once, the switches and
/// notifications.
fn settings_workflow(s: &mut UiState) {
    settings(s, SettingsTab::Workflow);
}

/// Settings > Workflow with a policy script set.
fn settings_pre_tool(s: &mut UiState) {
    settings(s, SettingsTab::Workflow);
    s.projects[0].pre_tool = Some("/Users/you/bin/loom-policy".into());
    s.pre_tool_edit = TextEdit::new("/Users/you/bin/loom-policy");
}

/// "Reset all to defaults" asks first, naming what goes back to the Loom defaults.
fn settings_reset_all(s: &mut UiState) {
    settings(s, SettingsTab::Workflow);
    s.app_settings = Some(app_settings());
    let slug = s.projects[0].slug.clone();
    let fields = loom_core::model::Overridable::ALL.into_iter().filter(|f| s.projects[0].overrides(*f)).collect();
    s.confirm = Some(crate::state::Confirm::ResetOverrides { slug, fields });
}

/// Settings > General with three repositories: two with their own setup command, and one
/// without a worktree (it runs no setup, so it has no field).
fn settings_environment(s: &mut UiState) {
    base(s);
    let repos = &mut s.projects[0].repos;
    repos.push(Repo { name: "api".into(), path: "/Users/you/Developer/api".into(), base: "main".into(), use_worktree: true, setup_cmd: "make deps".into(), teardown_cmd: String::new() });
    repos.push(Repo { name: "design-tokens".into(), path: "/Users/you/Developer/design-tokens".into(), base: String::new(), use_worktree: false, setup_cmd: String::new(), teardown_cmd: String::new() });
    s.load_settings_drafts();
    s.screen = Screen::Settings;
    s.settings_tab = SettingsTab::General;
}

/// App-wide instructions and variables, as Loom Settings > Workflow holds them in these scenes.
fn app_layers(s: &mut UiState) {
    let mut a = app_settings();
    a.cfg.instructions = "Write in plain English. Never push or force-push.".into();
    a.cfg.env = [("LANG", "en_US.UTF-8"), ("TZ", "America/Los_Angeles")].iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    s.app_instr_edit = rune::TextEdit::new(a.cfg.instructions.clone());
    s.app_env_edit = rune::TextEdit::new(crate::state::env_text(&a.cfg.env));
    s.app_settings = Some(a);
}

/// Settings > Environment: the project's own TZ wins over the app-wide one, LANG comes from
/// Loom Settings, and the worktrees go to a folder of the project's own.
fn settings_environment_layers(s: &mut UiState) {
    base(s);
    app_layers(s);
    let p = &mut s.projects[0];
    p.env = [("TZ", "UTC"), ("PNPM_HOME", "/Users/you/Library/pnpm")].iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    p.worktree_root = Some("/Volumes/Fast/worktrees".into());
    s.load_settings_drafts();
    s.screen = Screen::Settings;
    s.settings_tab = SettingsTab::Environment;
}

/// Loom Settings > Agents with default workflow toggles, and three threads working across projects.
fn loom_settings_workflow_layers(s: &mut UiState) {
    loom_settings(s, LoomTab::Agents);
    app_layers(s);
    let other = ProjectView { threads: vec![thread("t-0001", "Reconcile March invoices", StateKind::Working, "", "", 60, 0), thread("t-0002", "Flag duplicate vendors", StateKind::Working, "", "", 30, 0)], ..ProjectView::default() };
    s.views.insert("billing-audit".into(), other);
}

/// Loom Settings > Advanced with compact Usage summary across three projects.
fn loom_settings_usage(s: &mut UiState) {
    loom_settings(s, LoomTab::Advanced);
    let rows: Vec<(String, String, Vec<UsageRow>)> = vec![
        ("checkout-redesign".into(), "Checkout redesign".into(), s.views.get("checkout-redesign").map(|v| v.usage.clone()).unwrap_or_default()),
        ("billing-audit".into(), "Billing audit".into(), vec![UsageRow { ts: NOW - 500, scope: "coordinator".into(), thread: None, provider: "pi".into(), model: "google/gemini-4-argon".into(), input: 2_100, output: 190, cache_read: 9_800, cache_write: 1_200, cost_usd: Some(0.0188), effort: Some("low".into()), duration_ms: Some(980), routed_by: Some(loom_core::model::RoutedBy::Default), context_tokens: None, context_window: None, phase: None }]),
        ("release-notes".into(), "Release notes".into(), Vec::new()),
    ];
    let every: Vec<_> = rows.iter().flat_map(|(_, _, r)| r.iter().cloned()).collect();
    s.usage_windows = loom_core::usage::windows(&every, s.now());
    s.usage_all = Some(loom_core::usage::by_project(rows));
}

/// Loom Settings > Advanced Usage before any project has run.
fn loom_settings_usage_empty(s: &mut UiState) {
    loom_settings(s, LoomTab::Advanced);
    s.usage_all = Some(loom_core::usage::by_project(vec![("storefront".to_owned(), "Storefront".to_owned(), Vec::new())]));
}

fn loom_settings_appearance_light(s: &mut UiState) {
    loom_settings(s, LoomTab::General);
    if let Some(a) = s.app_settings.as_mut() {
        a.cfg.appearance = loom_core::model::Appearance::Light;
    }
}

/// Settings > Workflow with standing permission rules: one tool always allowed inside the
/// worktree and one narrow grant outside it, each with Revoke.
fn settings_grants(s: &mut UiState) {
    settings(s, SettingsTab::Workflow);
    let p = &mut s.projects[0];
    p.always_allow_tools = vec!["Bash".into()];
    p.outside_grants = vec![loom_core::scope::OutsideGrant::new("Write", "write", "/Users/you/Developer/storefront-docs/notes", "Write to ~/Developer/storefront-docs/notes · Write".into())];
}

fn settings_memory(s: &mut UiState) {
    settings(s, SettingsTab::General);
    let body = scene_view(s).memory_files[0].1.clone();
    s.memory_file = Some("decisions.md".into());
    s.memory_edit = TextEdit::new(body);
    s.reveal = Some("settings-memory");
}

fn settings_usage(s: &mut UiState) {
    settings(s, SettingsTab::Manage);
}

fn settings_manage(s: &mut UiState) {
    settings(s, SettingsTab::Manage);
}

/// The app-wide settings as the hub reports them in the Loom Settings scenes: Neon for the
/// conversation and Opus for threads, ask before starting threads, a pi path set, gh found.
pub(crate) fn app_settings() -> loom_core::hub::AppSettings {
    let cfg = loom_core::model::Config {
        default_coordinator: AgentChoice { provider: "pi".into(), model: "google/gemini-4-argon".into(), effort: "low".into() },
        default_threads: AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "medium".into() },
        default_require_go_ahead: true,
        pi_bin: Some("/opt/homebrew/bin/pi".into()),
        ..Default::default()
    };
    loom_core::hub::AppSettings { cfg, home: "/Users/you/Library/Application Support/Loom".into(), worktree_root: "/Users/you/Developer/Worktrees/loom".into(), gh: Some(Ok("/opt/homebrew/bin/gh".into())) }
}

pub(crate) fn loom_settings(s: &mut UiState, tab: LoomTab) {
    base(s);
    s.app_settings = Some(app_settings());
    s.screen = Screen::LoomSettings;
    s.loom_tab = tab;
}

fn loom_settings_general(s: &mut UiState) {
    loom_settings(s, LoomTab::General);
    s.notify_permission = Some(crate::notify::Permission::Allowed);
    s.loomctl_status = Some(crate::cli_install::LoomctlStatus::NotInstalled { dest: "/opt/homebrew/bin/loomctl".into(), fallback: false });
}

fn loom_settings_loomctl_conflict(s: &mut UiState) {
    loom_settings(s, LoomTab::General);
    s.notify_permission = Some(crate::notify::Permission::Allowed);
    s.loomctl_status = Some(crate::cli_install::LoomctlStatus::Conflict {
        existing: "/opt/homebrew/bin/loomctl".into(),
        points_to: Some("/Applications/OtherLoom/Loom.app/Contents/MacOS/loomctl".into()),
    });
    s.reveal = Some("loom-settings-disclosure");
}

fn loom_settings_agents(s: &mut UiState) {
    loom_settings(s, LoomTab::Agents);
}

/// Agents > Models with the older models hidden. Threads default to Opus 4.8, which is hidden: its
/// row says so, and the Threads model picker above still shows it.
fn loom_settings_models(s: &mut UiState) {
    loom_settings(s, LoomTab::Agents);
    s.probes = vec![probe_pi_many()];
    if let Some(a) = s.app_settings.as_mut() {
        hide_older_models(a);
        a.cfg.default_threads.model = "anthropic/claude-opus-4-8".into();
    }
    s.reveal_top = Some(crate::view::loom_settings::MODELS_KEY);
}

/// Agents: default models and workflow toggles every project inherits.
fn loom_settings_workflow(s: &mut UiState) {
    loom_settings(s, LoomTab::Agents);
}

/// Advanced with the timing controls and Developer Local ToT card shown.
fn loom_settings_advanced(s: &mut UiState) {
    loom_settings(s, LoomTab::Advanced);
    s.disclosures.loom_timing = true;
    s.tot.repo_probe = Some(crate::totbuild::RepoProbe {
        path: "/Users/you/Developer/loom".into(),
        source: crate::totbuild::RepoSource::DefaultDeveloper,
        valid: true,
        branch: Some("main".into()),
        sha: Some("3f8a9c1".into()),
        dirty_count: 0,
        ahead_of_tag: Some((4, "v0.10.0".into())),
        error: None,
    });
}

/// Advanced > Developer scrolled to the Local ToT card while running a local ToT build with a
/// pre-swap backup expanded.
fn loom_settings_tot(s: &mut UiState) {
    loom_settings_advanced(s);
    s.disclosures.loom_timing = false;
    s.tot.identity = loom_core::build_identity::BuildIdentity {
        channel: loom_core::build_identity::BuildChannel::Tot,
        has_channel_key: true,
        version: "0.10.0".into(),
        sha: Some("3f8a9c1".into()),
        branch: Some("main".into()),
        dirty: false,
        bundle_id: Some("dev.loom.app".into()),
    };
    s.tot.backup = Some(crate::totbuild::BackupInfo {
        path: "/Users/you/Library/Application Support/Loom/backups/Loom.app.prev".into(),
        identity: loom_core::build_identity::BuildIdentity {
            channel: loom_core::build_identity::BuildChannel::Release,
            has_channel_key: false,
            version: "0.10.0".into(),
            sha: None,
            branch: None,
            dirty: false,
            bundle_id: Some("dev.loom.app".into()),
        },
        size_bytes: Some(42 * 1024 * 1024),
    });
    s.tot.disclosures.backup_open = true;
    s.reveal = Some("loom-settings-tot-card");
}

/// Loom Settings opens with no project: Cmd+, works on a first launch too.
fn loom_settings_no_project(s: &mut UiState) {
    empty(s);
    s.screen = Screen::LoomSettings;
    s.loom_tab = LoomTab::General;
}

fn stored_cards(s: &mut UiState) {
    use serde_json::json;
    base(s);
    let card = |fallback: &str| json!({"v":1,"id":"c","fallback":fallback,"component":{"kind":"chart","series":[1]}});
    let v = scene_view(s);
    let stored = |n: u64, text: &str, ui: serde_json::Value| conv(n, ConvBody::Coordinator { text: text.into(), turn: 0, event: String::new(), ui: vec![ui] });
    let reply = stored(8, "Here is where the release stands.", card("Release checklist run (1 of 4 done)"));
    let later = stored(9, "", card("Conversion by week: 3.1%, 3.4%, 3.3%"));
    v.conv.push(reply);
    v.conv.push(later);
    let items = v.transcripts.entry("t-0001".into()).or_default();
    if let Some(Item::Report(r)) = items.iter_mut().map(|i| &mut i.body).find(|b| matches!(b, Item::Report(_))) {
        r.ui = vec![card("Fix plan (3 of 3 done)")];
    }
}

/// The thread panel with prose holding one pill of each tone, plus a code span that keeps its
/// brackets. Pills are keyed `item:2:pill:<i>` in order.
pub const STATUS_PILLS_PROSE: &str = "Checkout is [[Failed]] on the tax step and [[Needs you]] for a call. The cart tests are [[Passed]], so only the refund job is left, and it is [[Irreversible]]. Write the token as `[[Done]]` in notes.";

fn status_pills(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    v.transcripts.insert(
        "t-0001".into(),
        vec![user(1, "Where does the checkout work stand?", Delivery::Sent), said(2, STATUS_PILLS_PROSE)],
    );
    v.activity.clear();
    settle_field(s);
}

/// A reply in the pi-emphasis style: lead labels with icons, pills of every group with details,
/// scan marks, dimmed tree lines, bold anchor terms, amber headings and typed inline code.
pub const EMPHASIS_PROSE: &str = "**Finding:** [[Investigate]] the staging deploy stopped in the database migration, before any new code went out.\n\n## Scoreboard\n\n[[Done 3]] [[Failed 1]] [[Unverified 1]] [[Needs you 1]]\n\n- **Result:** [[Passed 212/212]] tests \u{2192} [[Done]] build \u{2192} [[Failed]] migration \u{2192} [[Skipped]] rollout\n- **Cause:** [[Observed]] the migration adds a required column to `orders`, and 41 older rows have no value for it.\n- **Evidence:**\\\n\u{251C}\u{2500}\u{2500} [[Observed]] the same error in the last three deploy logs\\\n\u{2514}\u{2500}\u{2500} [[Inferred]] those rows predate the March import\n- **Risk:** [[Shared]] the orders table is also read by the **billing service**.\n\n## Options\n\n1. **Backfill first** [[Recommended]] fill the 41 rows with a default, then run `db/migrate/0042_orders.sql` unchanged.\n2. **Drop the old rows** [[Destructive]] removes order history that billing may still need.\n\n**Next:** [[Decision]] which option? \u{2713} the dry run is ready (`5923ms`). **Check:** open the backfill plan.";

fn emphasis_reply(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    v.transcripts.insert(
        "t-0001".into(),
        vec![user(1, "The staging deploy for checkout failed again. What happened?", Delivery::Sent), said(2, EMPHASIS_PROSE)],
    );
    v.activity.clear();
    settle_field(s);
}

/// Settings > General after the hub could not save a rename.
fn write_error_inline(s: &mut UiState) {
    settings(s, SettingsTab::General);
    s.name_edit = TextEdit::new("Checkout redesign v2");
    s.writes.record_error("settings-name", "Could not save project: No space left on device (os error 28)");
}

/// Forty exchanges, read from the top: the conversation no longer follows its end.
fn long_transcript_scrolled(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    v.conv = (1..=40).map(|n| if n % 2 == 1 { you(n, &format!("Question {}: what does step {} of the checkout flow check?", n.div_ceil(2), n.div_ceil(2))) } else { reply(n, &format!("Step {} checks the cart total against the tax table, then hands the order to the payment sheet. Nothing is saved until the payment sheet answers.", n / 2)) }).collect();
    s.follow.conv = false;
    s.reveal = Some("entry:1");
}

/// A selection in the thread's reply, with only the floating Cite chip under it.
fn prose_cite_chip(s: &mut UiState) {
    base(s);
    s.open_thread = Some("t-0001".into());
    scene_view(s).activity.clear();
    s.scene_select = Some(("item:5:p0", 0..58));
    s.thread_draft = TextEdit::new("");
    settle_field(s);
}

/// A selection in a coordinator reply under several turns (each turn draws a hairline above its
/// message), with only the floating Cite chip over it: one bullet of the reply, selected whole.
fn prose_cite_chip_coordinator(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    let turns = [
        ("The coordinator and the thread views feel like two different apps.", "Share a screenshot of each and I'll compare the layouts."),
        ("Here are both, side by side.", "Got them. I'll line them up against DESIGN.md."),
        ("Check the top chrome too.", "Will do."),
        ("And the composer width.", "Noted: the composer is in the comparison."),
    ];
    for (i, (ask, answer)) in turns.into_iter().enumerate() {
        let n = 8 + 2 * i as u64;
        v.conv.push(you(n, ask));
        v.conv.push(reply(n + 1, answer));
    }
    v.conv.push(you(16, "What do you see?"));
    v.conv.push(reply(17, "Seeing the two screenshots side by side makes that \"two different apps\" feeling jump right out:\n\n- **Finding:** The coordinator locks messages and the composer into a centred 760 pt column, while the thread runs everything edge to edge. Flipping between them moves the left text edge, the user bubbles and Send by hundreds of points.\n- **Finding:** The coordinator has no header inside the centre pane, whereas the thread stacks a path, a meta row, `Steps 4 of 4` and a full-width `Conversation | Checkpoints` tab bar, and repeats the way back (`Coordinator` in the header and `Back` in the rail).\n- **Result:** The coordinator reads like a chat app and the thread like an IDE panel, not two views of one workspace.\n\nI'll draft one layout for both, with a shared column and a calmer thread header."));
    s.scene_select = Some(("entry:17/b1/i1/b0", 0..10_000));
    settle_field(s);
}

/// Citations waiting in both composers (bare and with commentary), and the Cite popover open
/// on a quote in the thread's prose.
fn prose_annotations(s: &mut UiState) {
    use loom_core::comments::ProseNote;
    base(s);
    s.open_thread = Some("t-0001".into());
    scene_view(s).activity.clear();
    s.conv_notes = vec![
        ProseNote { id: 1, quote: "Fix flaky checkout total test is looking at the rounding path in `cart/total.ts`.".into(), note: String::new() },
        ProseNote { id: 2, quote: "It moved from Wednesday so the payments review can finish first".into(), note: "Check the release calendar, not memory.".into() },
    ];
    s.thread_notes.insert("t-0001".into(), vec![ProseNote { id: 3, quote: "I'll reproduce the failure first, then look at how the total is rounded.".into(), note: "Keep it to one test.".into() }]);
    s.note_seq = 3;
    s.cite = Some(CiteDraft {
        target: loom_core::model::Target::Thread("t-0001".into()),
        anchor_key: "item:5".into(),
        quote: "half-cent amounts round down in `applyTax`".into(),
        note: TextEdit::new("Show one cart total before and after"),
    });
    s.thread_draft = TextEdit::new("");
    settle_field(s);
}

/// The coordinator side of `prose-annotations`: the same two coordinator notes, with no thread
/// open, so the coordinator composer (and its `conv-notes` chips) is the one on screen.
fn prose_annotations_coordinator(s: &mut UiState) {
    prose_annotations(s);
    s.open_thread = None;
    s.cite = None;
    settle_field(s);
}

fn paused(s: &mut UiState) {
    base(s);
    s.projects[0].status = ProjectStatus::Paused;
    let v = scene_view(s);
    v.threads[1].state = ThreadState::from_old(StateKind::Idle, "Paused");
}

fn cli_missing(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    s.probes = vec![Probe { provider: "pi".into(), problems: vec!["not found on PATH, in your login shell, or in the usual install folders".into()], ..Probe::default() }];
}

/// High-volume `catch_up` Away Summary card alongside live Needs-you triage cards.
fn away_summary(s: &mut UiState) {
    use loom_core::scope::{OutsideGrant, ScopeReach};
    base(s);
    s.inspector.set_open(true);
    s.inspector.set_width(384.0);
    let now = s.now();
    let v = scene_view(s);
    let mk = |id: &str, title: &str, state: ThreadState, updated: i64| ThreadMeta { id: id.into(), title: title.into(), state, updated, created: updated - 600, ..v.threads[0].clone() };
    let grant = OutsideGrant::new("Write", "write", "/Users/you/Library/LaunchAgents", "Write to ~/Library/LaunchAgents · Write".into());
    v.threads = vec![
        mk("t-0011", "Run integration suite for hub_away", ThreadState::from_old(StateKind::WaitingOnYou, "Needs permission: Bash"), now - 120),
        mk("t-0012", "Prune stale worktree branches", ThreadState::from_old(StateKind::WaitingOnYou, "Which cleanup policy?"), now - 240),
        mk("t-0013", "Update LaunchAgent plist template", ThreadState::from_old(StateKind::WaitingOnYou, "Needs permission: Write"), now - 360),
        mk("t-0014", "Benchmark Subrosa Cargo trial mode", ThreadState::from_old(StateKind::Failed, "External build drive /Volumes/Build is unmounted"), now - 480),
        mk("t-0015", "Unify Review header Strand focus edge", ThreadState::from_old(StateKind::ReadyForReview, ""), now - 600),
        mk("t-0016", "Add Undo toast to safeguard deletion", ThreadState::from_old(StateKind::ReadyForReview, ""), now - 720),
        mk("t-0017", "Compact book icon for Prompts button", ThreadState::from_old(StateKind::Resolved, ""), now - 840),
    ];
    v.transcripts.clear();
    v.transcripts.insert("t-0011".into(), vec![item(1, Item::Permission(PermissionAsk { text: "".into(), tool: "Bash".into(), id: "req-away-1".into(), status: ReqStatus::Open, detail: "GIT_CONFIG_GLOBAL=/dev/null cargo test -p loom-core --test hub_away".into(), scope: None, review: None }))]);
    v.transcripts.insert("t-0012".into(), vec![item(1, Item::Report(TurnReport { text: "Found 7 merged worktrees older than 14 days.".into(), status: loom_core::report::ReportStatus::NeedsInput, question: "How should Loom clean up those 7 worktrees?".into(), options: vec![loom_core::report::Choice { label: "Archive to Trash (reversible)".into(), description: "Moves worktree folders to Trash and keeps refs.".into(), destructive: false, follow_up: None }, loom_core::report::Choice { label: "Keep folders, prune refs only".into(), description: "Leaves folders on disk; cleans git metadata.".into(), destructive: false, follow_up: None }, loom_core::report::Choice { label: "Force-delete worktrees & branches".into(), description: "Permanently deletes uncommitted files in those 7 worktrees.".into(), destructive: true, follow_up: None }], multi_select: false, recommended: Some(0), picked: None, decision: None, safeguards: Vec::new(), detail: String::new(), ui: Vec::new() }))]);
    v.transcripts.insert("t-0013".into(), vec![item(1, Item::Permission(PermissionAsk { text: "".into(), tool: "Write".into(), id: "req-away-out".into(), status: ReqStatus::Open, detail: "~/Library/LaunchAgents/com.loom.hub.plist".into(), scope: Some(ScopeReach::Outside { reason: "Outside worktree: modifies macOS LaunchAgents outside this thread's worktree.".into(), grant }), review: None }))]);
    let out = |n: u64, ts: i64, tid: &str, title: &str, status: OutcomeStatus, text: &str| ConvEntry { n, ts, body: ConvBody::Outcome(Outcome { text: text.into(), thread: tid.into(), title: title.into(), status, told: Vec::new() }) };
    let (mut u1, mut c2) = (you(1, "Kick off the hub_away test suite, worktree cleanup, and UI polish threads while I'm in meetings."), conv(2, ConvBody::Coordinator { text: "Started the threads in isolated worktrees. I'll hold routine updates until you're back.".into(), turn: 1, event: String::new(), ui: Vec::new() }));
    (u1.ts, c2.ts) = (now - 8_040, now - 8_000);
    v.conv = vec![u1, c2, out(3, now - 4_000, "t-0017", "Compact book icon for Prompts button", OutcomeStatus::Done, "42/42 passed"), out(4, now - 3_500, "t-0016", "Add Undo toast to safeguard deletion", OutcomeStatus::Ready, "88/88 passed · 2/2 safeguards"), out(5, now - 3_000, "t-0015", "Unify Review header Strand focus edge", OutcomeStatus::Ready, "194/194 passed · 3/3 safeguards"), out(6, now - 2_000, "t-0014", "Benchmark Subrosa Cargo trial mode", OutcomeStatus::Failed, "External build drive unmounted"), out(7, now - 1_500, "t-0013", "Update LaunchAgent plist template", OutcomeStatus::Waiting, "Write outside worktree"), out(8, now - 1_000, "t-0012", "Prune stale worktree branches", OutcomeStatus::Waiting, "Decision: cleanup policy"), out(9, now - 600, "t-0011", "Run integration suite for hub_away", OutcomeStatus::Waiting, "Bash permission in worktree"), ConvEntry { n: 10, ts: now, body: ConvBody::Coordinator { text: "Welcome back. Three threads need your call in the right rail, one benchmark failed on the unmounted drive, and two fixes are ready for review.".into(), turn: 2, event: "catch_up".into(), ui: Vec::new() } }];
    settle_field(s);
}

fn away_summary_quiet(s: &mut UiState) {
    base(s);
    s.inspector.set_open(true);
    let now = s.now();
    let v = scene_view(s);
    for t in &mut v.threads { t.state = ThreadState::Working; }
    let mut u1 = you(1, "Keep running the long test suite while I step out.");
    u1.ts = now - 2_400;
    v.conv = vec![u1, ConvEntry { n: 2, ts: now, body: ConvBody::Coordinator { text: "Everything stayed quiet while you were away; threads are still running.".into(), turn: 1, event: "catch_up".into(), ui: Vec::new() } }];
    settle_field(s);
}

fn route_choice(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    v.stuck = Some("The coordinator's replies aren't getting through (the reply was not a valid envelope).".into());
    let mut rc = conv(8, ConvBody::RouteChoice { text: "Also make the Apple Pay button respect the dark theme.".into(), attachments: Vec::new(), route: None });
    v.conv.push(you(8, "Also make the Apple Pay button respect the dark theme."));
    rc.n = 9;
    v.conv.push(rc);
    s.route_pick = Some(9);
}

/// Visual-first post-update What's New modal sheet over the Coordinator workspace.
fn whats_new(s: &mut UiState) {
    base(s);
    s.open_whats_new();
    settle_field(s);
}

fn seed_cross_project_state(s: &mut UiState) {
    base(s);
    let now = s.now();
    let template = scene_view(s).threads[0].clone();
    let mk = |id: &str, title: &str, state: ThreadState, updated: i64| ThreadMeta { id: id.into(), title: title.into(), state, updated, created: updated - 600, ..template.clone() };
    let mut p_gateway = s.projects[0].clone();
    p_gateway.id = "gateway".into();
    p_gateway.slug = "gateway".into();
    p_gateway.name = "API Gateway".into();
    p_gateway.goal = "WebSocket reconnect and retries".into();
    p_gateway.icon = "glyph-bolt:teal".into();
    let mut p_images = s.projects[0].clone();
    p_images.id = "image-pipeline".into();
    p_images.slug = "image-pipeline".into();
    p_images.name = "Image Pipeline".into();
    p_images.goal = "Thumbnail quality".into();
    p_images.icon = "glyph-cpu:amber".into();
    s.projects = vec![s.projects[0].clone(), p_gateway, p_images];
    s.open_thread = Some("t-0001".into());
    s.inspector.set_open(true);
    s.inspector.set_width(420.0);

    let out = |n: u64, ts: i64, tid: &str, title: &str, status: OutcomeStatus, text: &str| ConvEntry {
        n, ts, body: ConvBody::Outcome(Outcome { text: text.into(), thread: tid.into(), title: title.into(), status, told: Vec::new() }),
    };
    if let Some(v0) = s.views.get_mut("checkout-redesign") {
        v0.conv.push(out(20, now - 500, "t-0001", "Fix flaky checkout total test", OutcomeStatus::Ready, "48/48 passed"));
        v0.conv.push(ConvEntry { n: 21, ts: now - 10, body: ConvBody::Coordinator { text: "Checkout catch-up.".into(), turn: 3, event: "catch_up".into(), ui: Vec::new() } });
    }
    let mut v_gw = ProjectView::default();
    let mut t_ready = mk("t-0004", "Add WebSocket ping metrics", ThreadState::from(StateKind::ReadyForReview), now - 660);
    t_ready.git.ahead = 2;
    v_gw.threads = vec![
        mk("t-0001", "Run gateway reconnect test", ThreadState::from_old(StateKind::WaitingOnYou, "Needs permission: Bash"), now - 90),
        mk("t-0002", "Audit reconnect backoff", ThreadState::from_old(StateKind::WaitingOnYou, "Which retry ceiling?"), now - 180),
        mk("t-0003", "Migrate TLS session cache", ThreadState::from_old(StateKind::Failed, "API Error: 429 rate_limit_error"), now - 300),
        t_ready,
    ];
    v_gw.transcripts.insert("t-0001".into(), vec![item(1, Item::Permission(PermissionAsk { text: "".into(), tool: "Bash".into(), id: "req-gw-1".into(), status: ReqStatus::Open, detail: "cargo test -p gateway --test reconnect".into(), scope: None, review: None }))]);
    v_gw.transcripts.insert("t-0002".into(), vec![item(1, Item::Report(TurnReport {
        text: "Benchmarked reconnect jitter under load.".into(),
        status: loom_core::report::ReportStatus::NeedsInput,
        question: "Which retry ceiling should we enforce?".into(),
        options: vec![
            loom_core::report::Choice { label: "Cap at 30s".into(), description: "Fast recovery on transient blips.".into(), destructive: false, follow_up: None },
            loom_core::report::Choice { label: "Cap at 120s".into(), description: "Reduces backend storm pressure.".into(), destructive: false, follow_up: None },
        ],
        multi_select: false, recommended: Some(0), picked: None, decision: None, safeguards: Vec::new(), detail: String::new(), ui: Vec::new(),
    }))]);
    v_gw.conv = vec![
        out(1, now - 400, "t-0003", "Migrate TLS session cache", OutcomeStatus::Failed, "429 rate limit"),
        ConvEntry { n: 2, ts: now - 5, body: ConvBody::Coordinator { text: "Gateway catch-up.".into(), turn: 1, event: "catch_up".into(), ui: Vec::new() } },
    ];
    s.views.insert("gateway".into(), v_gw);

    let mut v_img = ProjectView::default();
    let t_sg = mk("t-0001", "Confirm the resize threshold", ThreadState::from(StateKind::ReadyForReview), now - 420);
    v_img.threads = vec![t_sg];
    let mut chk = loom_core::checks::Check::new(1, "Verify the sample images resize with 0 failures", loom_core::checks::Origin::Agent, now - 400);
    chk.status = loom_core::checks::Status::NeedsYou;
    v_img.checks.insert("t-0001".into(), vec![chk]);
    s.views.insert("image-pipeline".into(), v_img);
}

/// Multi-project Right Rail in `All · N` mode with live background triage cards, away strip, and
/// honest sidebar secondary urgent counts.
fn cross_project_all(s: &mut UiState) {
    seed_cross_project_state(s);
    s.queue.scope = crate::view::queue::QueueScope::All;
    settle_field(s);
}

/// Multi-project `⌘K` palette (`All` scope, empty query) showing the pinned "Needs you across
/// projects" group above Commands.
fn cross_project_palette(s: &mut UiState) {
    seed_cross_project_state(s);
    s.palette_open = true;
    settle_field(s);
}

fn demo_constellation_signals() -> Vec<ProjectSignal> {
    vec![
        ProjectSignal { id: "sig-dec-1".into(), kind: SignalKind::Decision, ref_label: "t-0367".into(), title: "Quiet Core 4-slot thread popover".into(), evidence: "40 pt 4-slot strip + 356 pt floating details popover".into(), rejected_alternatives: vec![] },
        ProjectSignal { id: "sig-fri-1".into(), kind: SignalKind::Friction, ref_label: "friction.jsonl".into(), title: "Concurrent gate flake (ui_phase3b)".into(), evidence: "Sibling worktrees triggered timing flake; passed 38/38 solo".into(), rejected_alternatives: vec![] },
        ProjectSignal { id: "sig-pip-1".into(), kind: SignalKind::Pipeline, ref_label: "pipeline.jsonl".into(), title: "Verification fix churn ($0.83/loop)".into(), evidence: "t-0342 ran 2 verification_fix turns before resolving".into(), rejected_alternatives: vec![] },
        ProjectSignal { id: "sig-hub-1".into(), kind: SignalKind::MemoryHub, ref_label: "hubs/coordinator-and-ui.md".into(), title: "Unified centre + Strand filaments".into(), evidence: "scope.rs braided Strand + 760 pt shared centre page".into(), rejected_alternatives: vec![] },
        ProjectSignal { id: "sig-dec-2".into(), kind: SignalKind::Decision, ref_label: "t-0313".into(), title: "Zero-Rex Sign-at-Land + patch-id".into(), evidence: "Host-side commit-tree -S + clean-rebase carry-forward".into(), rejected_alternatives: vec!["Write user.email into .git/config".into()] },
        ProjectSignal { id: "sig-pit-1".into(), kind: SignalKind::Pitfall, ref_label: "pitfalls.md".into(), title: "Rune dark SegmentedControl quirk".into(), evidence: "theme::segmented_kit short-circuits dark mode".into(), rejected_alternatives: vec![] },
    ]
}

fn demo_constellation_ideas() -> Vec<ProactiveIdea> {
    vec![
        ProactiveIdea {
            id: "idea-1".into(),
            title: "Bring Quiet Core 4-slot rhythm to Review & Settings".into(),
            lens: IdeaLens::NextLeap,
            source: "Next Leap".into(),
            hook: "Unify Review's top strip with the floating ⌃⌘I details popover.".into(),
            why_now: "The 40 pt Quiet Core thread strip solved header crowding cleanly. Applying the same 4-slot grammar to Review stops narrow wrapping while keeping the single Contrast Sign & Merge CTA pinned.".into(),
            prompt: "Audit crates/loom-app/src/view/review.rs against Quiet Core (view/thread.rs). Consolidate secondary Review strip pills into a 356 pt floating details popover while preserving the single Contrast Sign & Merge CTA.".into(),
            signal_ids: vec!["sig-dec-1".into(), "sig-hub-1".into(), "sig-dec-2".into()],
            is_woven: false,
        },
        ProactiveIdea {
            id: "idea-2".into(),
            title: "Auto-quarantine flaky UI suites behind the solo gate lock".into(),
            lens: IdeaLens::FrictionKiller,
            source: "Friction Killer".into(),
            hook: "Stop concurrent worktrees from triggering $0.83 verification_fix churn.".into(),
            why_now: "friction.jsonl caught sibling worktrees colliding on ui_phase3b (failed under load, passed 38/38 solo). Routing flaky.json UI suites through loom-gate-solo.lock eliminates false Auto-pilot loops.".into(),
            prompt: "Inspect scripts/verify.py, scripts/flaky.json, and bin/agent-cli's 2-slot semaphore + solo lock. Serialize flaky.json UI suites behind loom-gate-solo.lock.".into(),
            signal_ids: vec!["sig-fri-1".into(), "sig-pip-1".into()],
            is_woven: false,
        },
        ProactiveIdea {
            id: "idea-3".into(),
            title: "Time-Travel Release Storyboard from Landed Threads + Memory".into(),
            lens: IdeaLens::WildCard,
            source: "Wild Card".into(),
            hook: "Auto-draft What's New visual cards & CHANGELOG from landed arcs.".into(),
            why_now: "Because Loom owns every landed thread, Memory decision, and loom-playground scene, a 1-click Draft Release Story can cluster landed work since the last tag into 3 visual highlights.".into(),
            prompt: "Build a release-story synthesizer reading threads landed since the latest git tag plus new Memory decisions, drafting view/whats_new.rs Highlights and CHANGELOG entries.".into(),
            signal_ids: vec!["sig-hub-1".into(), "sig-dec-2".into()],
            is_woven: true,
        },
        ProactiveIdea {
            id: "idea-4".into(),
            title: "Fix dark-mode SegmentedControl surface inversion".into(),
            lens: IdeaLens::Unfinished,
            source: "Unfinished".into(),
            hook: "Resolve the pitfalls.md quirk once in theme::segmented_kit.".into(),
            why_now: "pitfalls.md records that theme::segmented_kit short-circuits dark mode, inverting the recessed groove and active thumb relative to Light mode. Fixing it once upgrades every tab strip.".into(),
            prompt: "Update theme::segmented_kit in crates/loom-app/src/theme.rs so dark mode uses a recessed groove and lifted active thumb matching Light mode.".into(),
            signal_ids: vec!["sig-pit-1".into()],
            is_woven: false,
        },
    ]
}

fn open_constellation_scene(s: &mut UiState, phase: ConstellationPhase, hover: ConstellationHover) {
    if let Some(slug) = s.current.clone() {
        let v = s.views.entry(slug).or_default();
        v.constellation.phase = Some(phase);
        v.constellation.hover = hover;
        v.constellation.open = true;
    }
    settle_field(s);
}

/// V2 Anchored Loom Constellation sheet in Ready phase with live Bezier filaments and Quiet Inspector Dock.
fn constellation(s: &mut UiState) {
    conversation(s);
    open_constellation_scene(s, ConstellationPhase::Ready { signals: demo_constellation_signals(), ideas: demo_constellation_ideas(), focus_idea_id: "idea-1".into(), weave_pick: WeavePick::Empty, prompt_expanded: false, in_flight: None }, ConstellationHover::None);
}

/// V2 Anchored Loom Constellation with 2 signals picked + hovering Weave Crossover (dashed u=0.56 ghost preview) + prompt expanded.
fn constellation_weave(s: &mut UiState) {
    conversation(s);
    open_constellation_scene(s, ConstellationPhase::Ready { signals: demo_constellation_signals(), ideas: demo_constellation_ideas(), focus_idea_id: "idea-3".into(), weave_pick: WeavePick::Two("sig-dec-1".into(), "sig-pip-1".into()), prompt_expanded: true, in_flight: None }, ConstellationHover::WeaveBtn);
}

/// ColdStart 0-thread project Constellation view offering 3 actionable starter sparks.
fn constellation_cold_start(s: &mut UiState) {
    welcome_fresh(s);
    open_constellation_scene(s, ConstellationPhase::ColdStart { starters: loom_core::ideas::starter_sparks("Checkout", "Keep checkout fast and reliable", true) }, ConstellationHover::None);
}

/// Phase-1 Synthesizing view showing instant local ProjectSignals on the left while Effort::Medium weaves strands on the right.
fn constellation_synthesizing(s: &mut UiState) {
    conversation(s);
    open_constellation_scene(s, ConstellationPhase::Synthesizing { signals: demo_constellation_signals(), mode: SynthMode::Default }, ConstellationHover::None);
}

/// Background Constellation weave in progress while closed on Coordinator view (Loom Indigo 24 pt Nexus pill).
fn constellation_bg_weaving(s: &mut UiState) {
    conversation(s);
    if let Some(slug) = s.current.clone() {
        let v = s.views.entry(slug).or_default();
        v.constellation.open = false;
        v.constellation.unseen_arrival = None;
        v.constellation.phase = Some(ConstellationPhase::Ready {
            signals: demo_constellation_signals(),
            ideas: demo_constellation_ideas(),
            focus_idea_id: "idea-1".into(),
            weave_pick: WeavePick::Empty,
            prompt_expanded: false,
            in_flight: Some(InFlightOp::Weaving(["sig-dec-1".into(), "sig-pip-1".into()])),
        });
    }
    settle_field(s);
}

/// Background Constellation crossover arrived while closed on Thread view (Ready Green 24 pt Nexus pill).
fn constellation_bg_arrived(s: &mut UiState) {
    thread_open(s);
    s.inspector.set_open(false);
    if let Some(slug) = s.current.clone() {
        let v = s.views.entry(slug).or_default();
        v.constellation.open = false;
        v.constellation.phase = Some(ConstellationPhase::Ready {
            signals: demo_constellation_signals(),
            ideas: demo_constellation_ideas(),
            focus_idea_id: "idea-3".into(),
            weave_pick: WeavePick::Empty,
            prompt_expanded: false,
            in_flight: None,
        });
        v.constellation.unseen_arrival = Some(ConstellationArrival {
            kind: ConstellationArrivalKind::Woven,
            idea_id: "idea-3".into(),
            title: "Time-Travel Release Storyboard from Landed Threads + Memory".into(),
        });
    }
    settle_field(s);
}

/// Background Constellation synthesis failed while closed on Coordinator view (Failed Red 24 pt Nexus pill).
fn constellation_bg_error(s: &mut UiState) {
    conversation(s);
    if let Some(slug) = s.current.clone() {
        let v = s.views.entry(slug).or_default();
        v.constellation.open = false;
        v.constellation.unseen_arrival = None;
        v.constellation.phase = Some(ConstellationPhase::Error {
            signals: demo_constellation_signals(),
            message: "Request timed out after 30s".into(),
            retry: SynthMode::Default,
        });
    }
    settle_field(s);
}

fn setup_cross_project_base(s: &mut UiState) {
    base(s);
    s.projects[0].slug = "website-launch".into();
    s.projects[0].name = "Website launch".into();
    s.projects[0].icon = "glyph-globe:indigo".into();
    s.projects[0].goal = "Ship the Q1 marketing website launch.".into();
    s.current = Some("website-launch".into());
    let old_view = s.views.remove("checkout-redesign").unwrap_or_default();
    s.views.insert("website-launch".into(), old_view);
    let mut news = project();
    news.id = "p-news".into();
    news.slug = "newsletter".into();
    news.name = "Newsletter".into();
    news.icon = "glyph-mail:amber".into();
    news.goal = "Editorial calendar & issues".into();
    let mut ds = project();
    ds.id = "p-ds".into();
    ds.slug = "design-system".into();
    ds.name = "Design System".into();
    ds.icon = "glyph-layers:teal".into();
    ds.goal = "Tokens, icons & shared components".into();
    s.projects.push(news);
    s.projects.push(ds);
    s.views.entry("newsletter".into()).or_default();
    s.views.entry("design-system".into()).or_default();
    let v = scene_view(s);
    v.threads.drain(1..);
    v.threads[0].title = "Fix pricing table on mobile".into();
    v.threads[0].state = ThreadState::Working;
    v.conv = vec![
        ConvEntry { n: 1, ts: NOW - 120, body: ConvBody::User { text: "Ask my Newsletter project which day the January issue goes out.".into(), attachments: vec![] } },
        ConvEntry { n: 2, ts: NOW - 115, body: ConvBody::Coordinator { text: "I can ask **Newsletter** for the January issue send date. Review the first message below before I send it.".into(), turn: 1, event: "user_message".into(), ui: vec![] } },
    ];
}

fn sample_pq(status: ProjectQueryStatus) -> ProjectQueryRecord {
    ProjectQueryRecord {
        id: "pq-0001".into(),
        direction: ProjectQueryDirection::Outgoing,
        status,
        from_slug: "website-launch".into(),
        from_name: "Website launch".into(),
        from_icon: "glyph-globe:indigo".into(),
        to_slug: "newsletter".into(),
        to_name: "Newsletter".into(),
        to_icon: "glyph-mail:amber".into(),
        question: "Which day does the January issue go out?".into(),
        answer: (status == ProjectQueryStatus::Done).then(|| "Tuesday, January 13 (draft lock Friday, Jan 9).".into()),
        error: None,
        sources: if status == ProjectQueryStatus::Done { vec!["plan.md".into(), "memory/decisions.md".into()] } else { Vec::new() },
        referenced_threads: if status == ProjectQueryStatus::Done {
            vec![RemoteThreadRef { project_slug: "newsletter".into(), thread_id: "t-0007".into(), title: "Sync subscriber list".into() }]
        } else {
            Vec::new()
        },
        reply_to: None,
        synthesized_entry: (status == ProjectQueryStatus::Done).then_some(4),
        created_at: NOW - 30,
        finished_at: (status == ProjectQueryStatus::Done).then_some(NOW - 28),
        duration_ms: (status == ProjectQueryStatus::Done).then_some(1_400),
        total_tokens: (status == ProjectQueryStatus::Done).then_some(1_420),
        cost_usd: (status == ProjectQueryStatus::Done).then_some(0.008),
        trusted: false,
        ask_every_time: false,
        started: !matches!(status, ProjectQueryStatus::Pending | ProjectQueryStatus::Blocked),
        action: None,
    }
}

/// Card B pending first-message approval + right Needs you rail.
fn cross_project_card_b(s: &mut UiState) {
    setup_cross_project_base(s);
    let v = scene_view(s);
    v.project_queries = vec![sample_pq(ProjectQueryStatus::Pending)];
    v.conv.push(ConvEntry { n: 3, ts: NOW - 30, body: ConvBody::ProjectQuery { query_id: "pq-0001".into(), text: "Ask Newsletter".into() } });
    settle_field(s);
}

/// In-flight cross-project lookup: zero spinners, Single Focal Strand + 'Asking Newsletter…'.
fn cross_project_inflight(s: &mut UiState) {
    setup_cross_project_base(s);
    let v = scene_view(s);
    v.busy = true;
    v.coord_status = Some("Asking Newsletter…".into());
    v.project_queries = vec![sample_pq(ProjectQueryStatus::Running)];
    v.conv.push(ConvEntry { n: 3, ts: NOW - 30, body: ConvBody::ProjectQuery { query_id: "pq-0001".into(), text: "Ask Newsletter".into() } });
    settle_field(s);
}

/// Answered cross-project query folded to a quiet 24 pt receipt + synthesized Coordinator reply.
fn cross_project_receipt(s: &mut UiState) {
    setup_cross_project_base(s);
    let v = scene_view(s);
    v.project_queries = vec![sample_pq(ProjectQueryStatus::Done)];
    v.conv.push(ConvEntry { n: 3, ts: NOW - 28, body: ConvBody::ProjectQuery { query_id: "pq-0001".into(), text: "Asked Newsletter".into() } });
    v.conv.push(ConvEntry { n: 4, ts: NOW - 26, body: ConvBody::Coordinator { text: "**Newsletter** says the January issue goes out on **Tuesday, January 13** (draft lock is Friday, Jan 9). It checked `plan.md` and `memory/decisions.md`.".into(), turn: 2, event: "project_query_done".into(), ui: vec![] } });
    let mut inc = sample_pq(ProjectQueryStatus::Done);
    inc.id = "in-pq-0001".into();
    inc.direction = ProjectQueryDirection::Incoming;
    let tv = s.views.entry("newsletter".into()).or_default();
    tv.threads = vec![thread("t-0007", "Sync subscriber list", StateKind::WaitingOnYou, "Allow Bash to run make sync", "", 120, 0)];
    tv.project_queries = vec![inc];
    tv.conv = vec![
        ConvEntry { n: 1, ts: NOW - 600, body: ConvBody::User { text: "Lock the January issue send date to Tuesday, Jan 13.".into(), attachments: vec![] } },
        ConvEntry { n: 2, ts: NOW - 28, body: ConvBody::ProjectQuery { query_id: "in-pq-0001".into(), text: "Website launch asked".into() } },
    ];
    settle_field(s);
}

/// Project Settings > Workflow showing Cross-project messaging policy + Trusted project pairs.
fn settings_cross_project(s: &mut UiState) {
    setup_cross_project_base(s);
    s.projects[0].trusted_query_pairs = vec![TrustedQueryPair { from: "website-launch".into(), to: "newsletter".into(), created_at: NOW - 3600 }];
    s.projects[2].trusted_query_pairs = vec![TrustedQueryPair { from: "design-system".into(), to: "newsletter".into(), created_at: NOW - 1800 }];
    s.current = Some("newsletter".into());
    s.settings_tab = SettingsTab::Workflow;
    s.load_settings_drafts();
    s.screen = Screen::Settings;
    settle_field(s);
}
