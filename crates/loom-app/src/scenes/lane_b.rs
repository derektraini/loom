//! Fixture scenes for phase 3 lane B (per-thread safeguards, Advisor, Auto-pilot, project icons,
//! and notifications).

use super::{NOW, REVIEW_HEAD, base, conv, project, reply, review, scene_view, settings, settle_field, thread, you};
use crate::state::*;
use loom_core::model::*;
use loom_core::checks::{Check, CheckSource, Evidence, Origin, Seen, Status};
use rune::TextEdit;

const OLD_HEAD: &str = "9a0b1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b";

fn safeguard(id: u64, text: &str, origin: Origin, status: Status, evidence: Option<Evidence>, why: Option<&str>) -> Check {
    Check {
        why: why.map(str::to_owned),
        status,
        evidence,
        updated: NOW - 1_200 + id as i64 * 60,
        ..Check::new(id, text, origin, NOW - 3_000 + id as i64 * 60)
    }
}

fn comment_source() -> CheckSource {
    CheckSource { thread: "t-0001".into(), path: "src/cart/total.ts".into(), side: loom_core::comments::Side::New, line: 15, end_line: 16, line_text: "  const cents = Math.round((tax + Number.EPSILON) * 100);".into(), comment: 1 }
}

/// Seed t-0001's safeguards (mixed states: verified at head, stale from an earlier commit, needs
/// you, and failed).
fn library(s: &mut UiState) {
    let v = scene_view(s);
    v.checks.insert(
        "t-0001".into(),
        vec![
            Check {
                source: Some(comment_source()),
                ..safeguard(
                    1,
                    "Do the whole sum in integer cents and divide once at the end.",
                    Origin::Comment,
                    Status::Verified,
                    Some(Evidence { text: "pnpm vitest run src/cart/total.test.ts: 14 passed".into(), turn: 2, head: Some(REVIEW_HEAD.into()), seen: Seen::Ran, ..Evidence::default() }),
                    None,
                )
            },
            safeguard(
                2,
                "Add the 10.005 case from the bug report as a regression test",
                Origin::Agent,
                Status::Verified,
                Some(Evidence { text: "pnpm vitest run cart --repeat 50: 50 passed".into(), turn: 1, head: Some(OLD_HEAD.into()), seen: Seen::Ran, ..Evidence::default() }),
                Some("touches half-cent rounding across tax rates"),
            ),
            safeguard(
                3,
                "Verify receipt totals on staging Stripe",
                Origin::Agent,
                Status::NeedsYou,
                Some(Evidence { text: "Needs a checkout run against staging Stripe; no staging credentials here".into(), turn: 2, head: Some(REVIEW_HEAD.into()), seen: Seen::NotACommand, ..Evidence::default() }),
                Some("tax rounding shows on hosted receipts"),
            ),
            safeguard(
                4,
                "Handles an empty cart without NaN",
                Origin::Coordinator,
                Status::Failed,
                Some(Evidence { text: "pnpm vitest run cart/empty: 1 failed (TypeError on empty items array)".into(), turn: 2, head: Some(REVIEW_HEAD.into()), seen: Seen::Ran, ..Evidence::default() }),
                None,
            ),
        ],
    );
}

/// The Review page with mixed safeguards (verified + stale + needs you + failed): Ask to verify
/// is primary, Merge is disabled, and a new safeguard is being typed.
pub fn review_checks(s: &mut UiState) {
    review(s);
    library(s);
    s.check_edit = TextEdit::new("Bump the stripe-js pin in the lockfile");
}

/// The Review page with every safeguard verified at the current branch head: Merge is enabled.
pub fn review_checks_done(s: &mut UiState) {
    review(s);
    library(s);
    scene_view(s).checks.insert(
        "t-0001".into(),
        vec![
            Check {
                source: Some(comment_source()),
                ..safeguard(
                    1,
                    "Do the whole sum in integer cents and divide once at the end.",
                    Origin::Comment,
                    Status::Verified,
                    Some(Evidence { text: "pnpm vitest run src/cart/total.test.ts: 14 passed".into(), turn: 3, head: Some(REVIEW_HEAD.into()), seen: Seen::Ran, ..Evidence::default() }),
                    None,
                )
            },
            safeguard(
                2,
                "Add the 10.005 case from the bug report as a regression test",
                Origin::Agent,
                Status::Verified,
                Some(Evidence { text: "pnpm vitest run cart --repeat 50: 50 passed".into(), turn: 3, head: Some(REVIEW_HEAD.into()), seen: Seen::Ran, ..Evidence::default() }),
                Some("touches half-cent rounding across tax rates"),
            ),
            safeguard(
                3,
                "Update CHANGELOG.md",
                Origin::Coordinator,
                Status::Verified,
                Some(Evidence { text: "CHANGELOG.md:14 documents the half-cent rounding fix".into(), turn: 3, head: Some(REVIEW_HEAD.into()), seen: Seen::NotACommand, ..Evidence::default() }),
                None,
            ),
        ],
    );
}

