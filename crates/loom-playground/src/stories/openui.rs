//! Tier 1 lab: `Components/OpenUI Cards` — live `loom_app::view::openui::render` +
//! `loom_core::openui::parse` DSL editor, real `Confirm::OpenUi` confirmation dialog, and
//! parse-fallback inspection.

use crate::side;
use crate::stories::ui_stage_frame;
use loom_app::bridge;
use loom_app::state::UiState;
use loom_app::theme;
use loom_app::view::openui::{self, ActionTarget};
use loom_core::model::{Project, ProjectStatus};
use rune::{Cx, El, Story, TextEdit, Tx, col, row, text};
use rune_kit::{ButtonVariant, TextArea};

const PRESET_RELEASE: &str = r#"root = Card([status, checks, cost, actions], title: "Release 0.7")
status = Row([Badge("On track", tone: "success"), Text("2 of 3 checks pass", tone: "muted")])
checks = Checklist([{label: "Unit tests", checked: true}, {label: "UI tests", checked: true}, {label: "Sign-off", checked: false}])
lines = [{item: "CI", usd: 12.5}, {item: "Review", usd: 30}]
cost = Table(["Item", {label: "USD", align: "end"}], [["CI", 12.5], ["Review", 30], ["Total", @Round(@Sum(lines, "usd"), 2)]])
actions = Row([Button("Ship it", @ToAssistant("Ship release 0.7"), variant: "contrast", confirm: "Publishes release 0.7 to teammates."), Button("Changelog", @OpenUrl("https://example.com/changelog"), variant: "ghost")])"#;

const PRESET_CHECKLIST: &str = r#"root = Card([intro, prog, list, row], title: "Pre-land checklist")
intro = Text("Verify these items before merging.", tone: "muted")
prog = Progress(0.75, label: "3 of 4 complete")
list = Checklist([{label: "Zero binary growth", checked: true}, {label: "Boundaries clean", checked: true}, {label: "Light & Dark checked", checked: true}, {label: "Gate green", checked: false}])
row = Row([Button("Ask to verify", @ToAssistant("Please run the gate"), variant: "outline")])"#;

const PRESET_MALFORMED: &str = r#"root = Card([header, bad])
header = Text("Invalid component fallback:", tone: "warning")
bad = UnknownWidget("not in catalog")"#;

const PRESET_CHARTS: &str = r#"root = Card([notice, metrics, charts_row, trend, breakdown, steps], title: "Service telemetry", subtitle: "Last 7 days", badge: "Healthy", style: "flat")
notice = Notice("Latency dipped 14% after the pool resize.", tone: "info")
samples = [{ms: 42, cost: 120}, {ms: 38, cost: 135}, {ms: 41, cost: 128}, {ms: 35, cost: 142}]
metrics = Metrics([{label: "Avg latency", value: @Round(@Avg(samples, "ms"), 1), delta: "-14%", tone: "success", sparkline: [48, 45, 42, 38, 41, 35]}, {label: "Spend", value: @Money(@Sum(samples, "cost")), delta: "+4%", tone: "neutral"}, {label: "Requests", value: @Compact(128400), delta: @Pct(82, 1000, 1)}])
charts_row = Row([BarChart([["Mon", 120], ["Tue", 140], ["Wed", 135], ["Thu", 160]], title: "Daily volume"), BarList([{label: "us-east", value: 84}, {label: "eu-west", value: 52}, {label: "ap-south", value: 29}], title: "Regions")])
trend = Row([LineChart(["D1", "D2", "D3", "D4"], [{name: "p50", values: [18, 16, 15, 14]}], title: "p50 ms"), AreaChart(["D1", "D2", "D3", "D4"], [{name: "CPU", values: [40 + 5, 48, 52, 46]}], title: "CPU %")])
breakdown = Row([ShareBar([{label: "Cache", value: 68, tone: "success"}, {label: "DB", value: 24, tone: "info"}, {label: "Ext", value: 8, tone: "warning"}], title: "Time share"), DonutChart([{label: "Pass", value: 92}, {label: "Skip", value: 5}, {label: "Fail", value: 3}], title: "Checks"), Ring(0.86, label: "SLO", tone: "success")])
steps = Steps([{title: "Ingest", status: "done"}, {title: "Aggregate", status: "done"}, {title: "Publish", status: "active"}])"#;

