//! The Coordinator board and outcome lines (t-0063 v1, thread A).

use super::*;
use loom_core::checks::{Check, CheckSource, Evidence, Origin, Seen, Status};
use loom_core::comments::DiffComment;
use loom_core::hub::UiEvent;
use loom_core::pr::{PrState, PullRequest};

const SLUG: &str = "checkout-redesign";

fn glance(done: usize, total: usize, step: &str) -> Option<loom_core::steps::Glance> {
    Some(loom_core::steps::Glance { done, total, step: Some(step.into()) })
}

fn outcome(n: u64, tid: &str, title: &str, status: OutcomeStatus, facts: &str) -> ConvEntry {
    conv(n, ConvBody::Outcome(Outcome { text: facts.into(), thread: tid.into(), title: title.into(), status, told: Vec::new() }))
}

fn told(to: &str, text: &str) -> loom_core::report::ThreadMessage {
    loom_core::report::ThreadMessage { to: to.into(), text: text.into(), wait: false }
}

/// The demo conversation with nothing else in progress: every thread at rest but the first.
fn quiet(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    for t in v.threads.iter_mut().filter(|t| matches!(t.state, ThreadState::Working | ThreadState::Queued { .. })) {
        t.state = StateKind::Idle.into();
    }
    v.activity.clear();
}

/// One working thread on a task-list step.
pub(super) fn board_progress_1(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    v.threads.retain(|t| t.id != "t-0004");
    v.activity[0].steps = glance(1, 4, "Wiring the button");
}

/// Four rows, one of each kind that needs no amber but one: a step, a queued thread, a
/// mid-turn permission, and a park that resumes by itself. Outcome lines sit above the board.
pub(super) fn board_progress(s: &mut UiState) {
    base(s);
    let v = scene_view(s);
    v.activity[0].steps = glance(1, 4, "Wiring the button");
    v.conv.push(outcome(8, "t-0001", "Fix flaky checkout total test", OutcomeStatus::Ready, "+2 commits · 14m"));
    v.conv.push(outcome(9, "t-0005", "Summarize last quarter's checkout incidents", OutcomeStatus::Done, "wrote incidents-q3.md"));
    v.threads.push(thread("t-0007", "Rotate the staging Stripe webhook secret", StateKind::WaitingOnYou, "Needs permission: Bash", "", 40, 0));
    v.activity.push(act("t-0007", "asking to run Bash", 300, 40));
    let mut parked = thread("t-0008", "Migrate the remaining cart unit tests to Vitest", StateKind::WaitingOnYou, "Usage limit", "", 600, 1);
    parked.state = ThreadState::WaitingOnYou(Wait::Limit(LimitPark { since: NOW - 600, resets_at: Some(NOW + 1_800), auto: true }));
    v.threads.push(parked);
}

/// Outcome lines of every kind, grouped where they are adjacent, with what each turn told
/// another thread, a coordinator report between two runs, and a removed thread's line.
pub(super) fn outcome_lines(s: &mut UiState) {
    quiet(s);
    let v = scene_view(s);
    v.conv.retain(|e| e.n <= 4);
    let mut ready = outcome(5, "t-0001", "Fix flaky checkout total test", OutcomeStatus::Ready, "+2 commits · 14m · 1 skipped test");
    if let ConvBody::Outcome(o) = &mut ready.body {
        o.told = vec![told("t-0002", "Rebase after the cart total fix lands: total.ts changed under you.")];
    }
    v.conv.push(ready);
    v.conv.push(outcome(6, "t-0005", "Summarize last quarter's checkout incidents", OutcomeStatus::Done, "wrote incidents-q3.md"));
    v.conv.push(outcome(7, "t-0003", "Audit payment error copy", OutcomeStatus::Waiting, "asks: Which locale list should I use: the 12 launch locales or all 31?"));
    v.conv.push(conv(8, ConvBody::Coordinator { turn: 0, event: "thread_reports".into(), ui: Vec::new(), text: String::from("The rounding fix is ready; 50 of 50 runs pass. **Audit payment error copy** needs your locale list.") }));
    v.conv.push(outcome(9, "t-0002", "Add Apple Pay button to cart", OutcomeStatus::Failed, "anthropic hit a rate limit (error 429)"));
    v.conv.push(outcome(10, "t-0004", "Migrate cart to new price API", OutcomeStatus::Stopped, ""));
    let mut long = outcome(11, "t-0009", "Investigate why PaymentMethodSelector loses focus after the Apple Pay sheet closes", OutcomeStatus::Parked, "resumes 3:40 PM");
    if let ConvBody::Outcome(o) = &mut long.body {
        o.told = vec![told("t-0002", "The focus bug is in ApplePayButton's dismissal handler, not in the selector; I have not changed it, so pick it up from there when you resume and keep the tab order test I added in PaymentSheet.test.tsx."), told("t-0004", "No change for you.")];
    }
    v.conv.push(long);
    v.conv.push(outcome(12, "t-0042", "Bump stripe-js to 9.3", OutcomeStatus::Done, ""));
    v.threads.push(thread("t-0009", "Investigate why PaymentMethodSelector loses focus after the Apple Pay sheet closes", StateKind::WaitingOnYou, "", "", 60, 0));
}