/// The Review page with no safeguards yet: the new empty state and Merge enabled.
pub fn review_checks_empty(s: &mut UiState) {
    review(s);
}

/// The Review page with mixed safeguards and one row's ⋯ menu open (Confirm, Ask to recheck, Remove).
pub fn review_checks_menu(s: &mut UiState) {
    review_checks(s);
    s.open_menu = Some("check-menu:2".into());
}

/// An open thread whose strip carries a warning safeguard chip (1/4 settled).
pub fn thread_safeguards_warn(s: &mut UiState) {
    base(s);
    library(s);
    let v = scene_view(s);
    v.threads[0].git.head = Some(REVIEW_HEAD.into());
    s.open_thread = Some("t-0001".into());
}

/// An open thread whose strip carries a success safeguard chip (3/3 verified at head).
pub fn thread_safeguards_done(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    v.threads[0].git.head = Some(REVIEW_HEAD.into());
    v.checks.insert(
        "t-0001".into(),
        vec![
            Check {
                source: Some(comment_source()),
                ..safeguard(
                    1,
                    "Do the whole sum in integer cents and divide once at the end.",
                    Origin::Comment,
                    Status::Verified,
                    Some(Evidence { text: "pnpm vitest run src/cart/total.test.ts: 14 passed".into(), turn: 3, head: Some(REVIEW_HEAD.into()), seen: Seen::Ran, ..Evidence::default() }),
                    None,
                )
            },
            safeguard(
                2,
                "Add the 10.005 case from the bug report as a regression test",
                Origin::Agent,
                Status::Verified,
                Some(Evidence { text: "pnpm vitest run cart --repeat 50: 50 passed".into(), turn: 3, head: Some(REVIEW_HEAD.into()), seen: Seen::Ran, ..Evidence::default() }),
                Some("touches half-cent rounding across tax rates"),
            ),
            safeguard(
                3,
                "Update CHANGELOG.md",
                Origin::Coordinator,
                Status::Verified,
                Some(Evidence { text: "CHANGELOG.md:14 documents the half-cent rounding fix".into(), turn: 3, head: Some(REVIEW_HEAD.into()), seen: Seen::NotACommand, ..Evidence::default() }),
                None,
            ),
        ],
    );
    s.open_thread = Some("t-0001".into());
}

/// An open thread with the Thread Details popover open and Safeguards expanded inline: read-only
/// rows, inline Confirm / Remove, Ask to verify, and the Add safeguard field.
pub fn thread_safeguards_popover(s: &mut UiState) {
    thread_safeguards_warn(s);
    s.disclosures.thread_details_checks = crate::state::Disclosure::Open;
    s.open_menu = Some(crate::view::thread::details_menu_key("t-0001"));
}