const PRESET_INTERACTIVE: &str = r#"root = Card([tabs, details, table, choice, suggestions, copy_row], title: "Interactive controls")
tabs = Tabs([{label: "Overview", content: Text("Switch tabs to inspect live state.")}, {label: "Logs", content: Text("2025-05-01 12:00:00Z ready", tone: "muted")}])
details = Disclosure("More details", Text("Expanded content stays stateful across renders.", tone: "muted"))
table = DataTable(["Service", "Region", "Status"], [["api", "us-east", "ok"], ["worker", "eu-west", "ok"], ["billing", "us-east", "warn"], ["auth", "ap-south", "ok"]], searchable: true, page_size: 3, striped: true)
choice = Choice([{label: "Canary", description: "10% traffic first", message: "Deploy canary", badge: "Recommended", variant: "contrast"}, {label: "Full rollout", description: "All regions now", message: "Deploy full rollout", variant: "danger", confirm: "Rolls out to 100% of traffic immediately."}], prompt: "Deploy strategy")
suggestions = Suggestions(["Show recent errors", "Compare with yesterday"])
copy_row = Row([Button("Copy summary", @Copy("All systems nominal"), variant: "outline")])"#;

const PRESET_FORMS: &str = r#"root = Card([form], title: "Release configuration", subtitle: "Phase 2 · Forms")
$env = "staging"
$tier = "canary"
$replicas = 3
$traffic = 25
$dry_run = true
$notify = false
$approval = "lead"
$notes = ""
$gates = [true, false]
form = Form([
  Input("Release notes", bind: $notes, placeholder: "Optional summary..."),
  Select("Environment", ["dev", "staging", "prod"], bind: $env),
  Segmented("Tier", ["canary", "blue-green", "rolling"], bind: $tier),
  Stepper("Replicas", bind: $replicas, min: 1, max: 10),
  Slider("Traffic %", bind: $traffic, min: 0, max: 100, step: 5),
  Toggle("Dry run", bind: $dry_run),
  Checkbox("Notify channel", bind: $notify),
  Radio("Approval", ["auto", "lead", "committee"], bind: $approval),
  Checklist([{label: "Tests green"}, {label: "Changelog updated"}], bind: $gates),
  Submit("Deploy", message: "Deploy $env ($tier, $replicas replicas)", variant: "contrast")
])"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    Coordinator,
    Thread,
    ReadOnly,
}

#[derive(Clone)]
pub struct OpenUiLab {
    streaming: bool,
    show_source: bool,
    target: TargetKind,
}

impl Default for OpenUiLab {
    fn default() -> Self {
        Self { streaming: false, show_source: true, target: TargetKind::Coordinator }
    }
}

pub fn story() -> Story<UiState> {
    Story::new("Components/OpenUI Cards", init, view)
        .poll(bridge::poll)
        .side(side_panel)
        .trigger('s', "Toggle streaming", |s, _| {
            if let Some(l) = s.lab_mut::<OpenUiLab>() {
                l.streaming = !l.streaming;
            }
        })
        .variant("Release Summary (Card + Table)", |_| {})
        .variant("Checklist & Progress", |s| {
            s.draft = TextEdit::new(PRESET_CHECKLIST);
        })
        .variant("Read-Only (Paused Project)", |s| {
            if let Some(l) = s.lab_mut::<OpenUiLab>() {
                l.target = TargetKind::ReadOnly;
            }
        })
        .variant("Parse Error Fallback", |s| {
            s.draft = TextEdit::new(PRESET_MALFORMED);
        })
        .variant("Charts & Metrics (Phase 1)", |s| {
            s.draft = TextEdit::new(PRESET_CHARTS);
        })
        .variant("Interactive Tabs, DataTable & Choice", |s| {
            s.draft = TextEdit::new(PRESET_INTERACTIVE);
        })
        .variant("Phase 2 · Forms", |s| {
            s.draft = TextEdit::new(PRESET_FORMS);
        })
}

fn init() -> UiState {
    let mut s = bridge::initial_state(bridge::Boot { home: None, providers: None, hub: false });
    s.current = Some("demo".to_owned());
    s.projects.push(Project {
        id: "p-demo".to_owned(),
        slug: "demo".to_owned(),
        name: "Checkout redesign".to_owned(),
        icon: String::new(),
        goal: String::new(),
        status: ProjectStatus::Active,
        created: 0,
        coordinator: None,
        threads: None,
        advisor: None,
        advisor_review: None,
        permission_mode: None,
        max_parallel_threads: None,
        require_go_ahead: None,
        auto_continue_on_limit: None,
        memory_enabled: None,
        notifications: None,
        pull_requests: None,
        pr_landing_mode: None,
        safeguard_nudge: None,
        autopilot: None,
        autopilot_advisor_threshold: None,
        autopilot_max_loops: None,
        autopilot_fix_verification: None,
        autopilot_rebase_policy: None,
        repos: Vec::new(),
        env: Default::default(),
        next_thread: 1,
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
    });
    s.draft = TextEdit::new(PRESET_RELEASE);
    s.set_lab(OpenUiLab::default());
    s
}

