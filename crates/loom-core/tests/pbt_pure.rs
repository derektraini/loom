//! Property-based tests (`tear-pbt`) for `loom-core`'s highest-risk pure modules:
//! - `scope`: `OutsideGrant::covers` privilege-escalation bounds and path normalization safety
//! - `openui`: panic-freedom and strict `MAX_DEPTH` / `MAX_WORK` / `MAX_TABLE_CELLS` caps
//! - `report`: fence stripping, truncation limits, and decision-card safety
//! - `thread_fsm`: arbitrary `Ev` sequence state-machine invariants

use loom_core::model::{LimitPark, Retry, StateKind, ThreadState, Wait};
use loom_core::openui::{self, Action, MAX_DEPTH, MAX_SOURCE_BYTES, MAX_TABLE_CELLS, Node};
use loom_core::report::{self, CONSEQUENCE_LIMIT, LABEL_LIMIT, MAX_MESSAGES, MESSAGE_LIMIT, ReportStatus, SUMMARY_LIMIT};
use loom_core::scope::{OutsideGrant, ScopeReach, covered_by_grants_with_roots, reach_of_with_roots};
use loom_core::thread_fsm::{self, Ev};
use std::path::{Component, Path, PathBuf};
use tear_pbt::prelude::*;
use tear_pbt::r#gen as g;

// =================================================================================================
// 1. scope.rs
// =================================================================================================

fn arb_tool() -> Gen<String> {
    g::constant_from(vec!["Read", "read", "READ", "Write", "write", "Edit", "Bash", "bash", "Glob", "Grep"]).map(str::to_owned)
}

fn arb_access() -> Gen<String> {
    g::constant_from(vec!["read", "write"]).map(str::to_owned)
}

fn arb_grant_scope() -> Gen<String> {
    g::one_of(vec![
        g::constant_from(vec![
            "",
            "/",
            "/Users/alice",
            "/Users/alice/foo",
            "/Users/alice/foobar",
            "/Users/alice/foo/bar",
            "/Users/alice/foo/bar/baz",
            "/opt/homebrew",
            "/opt/homebrew/Cellar",
            "/opt/homebrew/Cellar/git",
            "cmd:npm-global",
            "cmd:cargo-install",
            "cmd:brew",
        ])
        .map(str::to_owned),
        g::vec(g::constant_from(vec!["Users", "alice", "foo", "foobar", "bar", "sub", "opt", "homebrew"]), 1..=5).map(|segs| format!("/{}", segs.join("/"))),
    ])
}

#[derive(Clone, Debug, Arbitrary)]
struct GrantCase {
    #[arbitrary(with = arb_tool())]
    tool: String,
    #[arbitrary(with = arb_access())]
    access: String,
    #[arbitrary(with = arb_grant_scope())]
    scope: String,
}

impl GrantCase {
    fn into_grant(self) -> OutsideGrant {
        OutsideGrant::new(&self.tool, &self.access, &self.scope, String::new())
    }
}

#[derive(Clone, Debug, Arbitrary)]
struct GrantTriple {
    a: GrantCase,
    b: GrantCase,
    c: GrantCase,
    /// Bias toward same-tool pairs so path/access boundaries get dense coverage.
    same_tool_ab: bool,
    /// Suffix appended to `a.scope` to probe component-boundary prefix bugs (`/foo` vs `/foobar`).
    #[arbitrary(with = g::constant_from(vec!["", "bar", "/bar", "-extra"]).map(str::to_owned))]
    sibling_suffix: String,
}

#[tear_pbt::test(runs = 300)]
fn scope_outside_grant_no_privilege_escalation(case: GrantTriple) {
    let ga = case.a.into_grant();
    let mut gb = case.b.into_grant();
    if case.same_tool_ab {
        gb.tool = ga.tool.clone();
    }
    let gc = case.c.into_grant();

    // Also probe a sibling-prefix candidate sharing tool+access when `ga.scope` is a path.
    let sibling = if !ga.scope.is_empty() && !ga.scope.starts_with("cmd:") && !case.sibling_suffix.is_empty() {
        Some(OutsideGrant::new(&ga.tool, &ga.access, &format!("{}{}", ga.scope, case.sibling_suffix), String::new()))
    } else {
        None
    };

    // Non-empty grants must always cover themselves; empty scope never covers anything.
    if ga.scope.is_empty() {
        prop_assert!(!ga.covers(&gb), "empty scope must never cover {gb:?}");
    } else {
        prop_assert!(ga.covers(&ga), "non-empty grant must cover itself: {ga:?}");
    }

    for target in std::iter::once(&gb).chain(sibling.iter()) {
        if ga.covers(target) {
            // 1. Tool identity (ASCII case-insensitive).
            prop_assert!(ga.tool.eq_ignore_ascii_case(&target.tool), "tool escalation: {ga:?} covered {target:?}");
            // 2. Access monotonicity: a read grant never covers a write need.
            prop_assert!(!(ga.access != "write" && target.access == "write"), "read->write escalation: {ga:?} covered {target:?}");
            // 3. Command families are exact-match only and never mix with filesystem paths.
            if ga.scope.starts_with("cmd:") || target.scope.starts_with("cmd:") {
                prop_assert_eq!(&ga.scope, &target.scope, "cmd family escalation");
            } else {
                // 4. Filesystem path containment must hold at component boundaries (never `/foo` -> `/foobar`).
                prop_assert!(!ga.scope.is_empty());
                prop_assert!(Path::new(&target.scope).starts_with(Path::new(&ga.scope)), "path prefix escalation: {} vs {}", ga.scope, target.scope);
            }
        }
    }

    // 5. Transitivity: covers is a preorder on grants.
    if ga.covers(&gb) && gb.covers(&gc) {
        prop_assert!(ga.covers(&gc), "covers not transitive: {ga:?} -> {gb:?} -> {gc:?}");
    }
}