/// An open thread whose report card carries compact safeguard receipts (Verified, Added with why
/// + Remove, Failed, Needs you) alongside the existing `Verified:` line.
pub fn thread_report_receipts(s: &mut UiState) {
    use loom_core::checks::Receipt;
    thread_safeguards_warn(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    if let Some(items) = v.transcripts.get_mut("t-0001")
        && let Some(Item::Report(rep)) = items.iter_mut().rev().map(|i| &mut i.body).find(|b| matches!(b, Item::Report(_)))
    {
        rep.safeguards = vec![
            Receipt {
                id: 1,
                kind: loom_core::checks::ReceiptKind::Verified,
                added: false,
                text: "Do the whole sum in integer cents and divide once at the end.".into(),
                why: None,
                evidence: Some("pnpm vitest run src/cart/total.test.ts: 14 passed".into()),
                seen: Seen::Ran,
            },
            Receipt {
                id: 2,
                kind: loom_core::checks::ReceiptKind::Added,
                added: true,
                text: "Add the 10.005 case from the bug report as a regression test".into(),
                why: Some("touches half-cent rounding across tax rates".into()),
                evidence: None,
                seen: Seen::NotACommand,
            },
            Receipt {
                id: 4,
                kind: loom_core::checks::ReceiptKind::Failed,
                added: false,
                text: "Handles an empty cart without NaN".into(),
                why: None,
                evidence: Some("pnpm vitest run cart/empty: 1 failed (TypeError on empty items array)".into()),
                seen: Seen::Ran,
            },
            Receipt {
                id: 3,
                kind: loom_core::checks::ReceiptKind::NeedsYou,
                added: true,
                text: "Verify receipt totals on staging Stripe".into(),
                why: Some("tax rounding shows on hosted receipts".into()),
                evidence: Some("Needs a checkout run against staging Stripe; no staging credentials here".into()),
                seen: Seen::NotACommand,
            },
        ];
    }
}

/// The Review page just after a safeguard was removed: the toast offers Undo.
pub fn delete_check_undo(s: &mut UiState) {
    review(s);
    library(s);
    if let Some(checks) = scene_view(s).checks.get_mut("t-0001") && checks.len() > 1 {
        let check = checks.remove(1);
        let slug = s.current.clone().unwrap_or_default();
        s.toast_undo("Removed the safeguard", loom_core::hub::Command::RestoreCheck { slug, tid: "t-0001".into(), check: Box::new(check) });
    }
}

/// The coordinator added safeguards directly to t-0001: a compact receipt with Undo (plus a
/// decoded legacy `check_suggestions` entry rendered closed).
pub fn check_suggestions(s: &mut UiState) {
    base(s);
    library(s);
    s.inspector.set_open(false);
    let v = scene_view(s);
    v.conv.push(you(8, "What should be verified before we merge the rounding fix?"));
    v.conv.push(reply(9, "Added three safeguards to @t-0001."));
    let receipt = conv(10, ConvBody::SafeguardsReceipt(SuggestionCard { text: "Add the 10.005 case from the bug report as a regression test; Run the cart suite 50 times with TZ=UTC; Update CHANGELOG.md".into(), status: CardStatus::Applied, thread: Some("t-0001".into()), items: vec![
        Suggestion { title: "Add the 10.005 case from the bug report as a regression test".into(), kind: Some("safeguard".into()), started: Some("2".into()), ..Suggestion::default() },
        Suggestion { title: "Run the cart suite 50 times with TZ=UTC".into(), kind: Some("safeguard".into()), started: Some("3".into()), ..Suggestion::default() },
        Suggestion { title: "Update CHANGELOG.md".into(), kind: Some("safeguard".into()), started: Some("4".into()), ..Suggestion::default() },
    ] }));
    v.conv.push(receipt);
}

// ---- Q5 ----------------------------------------------------------------------------------------

/// Settings > General with the Claude Duet-style Customize Project modal open (32 symbols × 10 OKLCH tints).
pub fn settings_icon(s: &mut UiState) {
    settings(s, SettingsTab::General);
    s.projects[0].icon = "glyph-terminal:teal".into();
    let slug = s.projects[0].slug.clone();
    let name = s.projects[0].name.clone();
    s.customize_project = Some(crate::state::CustomizeProjectModal {
        slug,
        name: rune::TextEdit::new(name),
        symbol: "terminal",
        color: "teal",
    });
}

/// The sidebar with projects carrying different icons, beside every row state: the open project
/// (selected, teal letter-mark), one never given an icon (the default), one working (the dither
/// field), one waiting on you (the attention dot), one with something unread, and a name with no
/// letter to draw (Loom's woven mark).
pub fn sidebar_icons(s: &mut UiState) {
    base(s);
    s.projects[0].icon = "letter-teal".into();
    let mut extra = |slug: &str, name: &str, icon: &str, goal: &str| {
        let mut p = project();
        p.slug = slug.into();
        p.name = name.into();
        p.icon = icon.into();
        p.goal = goal.into();
        p.repos.clear();
        s.projects.push(p);
    };
    extra("design-system", "Design system", "tile-weave", "Tokens, type scale and the button family.");
    extra("onboarding-emails", "Onboarding emails", "letter-amber", "");
    extra("roadmap-2026", "2026 roadmap", "tile-halo", "");
    extra("search-ranking", "Search ranking", "letter-rose", "");
    extra("docs-site", "Docs site", "tile-dusk", "");
    extra("kanji-notes", "\u{6f22}\u{5b57} notes", "", "Study notes for the JLPT N3.");
    let busy = |id: &str, title: &str, state: StateKind, reason: &str| {
        
        ProjectView { threads: vec![thread(id, title, state, reason, "", 120, 0)], ..ProjectView::default() }
    };
    s.views.insert("design-system".into(), busy("t-0001", "Button family", StateKind::Working, ""));
    s.views.insert("onboarding-emails".into(), busy("t-0001", "Day-three email", StateKind::WaitingOnYou, "Which discount code?"));
    let mut unread = busy("t-0001", "Synonym table", StateKind::ReadyForReview, "");
    unread.attention = true;
    s.views.insert("search-ranking".into(), unread);
    settle_field(s);
}

/// Sidebar project status lines: every priority tier shown together (permission waiting,
/// failed, 3 working · 1 ready for review, ready for review, done · 5 threads, paused with
/// goal, and a fresh project with no threads yet).
pub fn sidebar_status(s: &mut UiState) {
    base(s);
    s.inspector.set_open(false);
    // Project 0 (checkout-redesign): open permission request on t-0001 (computed on ThreadMeta.ask).
    let v0 = scene_view(s);
    let mut t1 = thread("t-0001", "Fix flaky test", StateKind::WaitingOnYou, "Needs permission: Bash", "", 120, 0);
    if let ThreadState::WaitingOnYou(Wait::Permission { ask, .. }) = &mut t1.state {
        *ask = "allow Bash to run make test".into();
    }
    v0.threads = vec![
        t1,
        thread("t-0002", "Add Apple Pay button", StateKind::Working, "", "", 60, 0),
    ];

    s.projects.drain(1..);
    let mut add = |slug: &str, name: &str, icon: &str, goal: &str, status: ProjectStatus, threads: Vec<ThreadMeta>, activity: Vec<loom_core::activity::ThreadActivity>| {
        let mut p = project();
        p.slug = slug.into();
        p.name = name.into();
        p.icon = icon.into();
        p.goal = goal.into();
        p.status = status;
        p.repos.clear();
        s.projects.push(p);
        if !threads.is_empty() || !activity.is_empty() {
            let v = ProjectView { threads, activity, ..ProjectView::default() };
            s.views.insert(slug.into(), v);
        }
    };
    add("webhook-sync", "Webhook sync", "letter-rose", "Keep retries idempotent.", ProjectStatus::Active, vec![
        thread("t-0001", "Retry dead-letter queue", StateKind::Failed, "Error: upstream 504", "", 300, 0),
    ], vec![]);
    add("audit-copy", "Audit copy", "letter-amber", "Align checkout strings across locales.", ProjectStatus::Active, vec![
        thread("t-0001", "Audit payment error copy", StateKind::Working, "", "", 1500, 0),
    ], vec![loom_core::activity::ThreadActivity { tid: "t-0001".into(), action: "working".into(), action_since: NOW - 1500, turn_started: NOW - 1500, last_event: NOW - 25 * 60, queued: 0, steps: None, wait: None, perm_review: None }]);
    add("onboarding", "Onboarding emails", "letter-green", "Rewrite day-one through day-seven emails.", ProjectStatus::Active, vec![
        thread("t-0001", "Welcome email copy", StateKind::ReadyForReview, "", "", 600, 1),
        thread("t-0002", "Day-three follow-up", StateKind::Working, "", "", 40, 0),
    ], vec![]);
    add("search-v2", "Search v2", "letter-indigo", "Migrate index to hybrid ranking.", ProjectStatus::Active, vec![
        thread("t-0001", "Tokenize CJK queries", StateKind::Working, "", "", 40, 0),
        thread("t-0002", "Tune BM25 weights", StateKind::Working, "", "", 80, 0),
        thread("t-0003", "Benchmark p99 latency", StateKind::Working, "", "", 120, 0),
    ], vec![]);
    let mut parked = thread("t-0001", "Nightly sweep", StateKind::WaitingOnYou, "", "", 60, 0);
    parked.state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: NOW - 60, resets_at: Some(NOW + 12 * 60), auto: true }));
    add("nightly", "Nightly jobs", "tile-dusk", "Run nightly verification suites.", ProjectStatus::Active, vec![parked], vec![]);
    add("q3-cleanup", "Q3 cleanup", "letter-slate", "Retire legacy billing flags.", ProjectStatus::Active, vec![
        thread("t-0001", "Remove flag A", StateKind::Resolved, "", "", 3000, 0),
        thread("t-0002", "Remove flag B", StateKind::Resolved, "", "", 2900, 0),
        thread("t-0003", "Remove flag C", StateKind::Resolved, "", "", 2800, 0),
        thread("t-0004", "Drop old column", StateKind::Resolved, "", "", 2700, 0),
        thread("t-0005", "Update docs", StateKind::Stopped, "", "", 2600, 0),
    ], vec![]);
    add("design-system", "Design system", "tile-weave", "Tokens, type scale and the button family.", ProjectStatus::Paused, vec![], vec![]);
    add("fresh-ideas", "Fresh ideas", "letter-teal", "", ProjectStatus::Active, vec![], vec![]);
    // The watchdog says Audit copy has made no progress for 25 minutes.
    if let Some(v) = s.views.get_mut("audit-copy") {
        v.stalls.insert("t-0001".into(), loom_core::stall::Stall { tid: "t-0001".into(), kind: loom_core::stall::StallKind::NoProgress, since: NOW - 25 * 60 });
    }
    settle_field(s);
}