/// 5 adjacent settled (Done) outcomes fold into one compact '5 threads' disclosure while
/// Failed, 3 adjacent Done, Ready for review, and Waiting on you stay visible above a report.
pub(super) fn outcome_lines_folded(s: &mut UiState) {
    quiet(s);
    let v = scene_view(s);
    v.conv.retain(|e| e.n <= 4);
    for (n, tid, title, facts) in [(10, "t-0010", "Compact book icon for Prompts button", "wrote composer.rs"), (11, "t-0011", "Fix scroll edge fade on narrow panes", "wrote scroll.rs"), (12, "t-0012", "Tighten sidebar project row rail alignment", "wrote sidebar.rs"), (13, "t-0013", "Trim duplicate Auto-pilot escalation prefix", "wrote queue.rs"), (14, "t-0014", "Update CHANGELOG for v0.13.0", "wrote CHANGELOG.md")] {
        v.threads.push(thread(tid, title, StateKind::Resolved, "Merged", "", 600, 0));
        v.conv.push(outcome(n, tid, title, OutcomeStatus::Done, facts));
    }
    for e in [outcome(15, "t-0002", "Add Apple Pay button to cart", OutcomeStatus::Failed, "anthropic hit a rate limit (error 429)"), outcome(16, "t-0005", "Summarize last quarter's checkout incidents", OutcomeStatus::Done, "wrote incidents-q3.md"), outcome(17, "t-0042", "Bump stripe-js to 9.3", OutcomeStatus::Done, ""), outcome(18, "t-0043", "Clean up stale test snapshot fixtures", OutcomeStatus::Done, "3 files removed"), outcome(19, "t-0001", "Fix flaky checkout total test", OutcomeStatus::Ready, "+2 commits · 14m"), outcome(20, "t-0003", "Audit payment error copy", OutcomeStatus::Waiting, "asks: Which locale list should I use?"), conv(21, ConvBody::Coordinator { turn: 0, event: "thread_reports".into(), ui: Vec::new(), text: String::from("Five settled threads folded cleanly; **Add Apple Pay button to cart** needs a retry.") })] {
        v.conv.push(e);
    }
}

pub(super) fn outcome_lines_folded_open(s: &mut UiState) { outcome_lines_folded(s); s.open_menu = Some("outcomes-fold:10".into()); }

/// A turn ends while the board shows its row (a `--script` or `--at` scene): at 1.0 s the
/// thread is ready for review, and at 1.3 s its outcome line arrives. The row stays until its
/// line lands, then flies into it.
pub(super) fn board_turn_end(s: &mut UiState) {
    board_progress_1(s);
    let v = scene_view(s);
    let mut threads = v.threads.clone();
    if let Some(t) = threads.iter_mut().find(|t| t.id == "t-0002") {
        t.state = StateKind::ReadyForReview.into();
        t.git.ahead = 2;
    }
    let n = v.conv.last().map_or(1, |e| e.n + 1);
    s.scene_events = vec![
        (1.0, UiEvent::Threads { slug: SLUG.into(), threads }),
        (1.0, UiEvent::Activity { slug: SLUG.into(), items: vec![] }),
        (1.3, UiEvent::ConvEntry { slug: SLUG.into(), entry: outcome(n, "t-0002", "Add Apple Pay button to cart", OutcomeStatus::Ready, "+2 commits · 3m") }),
    ];
}

// ---- Ready to land (t-0067): rows collapsed, and one opened in place ----