fn arb_traversal_path() -> Gen<String> {
    let prefix = g::constant_from(vec!["", "/", "~/", "$HOME/", "./", "../", "../../", "/opt/homebrew/", "/etc/", "/Users/alice/proj/worktree/"]);
    let segs = g::vec(g::constant_from(vec!["..", ".", "a", "b", "etc", "passwd", "var", "lib", "bin", "Users", "alice", "proj", "worktree", "outside", "opt", "homebrew", "System"]), 0..=7);
    g::tuple((prefix, segs)).map(|(p, s)| format!("{p}{}", s.join("/")))
}

fn arb_file_tool() -> Gen<String> {
    g::constant_from(vec!["Read", "Write", "Edit"]).map(str::to_owned)
}

#[derive(Clone, Debug, Arbitrary)]
struct PathCase {
    #[arbitrary(with = arb_file_tool())]
    tool: String,
    #[arbitrary(with = arb_traversal_path())]
    raw_path: String,
}

fn lexical_normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if out.parent().is_some() {
                    out.pop();
                }
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => out.push(c.as_os_str()),
        }
    }
    out
}

#[tear_pbt::test(runs = 300)]
fn scope_path_normalization_safety(case: PathCase) {
    // Use synthetic non-existent roots so symlink canonicalization is a no-op and purely lexical.
    let home = Path::new("/nonexistent_loom_pbt/Users/alice");
    let cwd = Path::new("/nonexistent_loom_pbt/Users/alice/proj/worktree");
    let input = serde_json::json!({ "file_path": case.raw_path });

    let reach = reach_of_with_roots(&case.tool, &input, cwd, home, &[], &[]);
    let root_grant = OutsideGrant::new(&case.tool, "write", "/", "root".into());

    match &reach {
        ScopeReach::AlwaysAsk { reason } => {
            prop_assert!(!reason.is_empty(), "AlwaysAsk must explain why");
            // AlwaysAsk calls must NEVER be covered by any grant, even a synthetic `/` write grant.
            prop_assert!(
                !covered_by_grants_with_roots(&case.tool, &input, cwd, home, &[], &[], &[root_grant]),
                "AlwaysAsk was covered by grant for {} {:?}",
                case.tool,
                case.raw_path
            );
        }
        ScopeReach::Outside { reason, grant } => {
            prop_assert!(!reason.is_empty(), "Outside must explain why");
            prop_assert!(!grant.scope.is_empty(), "Outside grant scope must be non-empty");
            // Normalized grant scope must never contain `..` traversal components.
            prop_assert!(
                !Path::new(&grant.scope).components().any(|c| matches!(c, Component::ParentDir)),
                "grant scope retained `..`: {}",
                grant.scope
            );
            // A write outside home must never be downgraded to a grantable Outside.
            if case.tool != "Read" {
                prop_assert!(Path::new(&grant.scope).starts_with(home), "write outside home became grantable: {} for {:?}", grant.scope, case.raw_path);
            }
            // Self-coverage: granting the suggested grant covers the single-path request.
            prop_assert!(
                covered_by_grants_with_roots(&case.tool, &input, cwd, home, &[], &[], std::slice::from_ref(grant)),
                "suggested grant did not cover its own request: {grant:?}"
            );
        }
        ScopeReach::Inside => {
            // An Inside call has nothing outside to cover, so covered_by_grants_with_roots is false.
            prop_assert!(!covered_by_grants_with_roots(&case.tool, &input, cwd, home, &[], &[], &[root_grant]));
        }
    }

    // Explicit traversal check: if raw_path resolves lexically to `/etc/...`, `/System/...`,
    // `/opt/homebrew/etc/...`, `/opt/homebrew/var/...`, or `/`, it must ALWAYS be AlwaysAsk.
    let expanded = if let Some(rest) = case.raw_path.strip_prefix("~/") {
        format!("{}/{rest}", home.display())
    } else if let Some(rest) = case.raw_path.strip_prefix("$HOME/") {
        format!("{}/{rest}", home.display())
    } else {
        case.raw_path.clone()
    };
    if !expanded.trim().is_empty() {
        let p = PathBuf::from(expanded.trim());
        let abs = if p.is_absolute() { p } else { cwd.join(p) };
        let norm = lexical_normalize(&abs);
        let forbidden = norm == Path::new("/")
            || norm.starts_with("/etc")
            || norm.starts_with("/System")
            || norm.starts_with("/opt/homebrew/etc")
            || norm.starts_with("/opt/homebrew/var");
        if forbidden {
            prop_assert!(reach.is_always_ask(), "forbidden path {} (from {:?}) was not AlwaysAsk: {:?}", norm.display(), case.raw_path, reach);
        }
    }
}

// =================================================================================================
// 2. openui.rs
// =================================================================================================

const OPENUI_MAX_WORK: usize = 20_000;