/// A short list (six projects): one pinned, so "Pinned" heads the list with the Sort button at
/// its end. Six is under `sidebar::FILTER_FROM`, so no filter field shows.
pub fn sidebar_pinned(s: &mut UiState) {
    sidebar_icons(s);
    s.projects.retain(|p| !matches!(p.slug.as_str(), "roadmap-2026" | "docs-site"));
    s.pinned = vec!["search-ranking".into()];
}

/// A long list (fourteen projects, every status tier): two pinned on top, the filter field above
/// the list with the Sort button beside it, by name.
pub fn sidebar_many(s: &mut UiState) {
    sidebar_status(s);
    for (slug, name, icon, goal) in [
        ("api-gateway", "API gateway", "letter-indigo", "Rate limits per tenant."),
        ("mobile-release", "Mobile release 4.2", "tile-twill", "Ship the iOS and Android builds."),
        ("pricing-page", "Pricing page", "letter-green", "New tiers and the FAQ."),
        ("zh-locale", "\u{4e2d}\u{6587} locale", "letter-rose", "Translate onboarding into Chinese."),
        ("legacy-export", "Legacy export", "tile-halo", ""),
    ] {
        let mut p = project();
        p.slug = slug.into();
        p.name = name.into();
        p.icon = icon.into();
        p.goal = goal.into();
        p.repos.clear();
        p.created = NOW - 3_600 * (s.projects.len() as i64 + 1);
        s.projects.push(p);
    }
    s.pinned = vec!["webhook-sync".into(), "checkout-redesign".into()];
    settle_field(s);
}

