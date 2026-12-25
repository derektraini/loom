//! Phase 2 interactive feature-discovery onboarding: disposable Tour sandbox
//! (`is_tour: true`, 0 tokens, zero real git/pi side effects) and the 8 core feature steps.

use crate::activity::ThreadActivity;
use crate::advisor::{AdvisorRecord, Category, Finding, ReviewStatus, Severity, Verdict};
use crate::checks::{Check, Evidence, Origin, Seen, Status};
use crate::checkpoint::{Checkpoint, CheckpointKind};
use crate::comments::{CommentState, DiffComment, Side};
use crate::model::*;
use crate::pr::{Mergeable, PrNoticeState, PrState, PullRequest};
use crate::report::{Choice, ReportStatus};
use std::collections::{BTreeMap, BTreeSet};

/// Reserved slug containing underscores that `slugify()` can never emit for real projects.
pub const TOUR_SLUG: &str = "__loom_tour__";
pub const TOUR_NAME: &str = "Tour: Checkout API";
pub const TOUR_PILL: &str = "Tour sandbox · 0 tokens";
pub const THREAD_RATE_LIMIT: &str = "t-0001";
pub const THREAD_TOKEN_AUDIT: &str = "t-0002";
pub const TOUR_HEAD: &str = "a94f2c10e8b34d5678901234567890abcdef1234";
pub const PREFILL_GOAL: &str = "Add rate-limit middleware to the checkout API and audit token expiry edge cases in parallel.";
pub const DECISION_ITEM_N: u64 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TourSurface { Coordinator, Thread(&'static str), Review(&'static str) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TourStep { pub id: &'static str, pub short: &'static str, pub title: &'static str, pub prompt: &'static str, pub surface: TourSurface }

pub const STEPS: [TourStep; 8] = [
    TourStep { id: "coordinator", short: "Coordinator", title: "Coordinator routing", prompt: "Press Send on the pre-filled goal to watch the Coordinator route parallel threads.", surface: TourSurface::Coordinator },
    TourStep { id: "worktrees", short: "Parallel Threads", title: "Parallel worktree threads", prompt: "Two threads run in isolated worktrees. Inspect the Activity Rail and live Strand.", surface: TourSurface::Thread(THREAD_RATE_LIMIT) },
    TourStep { id: "triage", short: "Away & Triage", title: "Away Summary & Needs-you rail", prompt: "Review the Away Summary, then answer the Needs-you card on the right.", surface: TourSurface::Coordinator },
    TourStep { id: "safeguards", short: "Safeguards", title: "Safeguards & Advisor", prompt: "Pre-land Advisor escalated a risk. Confirm or verify the open Safeguard to unblock Land.", surface: TourSurface::Thread(THREAD_RATE_LIMIT) },
    TourStep { id: "review", short: "Review & Land", title: "3-pane Review & Land", prompt: "Inspect the diff with the right rail live, peek at Checkpoints, then Merge PR #42.", surface: TourSurface::Review(THREAD_RATE_LIMIT) },
    TourStep { id: "memory", short: "Memory & Overview", title: "Project Memory & Overview", prompt: "Click Plan or Files in the right-rail footer (or ⌘; › General › Memory) to inspect path-scoped Project Memory.", surface: TourSurface::Coordinator },
    TourStep { id: "terminal", short: "Terminal (⌘J)", title: "⌘J Terminal & runnable prose", prompt: "Press Run on the routine command or Stage on the risky command to test the ⌘J terminal.", surface: TourSurface::Coordinator },
    TourStep { id: "skills", short: "Skills & Cite", title: "Skills & Cite", prompt: "Type / in the composer for Skills, or select agent prose to attach a floating Cite note.", surface: TourSurface::Coordinator },
];

pub const TOUR_DIFF: &str = "\
diff --git a/crates/api/src/middleware/rate_limit.rs b/crates/api/src/middleware/rate_limit.rs
index 3f1a2bc..a94f2c1 100644
--- a/crates/api/src/middleware/rate_limit.rs
+++ b/crates/api/src/middleware/rate_limit.rs
@@ -39,8 +39,10 @@ use std::time::{Duration, Instant};
 pub struct RateLimiter {
-    buckets: HashMap<ApiKey, Bucket>,
+    /// Bounded LRU prevents unbounded memory growth under key churn.
+    buckets: LruCache<ApiKey, Bucket>,
+    window_secs: u64,
 }
 
 impl RateLimiter {
     pub fn check(&mut self, key: &ApiKey) -> Result<(), Duration> {
-        let b = self.buckets.entry(key.clone()).or_insert_with(Bucket::new);
+        let b = self.buckets.get_or_insert_mut(key.clone(), || Bucket::new(self.window_secs));
         b.take_token(Instant::now())
     }
 }
";

pub const TOUR_PLAN: &str = "## Goal\n\nHarden the checkout API with per-key rate limiting and clean token expiry handling.\n\n## To do\n\n- [ ] Add rate-limit middleware to checkout API with 429 Retry-After headers. (@t-0001)\n- [ ] Audit token expiry edge cases and clock-skew refresh races. (@t-0002)\n\n## Decisions\n\n- Use bounded in-memory LRU (10,000 keys) so checkout p99 stays under 120 ms.\n- Always include Retry-After on HTTP 429 responses.\n";

pub const TOUR_MEMORY_INDEX: &str = "# Project memory\n\n- [Use bounded LRU for rate-limit buckets](decisions.md#bounded-lru) · paths: `crates/api/src/middleware/**` (rejected: Redis sidecar)\n- [Checkout p99 latency under 120 ms](requirements.md#p99-budget) · paths: `crates/api/**`\n- [Always include Retry-After on HTTP 429](preferences.md#retry-after) · paths: `crates/api/**`\n";

pub const TOUR_TERMINAL_BANNER: &[u8] = b"\x1b[2m# Tour sandbox terminal (simulated, 0 side effects)\x1b[0m\r\n\x1b[36m~/tour/checkout-api\x1b[0m \x1b[35mfeat/rate-limit-middleware\x1b[0m\r\n$ git status -sb\r\n\x1b[32m## feat/rate-limit-middleware...origin/main\x1b[0m\r\n M crates/api/src/middleware/rate_limit.rs\r\n$ ";

#[derive(Clone, Debug)]
pub struct TourSim {
    pub step: usize,
    pub coord_sent: bool,
    pub needs_choice: Option<usize>,
    pub landed: bool,
    pub checks: Vec<Check>,
    pub comments: Vec<DiffComment>,
    pub next_check_id: u64,
    pub next_comment_id: u64,
    pub extra_conv: Vec<ConvEntry>,
    pub memory_files: BTreeMap<String, String>,
}

impl Default for TourSim {
    fn default() -> Self { Self::new(crate::now()) }
}

impl TourSim {
    pub fn new(now: i64) -> Self {
        let checks = vec![
            Check {
                id: 1, text: "Unit tests cover burst limit & Retry-After header".into(), created: now - 420, origin: Origin::Agent,
                why: Some("Prove HTTP 429 behavior under burst load".into()), status: Status::Verified,
                evidence: Some(Evidence { text: "cargo test -p checkout-api rate_limit → 18 passed, 0 failed".into(), turn: 3, head: Some(TOUR_HEAD.into()), seen: Seen::Ran, ..Evidence::default() }),
                source: None, updated: now - 180,
            },
            Check {
                id: 2, text: "Bounded map eviction prevents unbounded memory growth".into(), created: now - 150, origin: Origin::Advisor,
                why: Some("Pre-land Advisor flagged unbounded HashMap<ApiKey, Bucket>".into()), status: Status::NeedsYou,
                evidence: Some(Evidence { text: "Confirm 10,000-key LRU eviction cap in crates/api/src/middleware/rate_limit.rs:42".into(), turn: 3, head: Some(TOUR_HEAD.into()), seen: Seen::NotACommand, ..Evidence::default() }),
                source: None, updated: now - 150,
            },
        ];
        let memory_files = BTreeMap::from([
            ("decisions.md".into(), "# Decisions\n\n## Use bounded LRU for rate-limit buckets\n- paths: `crates/api/src/middleware/**`\n- rejected: Redis sidecar\n".into()),
            ("requirements.md".into(), "# Requirements\n\n## Checkout p99 latency under 120 ms\n- paths: `crates/api/**` (2.4 KB / 8 KB worker brief budget)\n".into()),
        ]);
        Self { step: 0, coord_sent: false, needs_choice: None, landed: false, checks, comments: Vec::new(), next_check_id: 3, next_comment_id: 1, extra_conv: Vec::new(), memory_files }
    }

    pub fn safeguards_settled(&self) -> bool { crate::checks::refusal(&self.checks, Some(TOUR_HEAD)).is_none() }

    pub fn project(&self, now: i64) -> Project {
        let opus = |effort: &str| Some(AgentChoice { provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: effort.into() });
        Project {
            id: "p-tour-sandbox".into(), slug: TOUR_SLUG.into(), name: TOUR_NAME.into(), icon: crate::icons::DEFAULT.into(),
            goal: "Explore Loom's 8 core features in a zero-token local sandbox.".into(), status: ProjectStatus::Active, created: now - 3600,
            coordinator: opus("medium"), threads: opus("medium"), advisor: opus("high"), advisor_review: Some(AdvisorReview::CrossModel),
            memory_enabled: Some(true), pull_requests: Some(true), safeguard_nudge: Some(true),
            repos: vec![Repo { name: "checkout-api".into(), path: "/tour/checkout-api".into(), base: "main".into(), use_worktree: true, setup_cmd: String::new(), teardown_cmd: String::new() }],
            next_thread: 3, is_tour: true, ..Project::default()
        }
    }

    pub fn threads(&self, now: i64) -> Vec<ThreadMeta> {
        if !self.coord_sent && self.step == 0 { return Vec::new(); }
        let t1_state = if self.landed { ThreadState::Resolved { at: Some(now), why: "Merged".into() } } else if self.step == 1 { ThreadState::Working } else { ThreadState::ReadyForReview { why: String::new() } };
        let t1 = ThreadMeta {
            id: THREAD_RATE_LIMIT.into(), title: "Add rate-limit middleware".into(), state: t1_state, provider: "pi".into(),
            native_session_id: "tour-session-1".into(), model: "anthropic/claude-opus-5-5".into(), effort: "medium".into(),
            workspace: Workspace::Worktree { repo: "checkout-api".into(), branch: "feat/rate-limit-middleware".into(), base: "main".into(), base_oid: Some("1122334".into()) },
            cwd: "/tour/worktrees/rate-limit-middleware".into(), origin: ThreadOrigin::Coordinator, created: now - 900, updated: now - 90, turns: 3, started: true,
            git: GitFacts { ahead: 3, dirty: false, landed: self.landed, head: Some(TOUR_HEAD.into()) },
            last_report: "Implemented bounded LRU token bucket and passed 18/18 rate-limit tests.".into(), prepared: true, port_slot: Some(10),
            pr: Some(PullRequest { comments: Vec::new(), number: 42, url: "https://example.invalid/checkout-api/pull/42".into(), state: if self.landed { PrState::Merged } else { PrState::Open }, review: None, head: Some(TOUR_HEAD.into()), checked: now - 60, mergeable: Some(Mergeable::Mergeable), base_ref: Some("main".into()), head_ref: Some("feat/rate-limit-middleware".into()), failing_checks: Vec::new(), pending_checks: Vec::new(), passed_checks: 0, unresolved_threads: 0 }),
            pr_notices: PrNoticeState::default(), ..ThreadMeta::default()
        };
        let t2_state = if self.needs_choice.is_some() { ThreadState::ReadyForReview { why: String::new() } } else { ThreadState::WaitingOnYou(Wait::Asked { text: "Allow 30s clock-skew grace window on refresh tokens?".into() }) };
        let t2 = ThreadMeta {
            id: THREAD_TOKEN_AUDIT.into(), title: "Audit token expiry edge cases".into(), state: t2_state, provider: "pi".into(),
            native_session_id: "tour-session-2".into(), model: "anthropic/claude-opus-5-5".into(), effort: "medium".into(),
            workspace: Workspace::Worktree { repo: "checkout-api".into(), branch: "audit/token-expiry".into(), base: "main".into(), base_oid: Some("1122334".into()) },
            cwd: "/tour/worktrees/token-expiry".into(), origin: ThreadOrigin::Coordinator, created: now - 860, updated: now - 120, turns: 2, started: true,
            git: GitFacts { ahead: 1, dirty: false, landed: false, head: Some("b7c8d9e".into()) },
            last_report: if self.needs_choice.is_some() { "Applied your clock-skew policy and verified refresh race tests.".into() } else { "Waiting on your clock-skew grace window decision.".into() },
            prepared: true, port_slot: Some(20), ..ThreadMeta::default()
        };
        vec![t1, t2]
    }

    pub fn conv(&self, now: i64) -> Vec<ConvEntry> {
        if !self.coord_sent && self.step == 0 { return Vec::new(); }
        let coord = |n, ts, turn, event: &str, text: &str| ConvEntry { n, ts, body: ConvBody::Coordinator { text: text.into(), turn, event: event.into(), ui: Vec::new() } };
        let mut out = vec![
            ConvEntry { n: 1, ts: now - 900, body: ConvBody::User { text: PREFILL_GOAL.into(), attachments: Vec::new() } },
            coord(2, now - 890, 1, "", "[[Implement]] **Plan:** Split into two isolated git worktree threads so they never collide on files or branches:\n\n1. **Add rate-limit middleware** — bounded token bucket in `crates/api/src/middleware/rate_limit.rs` with `429 Retry-After`.\n2. **Audit token expiry edge cases** — clock-skew and refresh race audit in `crates/auth/src/token.rs`."),
            ConvEntry { n: 3, ts: now - 885, body: ConvBody::ThreadCard { thread: THREAD_RATE_LIMIT.into(), text: "Add rate-limit middleware".into(), asked: "Implement bounded per-key token bucket middleware with 429 Retry-After headers.".into() } },
            ConvEntry { n: 4, ts: now - 884, body: ConvBody::ThreadCard { thread: THREAD_TOKEN_AUDIT.into(), text: "Audit token expiry edge cases".into(), asked: "Audit clock skew and refresh token races across crates/auth/src/token.rs.".into() } },
        ];
        if self.step >= 2 {
            out.push(coord(5, now - 140, 2, "catch_up", "**Status:** While you were away for 12m, Loom batched thread chatter into one catch-up:\n\n- [[Passed 18/18]] [Add rate-limit middleware](loom-thread:t-0001) finished tests and ran Pre-land Advisor.\n- [[Needs you]] [Audit token expiry edge cases](loom-thread:t-0002) has a 2-option decision waiting in the right rail. Click an option to answer in place."));
        }
        if self.step >= 5 {
            out.push(coord(6, now - 90, 3, "", "**Memory & Overview:** Durable decisions stay path-scoped inside an `8 KB` worker brief budget (`2.4 KB` used here):\n\n- `decisions.md` (`crates/api/src/middleware/**`): bounded LRU buckets (rejected: Redis sidecar).\n- `requirements.md` (`crates/api/**`): checkout p99 under `120ms`.\n\n**See:** Open **Plan** or **Files** in the right-rail footer (or `⌘;` › Memory) anytime without blocking the guide.")); 
        }
        if self.step >= 6 {
            out.push(coord(7, now - 60, 4, "", "**Run:** Routine one-liners execute directly in the ⌘J bottom terminal; risky or chained commands stage with an amber dot so you confirm with Return:\n\n```sh\ncargo test -p checkout-api rate_limit\n```\n\n```sh\ngit worktree prune --dry-run && git fetch origin\n```"));
        }
        if self.step >= 7 {
            out.push(coord(8, now - 20, 5, "", "**Recommendation:** Keep token bucket state per-key in memory with a 60s window so checkout p99 stays under `120ms`.\n\n**Next:** Type `/` in the composer to pick a skill (like `/second-look` or `/impeccable`), or highlight any sentence above to attach a floating Cite note."));
        }
        out.extend(self.extra_conv.iter().cloned());
        out
    }

    pub fn transcripts(&self, now: i64) -> BTreeMap<String, Vec<TranscriptItem>> {
        let t_item = |n, ts, tool: &str, id: &str, detail: &str, step: &str, text: &str, ms, code| TranscriptItem {
            n, ts, body: Item::Tool(ToolCall { tool: tool.into(), id: id.into(), status: ToolStatus::Ok, detail: detail.into(), step: step.into(), text: text.into(), duration_ms: Some(ms), exit_code: code }),
        };
        BTreeMap::from([
            (THREAD_RATE_LIMIT.into(), vec![
                TranscriptItem { n: 1, ts: now - 880, body: Item::User { text: "Implement bounded per-key token bucket middleware with 429 Retry-After headers.".into(), status: Delivery::Sent, steer: None } },
                t_item(2, now - 760, "Read", "tc-1", "/tour/worktrees/rate-limit-middleware/crates/api/src/router.rs", "Exploring checkout router", "142 lines", 18, None),
                t_item(3, now - 540, "Edit", "tc-2", "/tour/worktrees/rate-limit-middleware/crates/api/src/middleware/rate_limit.rs", "Implementing token bucket middleware", "+112 -14", 34, None),
                t_item(4, now - 300, "Bash", "tc-3", "cargo test -p checkout-api rate_limit", "Running rate-limit test suite", "test result: ok. 18 passed; 0 failed", 420, Some(0)),
                TranscriptItem { n: 5, ts: now - 200, body: Item::Assistant { text: "[[Passed 18/18]] Added per-key bounded LRU token bucket middleware with `429 Retry-After` headers. Pre-land Advisor reviewed the diff.".into() } },
            ]),
            (THREAD_TOKEN_AUDIT.into(), vec![
                TranscriptItem { n: 1, ts: now - 850, body: Item::User { text: "Audit clock skew and refresh token races across crates/auth/src/token.rs.".into(), status: Delivery::Sent, steer: None } },
                t_item(2, now - 700, "Read", "tc-a1", "/tour/worktrees/token-expiry/crates/auth/src/token.rs", "Auditing token refresh", "96 lines", 15, None),
                TranscriptItem { n: 3, ts: now - 500, body: Item::Assistant { text: "**Finding:** Refresh requests within 30 s of expiry can race across mobile clients with minor clock drift.".into() } },
                TranscriptItem {
                    n: DECISION_ITEM_N, ts: now - 480,
                    body: Item::Report(TurnReport {
                        text: "Allow a 30s clock-skew grace window on refresh tokens?".into(), status: ReportStatus::NeedsInput,
                        question: "Allow 30s clock-skew grace window on refresh tokens?".into(),
                        options: vec![
                            Choice { label: "Yes, 30s grace window".into(), description: "Absorbs minor client clock drift without re-login".into(), destructive: false, follow_up: None },
                            Choice { label: "Strict 0s expiry".into(), description: "Reject any token past its exact UTC timestamp".into(), destructive: false, follow_up: None },
                        ],
                        multi_select: false, recommended: Some(0), picked: self.needs_choice, decision: None, safeguards: Vec::new(), detail: String::new(), ui: Vec::new(),
                    }),
                },
            ]),
        ])
    }

    pub fn advisor(&self, now: i64) -> AdvisorRecord {
        AdvisorRecord {
            rules: Vec::new(),
            head: TOUR_HEAD.into(), base_oid: Some("1122334".into()), patch_id: None, status: ReviewStatus::Done, verdict: Verdict::Findings,
            provider: "pi".into(), model: "anthropic/claude-opus-5-5".into(), effort: "high".into(), started: now - 175, finished: now - 150, cost_usd: Some(0.0),
            findings: vec![Finding { severity: Severity::Major, category: Category::IrreversibleRisk, location: "crates/api/src/middleware/rate_limit.rs:42".into(), title: "Verify bounded eviction cap under high API-key churn".into(), detail: "Confirm LruCache cap (10,000 keys) bounds heap usage under adversarial traffic.".into(), escalate: true, safeguard: Some("Bounded map eviction prevents unbounded memory growth".into()), check_id: Some(2) }],
            escalated: 1, error: None, manual: false,
        }
    }

    pub fn checkpoints(&self, now: i64) -> Vec<Checkpoint> {
        let cp = |id, ts, turn, kind, summary: &str, files_changed, transcript_n, oid: &str, started, state| Checkpoint {
            id, ts, turn, kind, summary: summary.into(), files_changed, transcript_n, oid: Some(oid.into()),
            refname: Some(format!("refs/loom/checkpoints/tour/{id}")), native_session_id: "tour-session-1".into(),
            session_turns: turn, started, cost_checkpoint_usd: 0.0, state, provider: "pi".into(),
        };
        vec![
            cp(3, now - 200, 3, CheckpointKind::Turn, "Added burst-window unit tests (+64 -8)", 2, 5, TOUR_HEAD, true, ThreadState::ReadyForReview { why: String::new() }),
            cp(2, now - 540, 2, CheckpointKind::Turn, "Implemented per-key bounded LRU token bucket", 3, 3, "71c0b8e", true, ThreadState::Working),
            cp(1, now - 900, 0, CheckpointKind::Start, "Thread start", 0, 0, "1122334", false, ThreadState::Idle { why: String::new() }),
        ]
    }

    pub fn library(&self, now: i64) -> Vec<LibItem> {
        vec![LibItem { id: "lib-slo".into(), path: "files/checkout-slo.md".into(), origin: "user".into(), thread: None, size: 1_420, sha256: "tour0000".into(), added: now - 3500, versions: Vec::new() }]
    }

    pub fn activity(&self, now: i64) -> Vec<ThreadActivity> {
        if self.step == 1 && !self.landed {
            vec![ThreadActivity { tid: THREAD_RATE_LIMIT.into(), action: "running cargo test rate_limit".into(), action_since: now - 14, turn_started: now - 45, last_event: now - 2, queued: 0, steps: None, wait: None, perm_review: None }]
        } else { Vec::new() }
    }

    pub fn confirm_check(&mut self, id: u64, status: Status, now: i64) -> bool {
        let Some(c) = self.checks.iter_mut().find(|c| c.id == id) else { return false };
        c.status = status;
        c.updated = now;
        if matches!(status, Status::Verified | Status::Confirmed) { c.evidence.get_or_insert_with(Evidence::default).head = Some(TOUR_HEAD.into()); }
        true
    }

    pub fn answer_decision(&mut self, pick: usize) -> &'static str {
        self.needs_choice = Some(pick);
        if pick == 0 { "Yes, 30s grace window" } else { "Strict 0s expiry" }
    }

    pub fn update_check(&mut self, id: u64, status: Option<Status>, text: Option<String>, now: i64) -> bool {
        if let Some(st) = status { self.confirm_check(id, st, now); }
        if let Some(t) = text && let Some(c) = self.checks.iter_mut().find(|c| c.id == id) { c.text = t; }
        self.safeguards_settled()
    }

    pub fn add_check(&mut self, text: String, now: i64) {
        let id = self.next_check_id;
        self.next_check_id += 1;
        self.checks.push(Check { id, text, created: now, origin: Origin::User, status: Status::Open, ..Check::default() });
    }

    pub fn add_comment(&mut self, path: String, side: Side, lines: (u32, u32), line_text: String, text: String, now: i64) {
        let id = self.next_comment_id;
        self.next_comment_id += 1;
        self.comments.push(DiffComment { id, path, side, line: lines.0, end_line: lines.1, line_text, text, state: CommentState::Open, sent: None, created: now });
    }

    pub fn try_merge(&mut self) -> Result<&'static str, &'static str> {
        if !self.safeguards_settled() { return Err("Blocked: confirm the open Safeguard before landing."); }
        self.landed = true;
        Ok("Tour sandbox · PR #42 merged (simulated, 0 git changes)")
    }

    pub fn append_user_message(&mut self, text: &str, now: i64) {
        self.coord_sent = true;
        if text.trim() == PREFILL_GOAL { return; }
        let next_n = 10 + self.extra_conv.len() as u64;
        self.extra_conv.push(ConvEntry { n: next_n, ts: now, body: ConvBody::User { text: text.to_owned(), attachments: Vec::new() } });
        let reply = if text.contains('/') {
            "[[New]] **Skill invoked in tour sandbox:** In a real project, `pi` loads that skill's `SKILL.md` and runs it without extra setup."
        } else {
            "[[Safe]] **Tour sandbox (0 tokens):** Noted locally. No `pi` process or git branch was touched."
        };
        self.extra_conv.push(ConvEntry { n: next_n + 1, ts: now, body: ConvBody::Coordinator { text: reply.into(), turn: next_n, event: String::new(), ui: Vec::new() } });
    }
}