fn check(id: u64, text: &str, done: bool) -> Check {
    let mut c = Check::new(id, text, Origin::Coordinator, NOW - 3_000 + id as i64 * 60);
    if done {
        c.status = Status::Verified;
        c.evidence = Some(Evidence { text: "Verified on branch".into(), turn: 2, head: Some(REVIEW_HEAD.into()), seen: Seen::Ran, ..Evidence::default() });
    }
    c
}

fn comment(id: u64, path: &str, line: u32, text: &str, sent: bool) -> DiffComment {
    DiffComment { id, path: path.into(), side: loom_core::comments::Side::New, line, end_line: line, line_text: String::new(), text: text.into(), state: loom_core::comments::CommentState::Open, created: NOW - 1_200, sent: sent.then_some(NOW - 600) }
}

fn pr(number: u64, state: PrState, review: Option<&str>) -> PullRequest {
    PullRequest { comments: Vec::new(), number, url: format!("https://github.example.com/acme/storefront/pull/{number}"), state, review: review.map(str::to_owned), head: None, checked: NOW - 180, mergeable: None, base_ref: None, head_ref: None, failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0 }
}

/// Two threads ready to land in the right rail, on a project that opens pull requests: one
/// with every gate green (Land enabled), one with unsettled safeguards, a skipped test and
/// open comments (Land disabled by hard Safeguards gate D1).
pub fn board_ready(s: &mut UiState) {
    base(s);
    s.inspector.set_open(true);
    let slug = s.current.clone().unwrap_or_default();
    if let Some(p) = s.projects.iter_mut().find(|p| p.slug == slug) {
        p.pull_requests = Some(true);
    }
    let v = scene_view(s);
    // Fix flaky checkout total test: PR open and approved, safeguards verified at head.
    v.threads[0].pr = Some(pr(131, PrState::Open, Some("Approved")));
    v.threads[0].git.head = Some(REVIEW_HEAD.into());
    v.checks.insert("t-0001".into(), vec![check(1, "Run the cart suite 50 times with TZ=UTC", true), check(2, "Update CHANGELOG.md", true)]);
    // Sort, filter and pin projects: never pushed, safeguards open, a skipped test, comments.
    let mut t7 = thread("t-0007", "Sort, filter and pin projects in the sidebar", StateKind::ReadyForReview, "", "Added sort, filter and pin to the sidebar; pinned rows keep tree order.", 120, 3);
    t7.git.head = Some(REVIEW_HEAD.into());
    t7.silenced_tests = vec!["src/sidebar/sort.test.ts: it.skip('keeps pinned rows first', () => {".into()];
    v.threads.push(t7);
    v.checks.insert(
        "t-0007".into(),
        vec![
            Check {
                source: Some(CheckSource { thread: "t-0007".into(), path: "src/sidebar/sort.ts".into(), side: loom_core::comments::Side::New, line: 15, end_line: 16, line_text: "  rows.sort(byTitle);".into(), comment: 1 }),
                origin: Origin::Comment,
                ..check(1, "Keep pinned rows in tree order, not by title", false)
            },
            Check {
                origin: Origin::Agent,
                why: Some("pinned rows must stay announced in tree order".into()),
                status: Status::NeedsYou,
                evidence: Some(Evidence { text: "Needs a quick VoiceOver pass on macOS; no screen reader here".into(), turn: 2, head: Some(REVIEW_HEAD.into()), seen: Seen::NotACommand, ..Evidence::default() }),
                ..check(2, "Verify pinned-row order in VoiceOver", false)
            },
            Check {
                evidence: Some(Evidence { text: "CHANGELOG.md:18 documents sidebar sort, filter, and pin".into(), turn: 2, head: Some(REVIEW_HEAD.into()), seen: Seen::NotACommand, ..Evidence::default() }),
                ..check(3, "Update CHANGELOG.md", true)
            },
        ],
    );
    v.comments.insert("t-0007".into(), vec![comment(1, "src/sidebar/sort.ts", 15, "Pinned rows should keep their tree order.", false), comment(2, "src/sidebar/filter.ts", 42, "Debounce the filter field.", false)]);
}

/// The second row opened in place: its merge checks to tick, its skipped test, its comments.
pub fn board_ready_expanded(s: &mut UiState) {
    board_ready(s);
    s.board.open = Some("t-0007".into());
}