/// `sidebar-many` with a filter that nothing matches: the words and Clear filter.
pub fn sidebar_filter_empty(s: &mut UiState) {
    sidebar_many(s);
    s.project_filter = TextEdit::new("zebra");
}

/// Slim 56 pt icon-only sidebar rail with vertical macOS traffic-light clearance.
pub fn sidebar_slim(s: &mut UiState) {
    sidebar_icons(s);
    s.set_sidebar_mode(loom_core::model::SidebarMode::Collapsed);
}

/// Fully hidden 0 pt sidebar (drag-to-close / Option+Cmd+Shift+B) with full toolbar inset.
pub fn sidebar_hidden(s: &mut UiState) {
    sidebar_icons(s);
    s.set_sidebar_mode(loom_core::model::SidebarMode::Hidden);
}

/// Loom Settings > General at the notifications: the test button, the permission macOS reports
/// (here turned off, with the way to System Settings), and what the test said in a build that
/// cannot post (the fixture is not the bundled app).
pub fn settings_notify(s: &mut UiState) {
    super::loom_settings(s, LoomTab::General);
    s.notify_test = Some(crate::notify::TestResult::Unavailable);
    s.notify_permission = Some(crate::notify::Permission::Denied);
    s.reveal = Some("settings-notify-result");
}

fn sample_advisor_findings() -> loom_core::advisor::AdvisorRecord {
    use loom_core::advisor::{AdvisorRecord, Category, Finding, ReviewStatus, Severity, Verdict};
    AdvisorRecord {
        rules: Vec::new(),
        head: REVIEW_HEAD.into(),
        base_oid: None,
        patch_id: None,
        status: ReviewStatus::Done,
        verdict: Verdict::Findings,
        provider: "pi".into(),
        model: "anthropic/claude-opus-5-5".into(),
        effort: "high".into(),
        started: NOW - 120,
        finished: NOW - 65,
        cost_usd: Some(0.24),
        escalated: 1,
        error: None,
        manual: false,
        findings: vec![
            Finding {
                severity: Severity::Major,
                category: Category::UnprovedSafeguard,
                location: "src/cart/total.ts:15".into(),
                title: "Rounding overflow on multi-currency discounts".into(),
                detail: "Percent discount multiplies floating-point subtotal before cent conversion; verified callers in checkout.ts pass fractional rates.".into(),
                escalate: true,
                safeguard: Some("Compute multi-currency discounts in integer cents before dividing".into()),
                check_id: Some(1),
            },
            Finding {
                severity: Severity::Minor,
                category: Category::Defect,
                location: "src/cart/total.ts:71".into(),
                title: "Zero-item cart allocates an unused array".into(),
                detail: "Advisory: early return on empty lineItems avoids one empty map allocation.".into(),
                escalate: false,
                safeguard: None,
                check_id: None,
            },
        ],
    }
}

/// Review page with an expanded Advisor receipt showing 2 findings (1 escalated into Safeguards as
/// Origin::Advisor, 1 advisory) and the on-demand Second opinion button.
pub fn review_advisor_findings(s: &mut UiState) {
    review(s);
    let v = scene_view(s);
    v.threads[0].git.head = Some(REVIEW_HEAD.into());
    v.checks.insert(
        "t-0001".into(),
        vec![safeguard(
            1,
            "Compute multi-currency discounts in integer cents before dividing",
            Origin::Advisor,
            Status::Open,
            None,
            Some("Major · unproved safeguard · src/cart/total.ts:15: Percent discount multiplies floating-point subtotal before cent conversion."),
        )],
    );
    v.advisors.insert("t-0001".into(), sample_advisor_findings());
    s.advisor_open.insert("review:t-0001".into());
    if let Some(r) = &mut s.review {
        r.advisor_step = Some(0);
    }
    s.sync_annotations();
}