fn arb_openui_fragment() -> Gen<String> {
    let token = g::constant_from(vec![
        "root = ",
        "a = ",
        "b = ",
        "Card([",
        "Stack([",
        "Row([",
        "Text(\"",
        "Heading(\"",
        "Badge(\"",
        "Table([\"A\",\"B\"], [",
        "Button(\"go\", @ToAssistant(\"hi\"))",
        "Button(\"url\", @OpenUrl(\"https://example.com\"))",
        "Button(\"bad\", @OpenUrl(\"javascript:alert(1)\"))",
        "@Count([1,2])",
        "@Sum([1,2])",
        "@Round(1.5, 1)",
        "a",
        "b",
        "root",
        "\"x\"",
        "123",
        "true",
        "null",
        "])",
        "], title: \"t\")",
        "\")",
        ", ",
        "\n",
        "# comment\n",
        "```openui\n",
        "```\n",
        "{label: \"k\", checked: true}",
    ]);
    g::one_of(vec![
        g::string().max_len(256),
        g::vec(token, 0..=40).map(|parts| parts.concat()),
    ])
}

#[derive(Clone, Debug, Arbitrary)]
struct OpenUiFuzzCase {
    #[arbitrary(with = arb_openui_fragment())]
    source: String,
    streaming: bool,
}

#[tear_pbt::test(runs = 300)]
fn openui_arbitrary_input_never_panics_and_obeys_caps(case: OpenUiFuzzCase) {
    // split_blocks must never panic on any string.
    let (blocks, _prose) = openui::split_blocks(&case.source);
    for b in &blocks {
        let _ = openui::parse(b, case.streaming);
    }

    let res = openui::parse(&case.source, case.streaming);
    if case.source.len() > MAX_SOURCE_BYTES {
        prop_assert!(res.is_err(), "oversized source must be rejected");
        return;
    }
    if let Ok(doc) = res {
        let depth = doc.max_depth();
        prop_assert!(depth <= MAX_DEPTH, "depth {depth} exceeded MAX_DEPTH ({MAX_DEPTH})");

        let cells = doc.table_cells();
        prop_assert!(cells <= MAX_TABLE_CELLS, "table cells {cells} exceeded MAX_TABLE_CELLS ({MAX_TABLE_CELLS})");

        let nodes = doc.nodes();
        prop_assert!(nodes.len() <= OPENUI_MAX_WORK, "node count {} exceeded MAX_WORK ({OPENUI_MAX_WORK})", nodes.len());

        // Every accepted OpenUrl action must be http(s) with no whitespace or control characters.
        for n in nodes {
            if let Node::Button { action: Action::OpenUrl(url), .. } = n {
                let lower = url.to_ascii_lowercase();
                prop_assert!(lower.starts_with("http://") || lower.starts_with("https://"), "non-http URL accepted: {url:?}");
                prop_assert!(!url.chars().any(|c| c.is_whitespace() || c.is_control()), "unsafe chars in URL: {url:?}");
            }
        }
    }
}

#[derive(Clone, Debug, Arbitrary)]
struct OpenUiCapCase {
    #[arbitrary(with = g::usize_range(1..=(MAX_DEPTH + 4)))]
    depth: usize,
    via_refs: bool,
    #[arbitrary(with = g::usize_range(1..=25))]
    cols: usize,
    #[arbitrary(with = g::usize_range(0..=30))]
    rows: usize,
    #[arbitrary(with = g::usize_range(1..=14))]
    dag_levels: usize,
    #[arbitrary(with = g::usize_range(2..=4))]
    dag_fanout: usize,
}

#[tear_pbt::test(runs = 200)]
fn openui_structured_caps_depth_work_and_table_cells(case: OpenUiCapCase) {
    // 1. Depth cap (both direct nesting and reference chains).
    let depth_src = if case.via_refs {
        let mut s = String::new();
        for i in 0..(case.depth - 1) {
            s.push_str(&format!("n{i} = Stack([n{}])\n", i + 1));
        }
        s.push_str(&format!("n{} = Text(\"leaf\")\nroot = n0\n", case.depth - 1));
        s
    } else {
        format!("root = {}Text(\"leaf\"){}", "Stack([".repeat(case.depth - 1), "])".repeat(case.depth - 1))
    };
    let depth_res = openui::parse(&depth_src, false);
    if case.depth > MAX_DEPTH {
        prop_assert!(depth_res.is_err(), "depth {} (via_refs={}) should have been rejected", case.depth, case.via_refs);
    } else {
        let doc = depth_res.unwrap_or_else(|e| panic!("depth {} should parse: {e}", case.depth));
        prop_assert_eq!(doc.max_depth(), case.depth);
    }

    // 2. Table cell cap (`cols * rows.max(1) <= MAX_TABLE_CELLS`).
    let col_list = (0..case.cols).map(|i| format!("\"c{i}\"")).collect::<Vec<_>>().join(",");
    let row_item = format!("[{}]", (0..case.cols).map(|_| "\"v\"").collect::<Vec<_>>().join(","));
    let row_list = (0..case.rows).map(|_| row_item.as_str()).collect::<Vec<_>>().join(",");
    let table_src = format!("root = Table([{col_list}], [{row_list}])");
    let expected_cells = case.cols * case.rows.max(1);
    let table_res = openui::parse(&table_src, false);
    if table_src.len() <= MAX_SOURCE_BYTES {
        if expected_cells > MAX_TABLE_CELLS {
            prop_assert!(table_res.is_err(), "table with {expected_cells} cells should be rejected");
        } else {
            let doc = table_res.unwrap_or_else(|e| panic!("table with {expected_cells} cells should parse: {e}"));
            prop_assert_eq!(doc.table_cells(), expected_cells);
        }
    }

    // 3. Exponential DAG expansion cap (`MAX_WORK`): keep depth <= MAX_DEPTH so only MAX_WORK triggers.
    let mut dag_src = String::new();
    for i in 0..case.dag_levels {
        let kids = vec![format!("d{}", i + 1); case.dag_fanout].join(", ");
        dag_src.push_str(&format!("d{i} = Stack([{kids}])\n"));
    }
    dag_src.push_str(&format!("d{} = Text(\"x\")\nroot = d0\n", case.dag_levels));
    let total_leaves = case.dag_fanout.saturating_pow(case.dag_levels as u32);
    let dag_res = openui::parse(&dag_src, false);
    if total_leaves > OPENUI_MAX_WORK {
        prop_assert!(dag_res.is_err(), "exponential DAG ({}^{} leaves) must hit MAX_WORK", case.dag_fanout, case.dag_levels);
    } else if let Ok(doc) = dag_res {
        prop_assert!(doc.nodes().len() <= OPENUI_MAX_WORK);
    }
}