/// The same board at the end of a long conversation, so the transcript scrolls and the board
/// sits at its bottom, over the composer.
pub fn board_ready_long(s: &mut UiState) {
    board_ready(s);
    let v = scene_view(s);
    let start = v.conv.last().map_or(0, |e| e.n) + 1;
    for i in 0..24 {
        let n = start + i;
        let text = if i % 2 == 0 { "Where do things stand?" } else { "Fix flaky checkout total test is ready to land, and Sort, filter and pin projects in the sidebar waits for two merge checks. Nothing else needs you." };
        v.conv.push(if i % 2 == 0 { you(n, text) } else { reply(n, text) });
    }
}

/// Option A full showcase: clean Coordinator transcript directly above the braided multi-thread
/// composer Strand, paired with the right rail's Needs you, Ready to land (with After-chain
/// indentation, Land/Review buttons, and expanded Details drawer), and unfolded In progress
/// (including a peer-waiting thread with inline Stop waiting).
pub fn ready_chain(s: &mut UiState) {
    board_ready(s);
    let v = scene_view(s);
    v.activity[0].steps = glance(2, 4, "Wiring the Apple Pay button");
    v.conv.push(outcome(8, "t-0001", "Fix flaky checkout total test", OutcomeStatus::Ready, "+2 commits · 14m"));
    // Make t-0007 held After t-0001 so After-chain indentation + Remove link are exercised.
    if let Some(t7) = v.threads.iter_mut().find(|t| t.id == "t-0007") {
        t7.after.push(loom_core::model::AfterLink {
            on: "t-0001".into(),
            title: "Fix flaky checkout total test".into(),
            branch: None,
            source: loom_core::model::LinkSource::Coordinator,
            added: NOW - 600,
        });
    }
    // Add a peer-waiting thread so In progress shows the chain icon + inline Stop waiting.
    let mut t8 = thread("t-0008", "Update checkout receipt analytics", StateKind::ReadyForReview, "", "Added receipt event properties; waiting on Apple Pay button shape.", 240, 1);
    t8.git.head = Some(REVIEW_HEAD.into());
    t8.waits.push(loom_core::model::PeerWait {
        on: "t-0002".into(),
        title: "Add Apple Pay button to cart".into(),
        since: NOW - 300,
        on_turns: 1,
    });
    v.threads.push(t8);
    s.board.open = Some("t-0007".into());
}

/// Three-layer PR stack (`1/3`, `2/3`, `3/3`) in the right rail `Ready to land` with compact
/// stack position chips and the stack verdict expanded inside `board::details` on layer `2/3`.
pub fn ready_stack(s: &mut UiState) {
    board_ready(s);
    let v = scene_view(s);
    // Layer 1/3: root PR #131, approved & all safeguards verified.
    v.threads[0].title = "Auth schema migration".into();
    v.threads[0].workspace = Workspace::Worktree {
        repo: "storefront".into(),
        branch: "loom/storefront/t-0001-auth-schema".into(),
        base: "main".into(),
        base_oid: Some(REVIEW_HEAD.into()),
    };
    let mut p1 = pr(131, PrState::Open, Some("Approved"));
    p1.base_ref = Some("main".into());
    p1.head_ref = Some("loom/storefront/t-0001-auth-schema".into());
    v.threads[0].pr = Some(p1);

    // Layer 2/3: stacked PR #132 after layer 1/3, own safeguards clear but held until 1/3 lands.
    if let Some(t7) = v.threads.iter_mut().find(|t| t.id == "t-0007") {
        t7.title = "Token issuer service".into();
        t7.workspace = Workspace::Worktree {
            repo: "storefront".into(),
            branch: "loom/storefront/t-0007-token-issuer".into(),
            base: "loom/storefront/t-0001-auth-schema".into(),
            base_oid: Some(REVIEW_HEAD.into()),
        };
        t7.silenced_tests.clear();
        let mut p2 = pr(132, PrState::Open, Some("Approved"));
        p2.base_ref = Some("loom/storefront/t-0001-auth-schema".into());
        p2.head_ref = Some("loom/storefront/t-0007-token-issuer".into());
        t7.pr = Some(p2);
        t7.after = vec![loom_core::model::AfterLink {
            on: "t-0001".into(),
            title: "Auth schema migration".into(),
            branch: Some("loom/storefront/t-0001-auth-schema".into()),
            source: loom_core::model::LinkSource::Base,
            added: NOW - 600,
        }];
    }
    v.checks.insert("t-0007".into(), vec![check(1, "Unit tests pass for RS256 rotation", true)]);
    v.comments.remove("t-0007");

    // Layer 3/3: stacked PR #133 after layer 2/3 with 1 unverified safeguard.
    let mut t8 = thread("t-0008", "Login endpoint wiring", StateKind::ReadyForReview, "", "Wired login route to token issuer.", 60, 2);
    t8.git.head = Some(REVIEW_HEAD.into());
    t8.workspace = Workspace::Worktree {
        repo: "storefront".into(),
        branch: "loom/storefront/t-0008-login-route".into(),
        base: "loom/storefront/t-0007-token-issuer".into(),
        base_oid: Some(REVIEW_HEAD.into()),
    };
    let mut p3 = pr(133, PrState::Open, Some("Review required"));
    p3.base_ref = Some("loom/storefront/t-0007-token-issuer".into());
    p3.head_ref = Some("loom/storefront/t-0008-login-route".into());
    t8.pr = Some(p3);
    t8.after = vec![loom_core::model::AfterLink {
        on: "t-0007".into(),
        title: "Token issuer service".into(),
        branch: Some("loom/storefront/t-0007-token-issuer".into()),
        source: loom_core::model::LinkSource::Base,
        added: NOW - 300,
    }];
    v.threads.push(t8);
    v.checks.insert("t-0008".into(), vec![check(1, "Verify end-to-end login flow", false)]);
    s.board.open = Some("t-0007".into());
}