/// Review page with a collapsed clean Advisor receipt ("Advisor reviewed diff: no issues found").
pub fn review_advisor_clean(s: &mut UiState) {
    use loom_core::advisor::{AdvisorRecord, ReviewStatus, Verdict};
    review_checks_done(s);
    let v = scene_view(s);
    v.advisors.insert(
        "t-0001".into(),
        AdvisorRecord {
            rules: Vec::new(),
            head: REVIEW_HEAD.into(),
            base_oid: None,
            patch_id: None,
            status: ReviewStatus::Done,
            verdict: Verdict::Clean,
            provider: "pi".into(),
            model: "anthropic/claude-opus-5-5".into(),
            effort: "high".into(),
            started: NOW - 90,
            finished: NOW - 40,
            cost_usd: Some(0.18),
            findings: Vec::new(),
            escalated: 0,
            error: None,
            manual: false,
        },
    );
}

/// Open thread with the calm collapsed Advisor receipt line under the thread strip.
pub fn thread_advisor_receipt(s: &mut UiState) {
    thread_safeguards_warn(s);
    let v = scene_view(s);
    v.advisors.insert("t-0001".into(), sample_advisor_findings());
}

fn curated_models_base(s: &mut UiState) {
    base(s);
    s.probes = vec![super::probe_pi_many()];
    let mut a = super::app_settings();
    super::hide_older_models(&mut a);
    s.app_settings = Some(a);
    s.projects[0].coordinator = Some(AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "high".into() });
    s.projects[0].advisor = Some(AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "high".into() });
    s.projects[0].advisor_review = Some(AdvisorReview::CrossModel);
    settle_field(s);
}

/// Coordinator composer with the scoped Model Picker popover open.
pub fn composer_model_deck(s: &mut UiState) {
    curated_models_base(s);
    s.open_menu = Some(crate::view::model_deck::COORD_MODEL_MENU.into());
}

/// Coordinator composer with the scoped 5-step Signal-Bar Effort popover open.
pub fn composer_effort_popover(s: &mut UiState) {
    curated_models_base(s);
    s.open_menu = Some(crate::view::model_deck::COORD_EFFORT_MENU.into());
}

/// Coordinator composer with the Project-wide Pre-land Advisor popover open.
pub fn composer_advisor_popover(s: &mut UiState) {
    curated_models_base(s);
    s.open_menu = Some(crate::view::model_deck::COORD_ADVISOR_MENU.into());
}

/// Coordinator composer with the Project usage & ranked per-thread token share popover open.
pub fn composer_usage_popover(s: &mut UiState) {
    curated_models_base(s);
    s.open_menu = Some(crate::view::model_deck::COORD_USAGE_MENU.into());
}

/// Open code thread where thread and Advisor share the same model under CrossModel: shows the
/// subtle warning Advisor · Same model chip and the Advisor popover with skip guidance + Run.
pub fn thread_advisor_same_model(s: &mut UiState) {
    curated_models_base(s);
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    v.threads[0].model = "anthropic/claude-opus-5-5".into();
    v.threads[0].effort = "medium".into();
    v.threads[0].state = ThreadState::ReadyForReview { why: String::new() };
    v.threads[0].git.ahead = 2;
    v.threads[0].git.head = Some(REVIEW_HEAD.into());
    s.open_menu = Some(crate::view::model_deck::THREAD_ADVISOR_MENU.into());
}

/// Open code thread while a pre-land Advisor review is actively running: Reviewing… accent chip
/// in the composer footer and running receipt under the thread strip.
pub fn thread_advisor_running(s: &mut UiState) {
    use loom_core::advisor::{AdvisorRecord, ReviewStatus, Verdict};
    curated_models_base(s);
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    v.threads[0].model = "anthropic/claude-sonnet-5-5".into();
    v.threads[0].effort = "medium".into();
    v.threads[0].state = ThreadState::ReadyForReview { why: String::new() };
    v.threads[0].git.ahead = 2;
    v.threads[0].git.head = Some(REVIEW_HEAD.into());
    v.advisors.insert(
        "t-0001".into(),
        AdvisorRecord {
            rules: Vec::new(),
            head: REVIEW_HEAD.into(),
            base_oid: None,
            patch_id: None,
            status: ReviewStatus::Running,
            verdict: Verdict::Clean,
            provider: "pi".into(),
            model: "anthropic/claude-opus-5-5".into(),
            effort: "high".into(),
            started: NOW - 18,
            finished: 0,
            cost_usd: None,
            findings: Vec::new(),
            escalated: 0,
            error: None,
            manual: false,
        },
    );
}