pub fn simulate_terminal_output(cmd: &str, staged: bool) -> Vec<u8> {
    let clean = cmd.replace('\n', " ").replace('\r', "");
    if staged {
        format!("\r\n\x1b[33m[staged · review, then press Return]\x1b[0m $ {clean}\r\n\x1b[2m# Tour sandbox: nothing executed on your Mac\x1b[0m\r\n$ ").into_bytes()
    } else if clean.contains("cargo test") {
        format!("\r\n$ {clean}\r\n\x1b[32mtest result: ok. 18 passed; 0 failed; finished in 0.42s (simulated)\x1b[0m\r\n$ ").into_bytes()
    } else {
        format!("\r\n$ {clean}\r\n\x1b[32m✓ Simulated OK (0 side effects)\x1b[0m\r\n$ ").into_bytes()
    }
}

pub fn mark_completed(set: &mut BTreeSet<u8>, idx: usize) {
    if idx < STEPS.len() { set.insert(idx as u8); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tour_covers_all_eight_core_features_and_sets_is_tour() {
        assert_eq!(STEPS.len(), 8);
        assert_eq!(STEPS.iter().map(|s| s.id).collect::<Vec<_>>(), ["coordinator", "worktrees", "triage", "safeguards", "review", "memory", "terminal", "skills"]);
        let sim = TourSim::new(1_796_000_000);
        let p = sim.project(1_796_000_000);
        assert!(p.is_tour && p.slug == TOUR_SLUG && !sim.safeguards_settled());
    }

    #[test]
    fn confirming_advisor_safeguard_unblocks_tour_land() {
        let mut sim = TourSim::new(1_796_000_000);
        assert_eq!(sim.try_merge(), Err("Blocked: confirm the open Safeguard before landing."));
        assert!(sim.confirm_check(2, Status::Confirmed, 1_796_000_010));
        assert_eq!(sim.try_merge(), Ok("Tour sandbox · PR #42 merged (simulated, 0 git changes)"));
    }

    #[test]
    fn simulated_terminal_output_is_pure_and_marks_staged_vs_run() {
        assert!(String::from_utf8(simulate_terminal_output("cargo test -p checkout-api rate_limit", false)).unwrap().contains("18 passed"));
        assert!(String::from_utf8(simulate_terminal_output("git worktree prune --dry-run", true)).unwrap().contains("staged"));
    }
}