// =================================================================================================
// 3. report.rs
// =================================================================================================

fn arb_report_text() -> Gen<String> {
    let piece = g::constant_from(vec![
        "Done with the change.\n",
        "Should we continue?\n",
        "```loom-report\n",
        "loom-report\n```json\n",
        "**loom-report**:\n```\n",
        "```json\n",
        "```\n",
        "{\"status\":\"done\",\"summary\":\"ok\"}\n",
        "{\"status\":\"needs_input\",\"summary\":\"s\",\"question\":\"Q?\",\"options\":[{\"label\":\"A\"},{\"label\":\"B\",\"destructive\":true}],\"recommended\":1}\n",
        "{\"status\":\"blocked\",\"summary\":\"s\",\"messages\":[{\"to\":\"t-1\",\"text\":\"hi\"}]}\n",
        "not json at all",
        "\n",
    ]);
    g::one_of(vec![
        g::string().max_len(300),
        g::vec(piece, 0..=12).map(|parts| parts.concat()),
    ])
}

#[derive(Clone, Debug, Arbitrary)]
struct ReportTextCase {
    #[arbitrary(with = arb_report_text())]
    text: String,
}

#[tear_pbt::test(runs = 300)]
fn report_arbitrary_input_never_panics_and_enforces_limits(case: ReportTextCase) {
    let (r, _shown) = report::parse(&case.text);
    prop_assert!(r.summary.chars().count() <= SUMMARY_LIMIT, "summary exceeded SUMMARY_LIMIT");
    prop_assert!(r.messages.len() <= MAX_MESSAGES, "messages exceeded MAX_MESSAGES");
    for m in &r.messages {
        prop_assert!(!m.to.trim().is_empty(), "empty message target kept");
        prop_assert!(!m.text.trim().is_empty(), "empty message text kept");
        prop_assert!(m.text.chars().count() <= MESSAGE_LIMIT, "message text exceeded MESSAGE_LIMIT");
    }
    prop_assert!(r.options.is_empty() || (2..=4).contains(&r.options.len()), "invalid option count: {}", r.options.len());
    if !r.options.is_empty() {
        prop_assert!(r.question.is_some(), "options kept without question");
        for opt in &r.options {
            prop_assert!(!opt.label.is_empty(), "empty option label kept");
            prop_assert!(opt.label.chars().count() <= LABEL_LIMIT, "option label exceeded LABEL_LIMIT");
            prop_assert!(opt.description.chars().count() <= CONSEQUENCE_LIMIT, "option description exceeded CONSEQUENCE_LIMIT");
        }
    }
    if let Some(idx) = r.recommended {
        prop_assert!(idx < r.options.len(), "recommended index {idx} out of bounds ({})", r.options.len());
        prop_assert!(!r.options[idx].destructive, "destructive option was recommended");
    }
}

#[derive(Clone, Debug, Arbitrary)]
struct StructuredOptionInput {
    #[arbitrary(with = g::string_of(g::char_from(Charset::Alphanumeric), 0..=80))]
    label: String,
    #[arbitrary(with = g::string_of(g::char_from(Charset::Alphanumeric), 0..=260))]
    description: String,
    destructive: bool,
}

#[derive(Clone, Debug, Arbitrary)]
struct StructuredMsgInput {
    #[arbitrary(with = g::constant_from(vec!["", "   ", "t-0001", " t-0002 ", "t-0003"]).map(str::to_owned))]
    to: String,
    #[arbitrary(with = g::usize_range(0..=2100))]
    text_len: usize,
    wait: bool,
}

#[derive(Clone, Debug, Arbitrary)]
struct StructuredReportCase {
    #[arbitrary(with = g::vec(g::constant_from(vec!["Line one.", "Checked tests.", "All good.", ""]), 0..=4))]
    prose_lines: Vec<&'static str>,
    #[arbitrary(with = g::constant_from(vec!["done", "needs_input", "blocked", "in_progress"]))]
    status: &'static str,
    #[arbitrary(with = g::usize_range(0..=800))]
    summary_len: usize,
    has_question: bool,
    #[arbitrary(with = g::vec(StructuredOptionInput::arbitrary(), 0..=6))]
    options: Vec<StructuredOptionInput>,
    #[arbitrary(with = g::option(g::usize_range(0..=7)))]
    recommended: Option<usize>,
    #[arbitrary(with = g::vec(StructuredMsgInput::arbitrary(), 0..=6))]
    messages: Vec<StructuredMsgInput>,
    #[arbitrary(with = g::usize_range(0..=3))]
    fence_style: usize,
}