/// Option A Auto-pilot Coordinator scene: project Auto-pilot on (`Major+`, max 3 loops), two
/// actively shepherding code threads in `In progress` with calm stage suffixes, and the Floating
/// Auto-pilot popover open above `composer-autopilot`.
pub fn autopilot_popover(s: &mut UiState) {
    use loom_core::autopilot::{AutopilotAdvisorThreshold, AutopilotStage};
    curated_models_base(s);
    s.inspector.set_open(true);
    s.projects[0].autopilot = Some(true);
    s.projects[0].autopilot_advisor_threshold = Some(AutopilotAdvisorThreshold::MajorAndAbove);
    s.projects[0].autopilot_max_loops = Some(3);
    s.projects[0].pull_requests = Some(true);
    let v = scene_view(s);
    // Keep two actively shepherding code threads in In progress.
    if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0001") {
        t.state = ThreadState::Working;
        t.autopilot_state.record_dispatch(AutopilotStage::AddressingAdvisor, "adv-sig-1".into());
    }
    if let Some(t) = v.threads.iter_mut().find(|t| t.id == "t-0002") {
        t.state = ThreadState::ReadyForReview { why: String::new() };
        t.git.ahead = 2;
        t.git.head = Some(REVIEW_HEAD.into());
        t.autopilot_state.enter_hub_stage(AutopilotStage::RunningAdvisor);
    }
    v.threads.retain(|t| matches!(t.id.as_str(), "t-0001" | "t-0002"));
    s.open_menu = Some(crate::view::model_deck::COORD_AUTOPILOT_MENU.into());
    settle_field(s);
}

/// Option A Auto-pilot hard-boundary showcase: Waiting Amber `CircuitTripped` card in `Needs you`
/// (with Open thread / Retry 1 loop / Turn off for thread), Ready Green `ReadyToSign` card in
/// `Ready to land` with the rail's single Contrast `Sign & Merge PR #214` button, and an Indigo
/// shepherding row in `In progress`.
pub fn autopilot_tripped(s: &mut UiState) {
    use loom_core::autopilot::{AutopilotAdvisorThreshold, AutopilotStage};
    use loom_core::checks::{Check, Evidence, Origin, Seen, Status};
    use loom_core::pr::{Mergeable, PrState, PullRequest};
    curated_models_base(s);
    s.inspector.set_open(true);
    s.projects[0].autopilot = Some(true);
    s.projects[0].autopilot_advisor_threshold = Some(AutopilotAdvisorThreshold::MajorAndAbove);
    s.projects[0].autopilot_max_loops = Some(3);
    s.projects[0].pull_requests = Some(true);
    let v = scene_view(s);
    if let Some(t1) = v.threads.iter_mut().find(|t| t.id == "t-0001") {
        t1.title = "Fix Hub merge/outbox protocol bugs".into();
        t1.state = ThreadState::ReadyForReview { why: String::new() };
        t1.git.ahead = 2;
        t1.git.head = Some(REVIEW_HEAD.into());
        t1.pr = Some(PullRequest {
            comments: Vec::new(),
            number: 214, url: "https://github.com/derektraini/loom/pull/214".into(),
            state: PrState::Open, review: None, head: Some(REVIEW_HEAD.into()), checked: NOW - 30,
            mergeable: Some(Mergeable::Mergeable), base_ref: Some("main".into()), head_ref: None,
            failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0,
        });
        t1.autopilot_state.loops = 2;
        t1.autopilot_state.mark_ready(REVIEW_HEAD.into(), false);
    }
    let mut c1 = Check::new(1, "Zero auto-merge call path proven", Origin::Coordinator, NOW - 120);
    c1.status = Status::Verified;
    c1.evidence = Some(Evidence { text: "hub_autopilot 7/7 passed".into(), turn: 2, head: Some(REVIEW_HEAD.into()), seen: Seen::Ran, ..Evidence::default() });
    v.checks.insert("t-0001".into(), vec![c1]);
    if let Some(t2) = v.threads.iter_mut().find(|t| t.id == "t-0002") {
        t2.title = "Expand tear_hub_host to Pass 2".into();
        t2.state = ThreadState::ReadyForReview { why: String::new() };
        t2.git.ahead = 3;
        t2.git.head = Some("b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3".into());
        t2.autopilot_state.loops = 3;
        t2.autopilot_state.trip_circuit("Circuit breaker tripped: Advisor blocker at hub/threads.rs:2018 persisted across 2 consecutive fix turns.".into(), "blocker-sig".into());
    }
    if let Some(t3) = v.threads.iter_mut().find(|t| t.id == "t-0003") {
        t3.title = "Offload load_review off Hub loop".into();
        t3.state = ThreadState::Working;
        t3.git.ahead = 1;
        t3.autopilot_state.record_dispatch(AutopilotStage::VerifyingSafeguards, "sg-sig".into());
    }
    v.threads.retain(|t| matches!(t.id.as_str(), "t-0001" | "t-0002" | "t-0003"));
    settle_field(s);
}