/// Thread view for layer `2/3` of a PR stack with the `Stack 2/3` Floating popover open.
pub fn thread_stack_popover(s: &mut UiState) {
    ready_stack(s);
    s.open_thread = Some("t-0007".into());
    if let Some(v) = s.view_mut() {
        v.transcripts.insert("t-0007".into(), vec![
            user(1, "Implement the RS256 token issuer on top of the auth schema migration.", Delivery::Sent),
            said(2, "Implemented the token issuer service with key rotation and added full unit coverage. Ready for review once PR #131 lands."),
        ]);
    }
    s.open_menu = Some(crate::view::thread::details_menu_key("t-0007"));
}

/// Review view for layer `2/3` of a PR stack: `2/3` chip beside `PR #132`, stack verdict inside
/// `after_banner`, and `Merge PR #132` disabled until `1/3` lands.
pub fn review_pr_stack(s: &mut UiState) {
    ready_stack(s);
    s.open_thread = Some("t-0007".into());
    s.screen = Screen::Review;
    s.review = Some(Review {
        tid: "t-0007".into(),
        merge_cmd: "git merge --no-ff loom/storefront/t-0007-token-issuer".into(),
        ..Review::default()
    });
    s.diff = rune_kit::diff::DiffState::new(rune_kit::diff::parse(DIFF));
    s.diff.set_wrap(true);
}

/// Coordinator Land Queue & Overlap Map: 3 Land-ready PRs where 2 overlap on `queue.rs`,
/// with opt-in "Land in order" active and shared files disclosed.
pub fn land_queue(s: &mut UiState) {
    board_ready(s);
    if let Some(p) = s.projects.iter_mut().find(|p| p.slug == SLUG) {
        p.land_in_order = true;
    }
    let v = scene_view(s);
    let plan = loom_core::land_queue::compute(&[
        loom_core::land_queue::LandQueueCandidate {
            tid: "t-0001".into(),
            title: "Fix flaky checkout total test".into(),
            repo: "storefront".into(),
            base: "main".into(),
            created: NOW - 900,
            pr_number: Some(141),
            conflicting: false,
            dirty: false,
            after: Vec::new(),
            files: vec!["src/cart/total.ts".into()],
        },
        loom_core::land_queue::LandQueueCandidate {
            tid: "t-0002".into(),
            title: "Add Apple Pay button to cart".into(),
            repo: "storefront".into(),
            base: "main".into(),
            created: NOW - 600,
            pr_number: Some(142),
            conflicting: true,
            dirty: false,
            after: Vec::new(),
            files: vec!["src/cart/total.ts".into(), "src/cart/ApplePayButton.tsx".into()],
        },
        loom_core::land_queue::LandQueueCandidate {
            tid: "t-0006".into(),
            title: "Cache currency formatter instances".into(),
            repo: "storefront".into(),
            base: "main".into(),
            created: NOW - 300,
            pr_number: Some(143),
            conflicting: false,
            dirty: false,
            after: Vec::new(),
            files: vec!["src/i18n/currency.ts".into()],
        },
    ]);
    v.land_queue = plan;
    s.board.land_queue_files_open = true;
}