#[tear_pbt::test(runs = 250)]
fn report_fence_stripping_and_limits_on_structured_payloads(case: StructuredReportCase) {
    let prose = case.prose_lines.join("\n");
    let summary = "s".repeat(case.summary_len);
    let question = case.has_question.then_some("Which option?");
    let opts: Vec<serde_json::Value> = case
        .options
        .iter()
        .map(|o| serde_json::json!({ "label": o.label, "description": o.description, "destructive": o.destructive }))
        .collect();
    let msgs: Vec<serde_json::Value> = case
        .messages
        .iter()
        .map(|m| serde_json::json!({ "to": m.to, "text": "m".repeat(m.text_len), "wait": m.wait }))
        .collect();
    let payload = serde_json::json!({
        "status": case.status,
        "summary": summary,
        "question": question,
        "options": opts,
        "recommended": case.recommended,
        "messages": msgs,
    })
    .to_string();

    let fenced = match case.fence_style {
        0 => format!("```loom-report\n{payload}\n```"),
        1 => format!("loom-report\n```json\n{payload}\n```"),
        2 => format!("**loom-report**:\n```\n{payload}\n```"),
        _ => format!("```json\n{payload}\n```"),
    };
    let full = if prose.is_empty() { fenced } else { format!("{prose}\n\n{fenced}\n") };

    let (r, shown) = report::parse(&full);
    prop_assert!(r.structured, "structured report was not parsed for style {}", case.fence_style);
    prop_assert_eq!(shown.as_str(), prose.trim_end(), "fence stripping altered prose");
    prop_assert!(!shown.contains("loom-report"), "loom-report marker leaked into shown text");

    // Verify all caps and invariants.
    prop_assert!(r.summary.chars().count() <= SUMMARY_LIMIT);
    prop_assert!(r.messages.len() <= MAX_MESSAGES);
    for m in &r.messages {
        prop_assert!(!m.to.is_empty() && !m.text.is_empty());
        prop_assert!(m.text.chars().count() <= MESSAGE_LIMIT);
    }
    let expect_valid_opts = case.has_question && (2..=4).contains(&case.options.len()) && case.options.iter().all(|o| !o.label.trim().is_empty());
    if expect_valid_opts {
        prop_assert_eq!(r.options.len(), case.options.len());
        for opt in &r.options {
            prop_assert!(opt.label.chars().count() <= LABEL_LIMIT);
            prop_assert!(opt.description.chars().count() <= CONSEQUENCE_LIMIT);
        }
    } else {
        prop_assert!(r.options.is_empty(), "invalid decision card options should be cleared");
    }
    if let Some(idx) = r.recommended {
        prop_assert!(idx < r.options.len());
        prop_assert!(!r.options[idx].destructive, "destructive option must never be recommended");
    }
}

// =================================================================================================
// 4. thread_fsm.rs
// =================================================================================================

#[derive(Clone, Copy, Debug, Arbitrary)]
enum ArbStateKind {
    Queued,
    Working,
    WaitingOnYou,
    ReadyForReview,
    Landing,
    Idle,
    Failed,
    Stopped,
    Resolved,
}

impl From<ArbStateKind> for StateKind {
    fn from(k: ArbStateKind) -> Self {
        match k {
            ArbStateKind::Queued => StateKind::Queued,
            ArbStateKind::Working => StateKind::Working,
            ArbStateKind::WaitingOnYou => StateKind::WaitingOnYou,
            ArbStateKind::ReadyForReview => StateKind::ReadyForReview,
            ArbStateKind::Landing => StateKind::Landing,
            ArbStateKind::Idle => StateKind::Idle,
            ArbStateKind::Failed => StateKind::Failed,
            ArbStateKind::Stopped => StateKind::Stopped,
            ArbStateKind::Resolved => StateKind::Resolved,
        }
    }
}

#[derive(Clone, Copy, Debug, Arbitrary)]
enum ArbReportStatus {
    Done,
    NeedsInput,
    Blocked,
    InProgress,
}

impl From<ArbReportStatus> for ReportStatus {
    fn from(s: ArbReportStatus) -> Self {
        match s {
            ArbReportStatus::Done => ReportStatus::Done,
            ArbReportStatus::NeedsInput => ReportStatus::NeedsInput,
            ArbReportStatus::Blocked => ReportStatus::Blocked,
            ArbReportStatus::InProgress => ReportStatus::InProgress,
        }
    }
}

fn arb_short_str() -> Gen<String> {
    g::constant_from(vec!["", "   ", "Bash", "Read", "a.rs", "Which DB?", "Merged", "reason"]).map(str::to_owned)
}

fn arb_nonempty_str() -> Gen<String> {
    g::constant_from(vec!["Which DB?", "Need approval", "Blocked on CI"]).map(str::to_owned)
}