/// Open code thread actively shepherding under Auto-pilot, with the `thread-autopilot` strip chip
/// and its per-thread override/pause popover open.
pub fn autopilot_thread(s: &mut UiState) {
    use loom_core::autopilot::{AutopilotAdvisorThreshold, AutopilotStage};
    curated_models_base(s);
    s.inspector.set_open(true);
    s.projects[0].autopilot = Some(true);
    s.projects[0].autopilot_advisor_threshold = Some(AutopilotAdvisorThreshold::MajorAndAbove);
    s.projects[0].autopilot_max_loops = Some(3);
    s.open_thread = Some("t-0001".into());
    let v = scene_view(s);
    if let Some(t1) = v.threads.iter_mut().find(|t| t.id == "t-0001") {
        t1.state = ThreadState::Working;
        t1.git.ahead = 2;
        t1.git.head = Some(REVIEW_HEAD.into());
        t1.autopilot_state.record_dispatch(AutopilotStage::AddressingAdvisor, "adv-sig-1".into());
    }
    s.open_menu = Some(crate::view::thread::details_menu_key("t-0001"));
    settle_field(s);
}

/// 12-item worst-case crowded thread toolbar + 40 pt Quiet Core strip: 4-letter project name
/// `"loom"` with unread dot, long thread title, `Working`, unsettled Safeguards, tripped
/// Auto-pilot, CI-failing PR, blocking Stack hold, active Steps, 3 listening ports, `Back to
/// research`, Quiet reports, Branch, `Details +3`, `Review`, and `⋯`.
pub fn thread_header_crowded(s: &mut UiState) {
    use loom_core::autopilot::AutopilotStage;
    use loom_core::pr::{Mergeable, PrState, PullRequest};
    thread_safeguards_warn(s);
    s.inspector.set_open(true);
    (s.projects[0].name, s.projects[0].autopilot, s.projects[0].autopilot_max_loops) = ("loom".into(), Some(true), Some(3));
    let slug = s.current.clone().unwrap_or_default();
    let replies = s.view().map_or(0, |v| v.conv.iter().filter(|e| matches!(e.body, ConvBody::Coordinator { .. })).count());
    s.conv_seen.insert(slug.clone(), replies.saturating_sub(1));
    let todos: Vec<_> = (1..=5).map(|i| {
        let status = if i <= 2 { "completed" } else if i == 3 { "in_progress" } else { "pending" };
        serde_json::json!({"content": format!("Step {i}"), "activeForm": format!("Running step {i}"), "status": status})
    }).collect();
    let mut list = loom_core::steps::TaskList::default();
    list.apply("TodoWrite", &serde_json::json!({"todos": todos}), NOW - 15);
    let v = scene_view(s);
    if let Some(t1) = v.threads.iter_mut().find(|t| t.id == "t-0001") {
        t1.title = "Deduplicate repeated Coordinator copy around composer".into();
        t1.state = ThreadState::Working;
        t1.quiet = true;
        t1.spawned_from = Some("t-0002".into());
        (t1.git.ahead, t1.git.head, t1.steps) = (2, Some(REVIEW_HEAD.into()), Some(list));
        t1.autopilot_state.stage = AutopilotStage::CircuitTripped;
        t1.autopilot_state.loops = 3;
        t1.autopilot_state.reason = Some("Paused after 3 verification retries.".into());
        t1.after = vec![loom_core::model::AfterLink {
            on: "t-0002".into(),
            title: "Add Apple Pay button to cart".into(),
            branch: Some("loom/storefront/t-0002-apple-pay".into()),
            source: loom_core::model::LinkSource::Base,
            added: NOW - 300,
        }];
        t1.pr = Some(PullRequest {
            comments: Vec::new(),
            number: 388,
            url: "https://github.com/derektraini/loom/pull/388".into(),
            state: PrState::Open,
            review: None,
            head: Some("oldhead0000000000".into()),
            checked: NOW - 60,
            mergeable: Some(Mergeable::Mergeable),
            base_ref: Some("main".into()),
            head_ref: None,
            failing_checks: vec!["clippy".into()],
            pending_checks: Vec::new(),
            passed_checks: 4,
            unresolved_threads: 0,
        });
    }
    let scope = crate::ports::thread_scope_key(&slug, "t-0001");
    s.ports.ports_by_scope.insert(
        scope,
        vec![
            loom_core::procs::ListeningPort { port: 3010, pid: 48210, start_time: Some((1_796_000_000, 1)), process: "node".into(), label: Some("Web".into()), from_terminal: true },
            loom_core::procs::ListeningPort { port: 8081, pid: 48211, start_time: Some((1_796_000_001, 1)), process: "storybook".into(), label: None, from_terminal: false },
            loom_core::procs::ListeningPort { port: 9229, pid: 48212, start_time: Some((1_796_000_002, 1)), process: "inspector".into(), label: None, from_terminal: false },
        ],
    );
    settle_field(s);
}