fn view(s: &UiState, cx: &mut Cx<UiState>) -> El {
    let k = theme::kit(cx.system_dark());
    let lab = s.lab::<OpenUiLab>().cloned().unwrap_or_default();
    let target = match lab.target {
        TargetKind::Coordinator => ActionTarget::coordinator("demo", ProjectStatus::Active),
        TargetKind::Thread => ActionTarget::thread("demo", "t-0001", ProjectStatus::Active),
        TargetKind::ReadOnly => ActionTarget::ReadOnly,
    };

    let parsed = loom_core::openui::parse(&s.draft.text, lab.streaming);
    let preview = match &parsed {
        Ok(doc) => openui::render_live(s, &k, doc, "lab-openui", !lab.streaming, &target),
        Err(err) => theme::lifted_card(&k)
            .key("lab-openui-fallback")
            .padding(14.0)
            .gap(8.0)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(theme::heading(&k, "Fallback to plain code"))
                    .child(theme::pill(&k, "Parse error", k.c.warning.icon)),
            )
            .child(text(format!("Parser rejected block: {err}")).font(k.ty.caption()).color(k.c.text_muted).wrap())
            .child(
                col()
                    .w_full()
                    .padding(10.0)
                    .radius(k.radius.md)
                    .fill(theme::log_well(&k))
                    .child(text(s.draft.text.clone()).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_base).wrap()),
            ),
    };

    let mut stack = col().key("openui-lab").w_full().gap(14.0).child(preview);
    if lab.show_source {
        let editor = theme::lifted_card(&k)
            .key("openui-editor-card")
            .padding(12.0)
            .gap(8.0)
            .child(theme::heading(&k, "Live OpenUI source"))
            .child(
                TextArea::new(&s.draft)
                    .label("OpenUI source")
                    .width(None)
                    .rows(6)
                    .on_edit(|s: &mut UiState| &mut s.draft)
                    .build(&k)
                    .key("openui-source-input"),
            );
        stack = stack.child(editor);
    }

    ui_stage_frame(s, &k, theme::COLUMN, stack, Vec::new())
}

fn side_panel(s: &UiState, cx: &mut Cx<UiState>) -> El {
    let k = theme::kit(cx.system_dark());
    let lab = s.lab::<OpenUiLab>().cloned().unwrap_or_default();
    let idx = match lab.target {
        TargetKind::Coordinator => 0,
        TargetKind::Thread => 1,
        TargetKind::ReadOnly => 2,
    };
    let target = side::segments(&k, "openui-target", "Action target", &["Coord", "Thread", "Off"], Some(idx), |s: &mut UiState, i, _| {
        if let Some(l) = s.lab_mut::<OpenUiLab>() {
            l.target = match i {
                1 => TargetKind::Thread,
                2 => TargetKind::ReadOnly,
                _ => TargetKind::Coordinator,
            };
        }
    });
    let streaming = side::switch_row(&k, "openui-stream", "Streaming (disables buttons)", lab.streaming, |s: &mut UiState| {
        if let Some(l) = s.lab_mut::<OpenUiLab>() {
            l.streaming = !l.streaming;
        }
    });
    let show_src = side::switch_row(&k, "openui-show-src", "Show live source editor", lab.show_source, |s: &mut UiState| {
        if let Some(l) = s.lab_mut::<OpenUiLab>() {
            l.show_source = !l.show_source;
        }
    });
    let release = side::action_btn(&k, "openui-preset-release", "Load Release card", ButtonVariant::Outline, |s: &mut UiState, _: &mut Tx| {
        s.draft = TextEdit::new(PRESET_RELEASE);
    });
    let malformed = side::action_btn(&k, "openui-preset-bad", "Load malformed DSL", ButtonVariant::Outline, |s: &mut UiState, _: &mut Tx| {
        s.draft = TextEdit::new(PRESET_MALFORMED);
    });
    let copy = side::copy_btn(&k, "openui-copy", "Copy OpenUI fence", |s: &UiState| format!("```openui\n{}\n```", s.draft.text));
    col()
        .w_full()
        .gap(10.0)
        .child(side::section(&k, "Card context", [target, streaming, show_src]))
        .child(side::section(&k, "Presets", [release, malformed, copy]))
}