#[derive(Clone, Debug, Arbitrary)]
enum ArbEv {
    Enqueued,
    TurnStarted,
    PermissionAsked {
        #[arbitrary(with = arb_short_str())]
        tool: String,
        #[arbitrary(with = arb_short_str())]
        ask: String,
    },
    PermissionAnswered,
    QuestionAsked {
        #[arbitrary(with = arb_short_str())]
        question: String,
    },
    TurnCompleted {
        status: ArbReportStatus,
        #[arbitrary(with = g::option(arb_nonempty_str()))]
        question: Option<String>,
        has_changes: bool,
        has_decision: bool,
    },
    TurnInterrupted,
    TurnError(#[arbitrary(with = arb_short_str())] String),
    ServiceError {
        #[arbitrary(with = arb_short_str())]
        why: String,
        has_retry: bool,
    },
    UsageLimit {
        since: i64,
        resets_at: Option<i64>,
        auto: bool,
    },
    Lost(#[arbitrary(with = arb_short_str())] String),
    Halted(#[arbitrary(with = arb_short_str())] String),
    MergeStarted,
    MergeDone,
    MergeConflict(#[arbitrary(with = arb_short_str())] String),
    Landed,
    Resolve(#[arbitrary(with = arb_short_str())] String),
    Reopen,
    Set(ArbStateKind, #[arbitrary(with = arb_short_str())] String),
    Woken,
}

impl ArbEv {
    fn into_ev(self) -> Ev {
        match self {
            ArbEv::Enqueued => Ev::Enqueued,
            ArbEv::TurnStarted => Ev::TurnStarted,
            ArbEv::PermissionAsked { tool, ask } => Ev::PermissionAsked { tool, ask },
            ArbEv::PermissionAnswered => Ev::PermissionAnswered,
            ArbEv::QuestionAsked { question } => Ev::QuestionAsked { question },
            ArbEv::TurnCompleted { status, question, has_changes, has_decision } => Ev::TurnCompleted { status: status.into(), question, has_changes, has_decision },
            ArbEv::TurnInterrupted => Ev::TurnInterrupted,
            ArbEv::TurnError(e) => Ev::TurnError(e),
            ArbEv::ServiceError { why, has_retry } => Ev::ServiceError {
                why,
                retry: has_retry.then(|| Retry { at: 100, cause: "transient".into(), stopped_at: 50 }),
            },
            ArbEv::UsageLimit { since, resets_at, auto } => Ev::UsageLimit(LimitPark { since, resets_at, auto }),
            ArbEv::Lost(w) => Ev::Lost(w),
            ArbEv::Halted(w) => Ev::Halted(w),
            ArbEv::MergeStarted => Ev::MergeStarted,
            ArbEv::MergeDone => Ev::MergeDone,
            ArbEv::MergeConflict(p) => Ev::MergeConflict(p),
            ArbEv::Landed => Ev::Landed,
            ArbEv::Resolve(w) => Ev::Resolve(w),
            ArbEv::Reopen => Ev::Reopen,
            ArbEv::Set(k, w) => Ev::Set(k.into(), w),
            ArbEv::Woken => Ev::Woken,
        }
    }
}

#[derive(Clone, Debug, Arbitrary)]
struct FsmTrace {
    #[arbitrary(with = g::vec(ArbEv::arbitrary(), 1..=32))]
    events: Vec<ArbEv>,
    #[arbitrary(with = g::i64_range(1..=1_000_000))]
    start_now: i64,
}

fn check_fsm_transition_invariants(state: &ThreadState, ev: &Ev, now: i64) -> ThreadState {
    let next = thread_fsm::step(state, ev, now);
    assert_eq!(next, thread_fsm::step(state, ev, now), "step is non-deterministic for {state:?} + {ev:?}");
    if let Ev::Set(target, _) = ev {
        if matches!(state, ThreadState::Working | ThreadState::Queued { .. } | ThreadState::Landing) {
            assert_eq!(&next, state, "Coordinator Set clobbered active state {state:?}");
        }
        if matches!(state, ThreadState::WaitingOnYou(Wait::Limit(_))) && *target == StateKind::WaitingOnYou {
            assert_eq!(&next, state, "Coordinator Set(WaitingOnYou) clobbered UsageLimit park");
        }
        if !matches!(target, StateKind::WaitingOnYou | StateKind::Idle | StateKind::Resolved) {
            assert_eq!(&next, state, "Coordinator Set illegally targeted {target:?}");
        }
    }
    if matches!(ev, Ev::PermissionAnswered) {
        if matches!(state, ThreadState::WaitingOnYou(_)) {
            assert_eq!(next, ThreadState::Working);
        } else {
            assert_eq!(&next, state, "PermissionAnswered mutated {state:?}");
        }
    }
    if matches!(ev, Ev::Reopen | Ev::Woken) {
        if matches!(state, ThreadState::Resolved { .. }) {
            assert_eq!(next, ThreadState::Idle { why: String::new() });
        } else {
            assert_eq!(&next, state, "{ev:?} mutated {state:?}");
        }
    }
    if matches!(
        ev,
        Ev::PermissionAsked { .. }
            | Ev::QuestionAsked { .. }
            | Ev::TurnCompleted { status: ReportStatus::NeedsInput | ReportStatus::Blocked, .. }
            | Ev::TurnCompleted { has_decision: true, .. }
            | Ev::UsageLimit(_)
            | Ev::MergeConflict(_)
    ) {
        assert_eq!(next.kind(), StateKind::WaitingOnYou);
        assert!(!next.reason().is_empty(), "WaitingOnYou from {ev:?} has empty reason");
    }
    if matches!(ev, Ev::MergeDone | Ev::Landed | Ev::Resolve(_)) {
        assert!(matches!(next, ThreadState::Resolved { at: Some(ts), .. } if ts == now));
    }
    next
}

#[tear_pbt::test(runs = 400)]
fn thread_fsm_arbitrary_event_sequences_preserve_invariants(trace: FsmTrace) {
    let mut state = ThreadState::default();
    let mut now = trace.start_now;
    for raw_ev in trace.events {
        state = check_fsm_transition_invariants(&state, &raw_ev.into_ev(), now);
        now = now.saturating_add(1);
    }
}

/// Names every `Ev` variant. The match has no wildcard, so a new variant fails to compile here,
/// and the matrix test then fails until `canonical_fsm_events` includes it.
macro_rules! ev_variants {
    ($($pattern:pat => $name:literal),+ $(,)?) => {
        const EV_VARIANTS: &[&str] = &[$($name),+];
        fn ev_variant(ev: &Ev) -> &'static str {
            match ev {
                $($pattern => $name),+
            }
        }
    };
}

ev_variants!(
    Ev::Enqueued => "Enqueued",
    Ev::TurnStarted => "TurnStarted",
    Ev::PermissionAsked { .. } => "PermissionAsked",
    Ev::PermissionAnswered => "PermissionAnswered",
    Ev::QuestionAsked { .. } => "QuestionAsked",
    Ev::TurnCompleted { .. } => "TurnCompleted",
    Ev::TurnInterrupted => "TurnInterrupted",
    Ev::TurnError(_) => "TurnError",
    Ev::ServiceError { .. } => "ServiceError",
    Ev::UsageLimit(_) => "UsageLimit",
    Ev::Lost(_) => "Lost",
    Ev::Halted(_) => "Halted",
    Ev::MergeStarted => "MergeStarted",
    Ev::MergeDone => "MergeDone",
    Ev::MergeConflict(_) => "MergeConflict",
    Ev::Landed => "Landed",
    Ev::Resolve(_) => "Resolve",
    Ev::Reopen => "Reopen",
    Ev::Set(..) => "Set",
    Ev::Woken => "Woken",
);

fn canonical_fsm_events() -> Vec<Ev> {
    let mut evs = vec![
        Ev::Enqueued,
        Ev::TurnStarted,
        Ev::PermissionAsked { tool: "Bash".into(), ask: "Run cargo test?".into() },
        Ev::PermissionAnswered,
        Ev::QuestionAsked { question: String::new() },
        Ev::QuestionAsked { question: "Which branch?".into() },
        Ev::TurnInterrupted,
        Ev::TurnError("boom".into()),
        Ev::ServiceError { why: "overloaded".into(), retry: None },
        Ev::ServiceError { why: "retry".into(), retry: Some(Retry { at: 100, cause: "transient".into(), stopped_at: 50 }) },
        Ev::UsageLimit(LimitPark { since: 10, resets_at: None, auto: false }),
        Ev::UsageLimit(LimitPark { since: 10, resets_at: Some(200), auto: true }),
        Ev::Lost("died".into()),
        Ev::Halted("paused".into()),
        Ev::MergeStarted,
        Ev::MergeDone,
        Ev::MergeConflict("src/lib.rs".into()),
        Ev::Landed,
        Ev::Resolve("Done".into()),
        Ev::Reopen,
        Ev::Woken,
    ];
    for status in [ReportStatus::Done, ReportStatus::InProgress, ReportStatus::NeedsInput, ReportStatus::Blocked] {
        for has_changes in [false, true] {
            for has_decision in [false, true] {
                evs.push(Ev::TurnCompleted { status, question: None, has_changes, has_decision });
            }
        }
    }
    for kind in [
        StateKind::Queued, StateKind::Working, StateKind::WaitingOnYou, StateKind::ReadyForReview,
        StateKind::Landing, StateKind::Idle, StateKind::Stopped, StateKind::Failed, StateKind::Resolved,
    ] {
        evs.push(Ev::Set(kind, "coord".into()));
    }
    evs
}

#[test]
fn thread_fsm_every_reachable_state_and_event_preserves_invariants() {
    use std::collections::{BTreeSet, HashSet};

    let events = canonical_fsm_events();
    let listed: BTreeSet<&str> = events.iter().map(ev_variant).collect();
    let missing: Vec<&&str> = EV_VARIANTS.iter().filter(|name| !listed.contains(*name)).collect();
    assert!(missing.is_empty(), "canonical_fsm_events lacks {missing:?}");

    // Every event on every state reachable from `ThreadState::default()`, which must include all
    // 9 StateKinds and all 4 Wait variants.
    let mut visited = vec![ThreadState::default()];
    let mut idx = 0;
    while idx < visited.len() {
        let cur = visited[idx].clone();
        idx += 1;
        for ev in &events {
            let next = check_fsm_transition_invariants(&cur, ev, 777);
            if !visited.contains(&next) {
                visited.push(next);
            }
        }
    }
    let kinds: HashSet<StateKind> = visited.iter().map(ThreadState::kind).collect();
    assert_eq!(kinds.len(), 9, "unreachable StateKind(s); reached: {kinds:?}");
    let waits: BTreeSet<&str> = visited
        .iter()
        .filter_map(|s| {
            let ThreadState::WaitingOnYou(w) = s else { return None };
            Some(match w {
                Wait::Permission { .. } => "Permission",
                Wait::Asked { .. } => "Asked",
                Wait::Limit(_) => "Limit",
                Wait::MergeConflict { .. } => "MergeConflict",
            })
        })
        .collect();
    assert_eq!(waits.len(), 4, "unreachable Wait variant(s); reached: {waits:?}");
}

// =================================================================================================
// 5. store.rs (StoreFs + FaultFs write_atomic & append_jsonl crash boundaries)
// =================================================================================================

#[derive(Clone, Copy, Debug, Arbitrary)]
enum FaultStep {
    WriteAtomic {
        version: u16,
        /// 0 = no fault, 1 = CreateTmp EIO, 2 = WriteTmp EIO, 3 = WriteTmp partial EIO,
        /// 4 = SyncTmp EIO, 5 = Rename EIO, 6 = WriteTmp partial EIO + orphan tmp (Remove EIO).
        #[arbitrary(with = g::usize_range(0..=6))]
        fault_mode: usize,
        #[arbitrary(with = g::usize_range(1..=24))]
        prefix_bytes: usize,
    },
    AppendRow {
        row_id: u16,
        /// 0 = no fault, 1 = Append EIO, 2 = Append partial torn line EIO.
        #[arbitrary(with = g::usize_range(0..=2))]
        fault_mode: usize,
        #[arbitrary(with = g::usize_range(1..=20))]
        prefix_bytes: usize,
    },
    RewriteRows {
        /// 0 = no fault, 1 = SyncTmp EIO, 2 = Rename EIO.
        #[arbitrary(with = g::usize_range(0..=2))]
        fault_mode: usize,
    },
}

#[derive(Clone, Debug, Arbitrary)]
struct StoreFaultTrace {
    #[arbitrary(with = g::vec(FaultStep::arbitrary(), 1..=18))]
    steps: Vec<FaultStep>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct AtomicRecord {
    version: u16,
    note: String,
}

#[tear_pbt::test(runs = 150)]
fn store_write_atomic_and_append_survive_arbitrary_eio_fault_schedules(trace: StoreFaultTrace) {
    use loom_core::store::{FaultFs, FaultKind, FsOp, Row, Store};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "loom-pbt-storefs-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    let fault = Arc::new(FaultFs::os().with_tracing());
    let store = Store::with_fs(&root, fault.clone());

    let json_path = root.join("projects/demo/threads/t-0001/thread.json");
    let log_path = root.join("projects/demo/threads/t-0001/transcript.jsonl");

    // Seed an initial committed JSON record so crash-boundary updates always have a prior version.
    let mut committed_json = AtomicRecord { version: 0, note: "seed".into() };
    store.write_json(&json_path, &committed_json).unwrap();
    let mut committed_rows: Vec<AtomicRecord> = Vec::new();

    for step in trace.steps {
        fault.clear_rules();
        fault.clear_trace();

        match step {
            FaultStep::WriteAtomic { version, fault_mode, prefix_bytes } => {
                let candidate = AtomicRecord { version, note: format!("rev-{version}-payload-check") };
                match fault_mode {
                    1 => fault.fail_next(FsOp::CreateTmp, Some("thread.json"), FaultKind::Eio),
                    2 => fault.fail_next(FsOp::WriteTmp, Some("thread.json"), FaultKind::Eio),
                    3 => fault.fail_next(FsOp::WriteTmp, Some("thread.json"), FaultKind::PartialWriteEio { prefix_bytes }),
                    4 => fault.fail_next(FsOp::SyncTmp, Some("thread.json"), FaultKind::Eio),
                    5 => fault.fail_next(FsOp::Rename, Some("thread.json"), FaultKind::Eio),
                    6 => {
                        fault.fail_next(FsOp::WriteTmp, Some("thread.json"), FaultKind::PartialWriteEio { prefix_bytes });
                        fault.fail_next(FsOp::Remove, Some("thread.json"), FaultKind::Eio);
                    }
                    _ => {}
                }

                let res = store.write_json(&json_path, &candidate);
                if fault_mode == 0 {
                    prop_assert!(res.is_ok(), "unfaulted write_json failed: {res:?}");
                    committed_json = candidate;
                } else {
                    prop_assert!(res.is_err(), "fault_mode={fault_mode} must fail write_json");
                    if matches!(fault_mode, 1..=4 | 6) {
                        prop_assert!(
                            !fault.trace().iter().any(|e| e.op == FsOp::Rename),
                            "rename executed despite pre-rename EIO (mode={fault_mode})"
                        );
                    }
                }

                // Invariant: target file is ALWAYS valid JSON matching the last committed version.
                fault.clear_rules();
                let on_disk: AtomicRecord = store.read_json(&json_path).expect("target json must never corrupt");
                prop_assert_eq!(on_disk, committed_json.clone());
            }
            FaultStep::AppendRow { row_id, fault_mode, prefix_bytes } => {
                let rec = AtomicRecord { version: row_id, note: format!("row-{row_id}-entry") };
                match fault_mode {
                    1 => fault.fail_next(FsOp::Append, Some("transcript.jsonl"), FaultKind::Eio),
                    2 => fault.fail_next(FsOp::Append, Some("transcript.jsonl"), FaultKind::PartialWriteEio { prefix_bytes }),
                    _ => {}
                }

                let res = store.append_jsonl(&log_path, &rec);
                if fault_mode == 0 {
                    prop_assert!(res.is_ok(), "unfaulted append_jsonl failed: {res:?}");
                    committed_rows.push(rec);
                } else {
                    prop_assert!(res.is_err(), "fault_mode={fault_mode} must fail append_jsonl");
                }

                // Invariant: every previously committed row remains readable in exact order.
                fault.clear_rules();
                let rows: Vec<Row<AtomicRecord>> = store.read_rows(&log_path);
                let known: Vec<AtomicRecord> = rows.into_iter().filter_map(|r| r.known().cloned()).collect();
                prop_assert_eq!(known, committed_rows.clone());
            }
            FaultStep::RewriteRows { fault_mode } => {
                if !log_path.exists() {
                    continue;
                }
                let rows: Vec<Row<AtomicRecord>> = store.read_rows(&log_path);
                match fault_mode {
                    1 => fault.fail_next(FsOp::SyncTmp, Some("transcript.jsonl"), FaultKind::Eio),
                    2 => fault.fail_next(FsOp::Rename, Some("transcript.jsonl"), FaultKind::Eio),
                    _ => {}
                }
                let res = store.write_rows(&log_path, &rows);
                if fault_mode == 0 {
                    prop_assert!(res.is_ok());
                } else {
                    prop_assert!(res.is_err());
                }

                // Invariant: atomic rewrite failure never truncates or loses committed rows.
                fault.clear_rules();
                let after: Vec<Row<AtomicRecord>> = store.read_rows(&log_path);
                let known: Vec<AtomicRecord> = after.into_iter().filter_map(|r| r.known().cloned()).collect();
                prop_assert_eq!(known, committed_rows.clone());
            }
        }
    }

    let _ = std::fs::remove_dir_all(&root);
}
