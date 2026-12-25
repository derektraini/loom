//! Tier 1 lab: `Components/GenUI Regression` — deterministic Dark & Light scenes rendering real
//! `loom_app::prose::markdown_with` across OpenUI recipes, Mermaid diagrams, and graceful
//! parse-failure fallbacks, paired with a live `loom_core::openui::inspect_reply` telemetry readout.

use crate::side;
use crate::stories::ui_stage_frame;
use loom_app::bridge;
use loom_app::prose::{Body, Links, Weight, Wrap, markdown_with};
use loom_app::state::UiState;
use loom_app::theme;
use loom_app::view::openui::ActionTarget;
use loom_core::model::{Project, ProjectStatus};
use loom_core::openui;
use rune::{Cx, El, Story, col, row, text};

const MD_OPENUI_RECIPES: &str = r#"**Status:** Release 2.4 has 2 of 3 checks done and build latency is trending down.

```openui
root = Card([kpis, prog, checks], title: "Release 2.4 Scorecard", badge: "On track", badge_tone: "success")
kpis = Metrics([
  {label: "Pass rate", value: "99.4%", delta: "+0.6%", tone: "success", sparkline: [96.2, 97.4, 98.1, 98.9, 99.4]},
  {label: "P95 build", value: "39 s", delta: "-12%", tone: "success", sparkline: [48, 45, 42, 40, 39]},
  {label: "Open bugs", value: "1", delta: "-2", tone: "warning"}
])
prog = Progress(2, max: 3, label: "2 of 3 gates complete")
checks = Checklist([
  {label: "Unit tests", checked: true},
  {label: "UI regression scenes", checked: true},
  {label: "Final sign-off", checked: false}
])
```

**Options:** Pick a rollout plan or inspect the daily build trend below.

```openui
root = Card([tbl, trend, choice], title: "Rollout Plan & Build Trend", badge: "Decision", badge_tone: "warning")
tbl = Table(["Check", "State", "Latency"], [["Unit", "Passed", "18 s"], ["Canary", "[[In progress 40%]]", "39 s"], ["Prod", "Pending", "—"]], compact: true)
trend = Row([
  BarChart([["Mon", 48], ["Tue", 42], ["Wed", 39], ["Thu", 44], ["Fri", 35]], title: "Build time (s)", height: 72),
  ShareBar([{label: "Compile", value: 62, tone: "accent"}, {label: "Tests", value: 28, tone: "success"}, {label: "Lint", value: 10, tone: "warning"}], title: "Time share")
], gap: 12)
choice = Choice([
  {label: "Promote canary to 100%", description: "Rolls out across all regions.", badge: "Recommended", variant: "contrast", message: "Promote canary to 100%"},
  {label: "Hold at 10%", description: "Keep watching metrics for 30 minutes.", message: "Hold at 10%"},
  {label: "Roll back release", description: "Reverts every region to 2.3.", variant: "danger", confirm: "Reverts every region to release 2.3.", message: "Roll back release 2.4"}
], prompt: "Next step")
```
"#;

const MD_MERMAID_DIAGRAMS: &str = r#"**Architecture:** Requests flow from the client through the gateway to services and async workers.

```mermaid
flowchart LR
    Client --> Gateway
    Gateway --> Auth
    Gateway --> Orders
    Orders --> DB[(Postgres)]
    Orders --> Queue[[Events]]
    Queue --> Billing
```

**Handoff:** Coordinator dispatches work to the Hub and reports back when checks pass.

```mermaid
sequenceDiagram
    User->>Coordinator: Ship release
    Coordinator->>Hub: Start thread
    Hub-->>Coordinator: Gate green
```

**Lifecycle:** Orders move from draft through review before shipping or returning to draft.

```mermaid
stateDiagram-v2
    [*] --> Draft
    Draft --> Review
    Review --> Approved
    Review --> Rejected
    Rejected --> Draft
    Approved --> Shipped
```
"#;

const MD_PARSE_FALLBACKS: &str = r#"**Fallback check:** Unknown components, syntax errors, and invalid Mermaid blocks degrade cleanly to plain code without breaking sibling cards.

```openui
root = Chart([1, 2, 3])
```

```openui
root = Card([Text("unterminated string
```

```mermaid
not_a_real_diagram ???
```

**Recovery:** A valid OpenUI card below the broken blocks still renders natively.

```openui
root = Card([Notice("Sibling blocks stay intact when an earlier block falls back to code.", title: "Isolated failure", tone: "info")], title: "Healthy sibling card", badge: "Verified", badge_tone: "success")
```
"#;

const MD_MIXED_REPLY: &str = r#"**Summary:** One valid OpenUI card, one native Mermaid flow, and one parse-failure fallback in the same turn.

```openui
root = Card([Metrics([{label: "Visual blocks", value: "3", tone: "accent"}, {label: "Fallbacks", value: "1", tone: "warning"}])], title: "Turn Health", badge: "Mixed")
```

```mermaid
flowchart LR
    Reply --> OpenUI
    Reply --> Mermaid
    Reply --> Fallback
```

```openui
root = MissingWidget("graceful fallback")
```
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GenUiScene {
    OpenUiRecipes,
    MermaidDiagrams,
    ParseFallbacks,
    MixedReply,
}

impl GenUiScene {
    fn index(self) -> usize {
        match self {
            Self::OpenUiRecipes => 0,
            Self::MermaidDiagrams => 1,
            Self::ParseFallbacks => 2,
            Self::MixedReply => 3,
        }
    }

    fn from_index(i: usize) -> Self {
        match i {
            1 => Self::MermaidDiagrams,
            2 => Self::ParseFallbacks,
            3 => Self::MixedReply,
            _ => Self::OpenUiRecipes,
        }
    }

    fn markdown(self) -> &'static str {
        match self {
            Self::OpenUiRecipes => MD_OPENUI_RECIPES,
            Self::MermaidDiagrams => MD_MERMAID_DIAGRAMS,
            Self::ParseFallbacks => MD_PARSE_FALLBACKS,
            Self::MixedReply => MD_MIXED_REPLY,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::OpenUiRecipes => "OpenUI Recipes",
            Self::MermaidDiagrams => "Mermaid Diagrams",
            Self::ParseFallbacks => "Graceful Parse-Failure Fallbacks",
            Self::MixedReply => "Mixed Reply (OpenUI + Mermaid + Fallback)",
        }
    }
}

#[derive(Clone)]
pub struct GenUiRegressionLab {
    scene: GenUiScene,
    body: Body,
}

impl Default for GenUiRegressionLab {
    fn default() -> Self {
        Self { scene: GenUiScene::OpenUiRecipes, body: Body::Settled }
    }
}

pub fn story() -> Story<UiState> {
    Story::new("Components/GenUI Regression", init, view)
        .poll(bridge::poll)
        .side(side_panel)
        .variant("OpenUI Recipes", |s| set_scene(s, GenUiScene::OpenUiRecipes))
        .variant("Mermaid Diagrams", |s| set_scene(s, GenUiScene::MermaidDiagrams))
        .variant("Parse-Failure Fallbacks", |s| set_scene(s, GenUiScene::ParseFallbacks))
        .variant("Mixed (OpenUI + Mermaid + Fallback)", |s| set_scene(s, GenUiScene::MixedReply))
}

fn set_scene(s: &mut UiState, scene: GenUiScene) {
    if let Some(lab) = s.lab_mut::<GenUiRegressionLab>() {
        lab.scene = scene;
    }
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
    s.set_lab(GenUiRegressionLab::default());
    s
}

fn view(s: &UiState, cx: &mut Cx<UiState>) -> El {
    let k = theme::kit(cx.system_dark());
    let lab = s.lab::<GenUiRegressionLab>().cloned().unwrap_or_default();
    let md_src = lab.scene.markdown();
    let target = ActionTarget::coordinator("demo", ProjectStatus::Active);
    let links = Links::project(s, "demo");

    let mode_label = if k.dark { "Dark" } else { "Light" };
    let header = row()
        .key("genui-reg-header")
        .w_full()
        .justify_between()
        .center_y()
        .child(theme::heading(&k, lab.scene.title()))
        .child(theme::pill(&k, mode_label, k.c.text_accent));

    let rendered = theme::lifted_card(&k)
        .key("genui-reg-card")
        .padding(16.0)
        .gap(12.0)
        .child(header)
        .child(markdown_with(&k, md_src, "genui-reg", Wrap::Words, lab.body, Weight::Normal, &links, &target));

    ui_stage_frame(s, &k, theme::COLUMN, rendered, Vec::new())
}

fn side_panel(s: &UiState, cx: &mut Cx<UiState>) -> El {
    let k = theme::kit(cx.system_dark());
    let lab = s.lab::<GenUiRegressionLab>().cloned().unwrap_or_default();
    let metrics = openui::inspect_reply(lab.scene.markdown());

    let picker = side::segments(
        &k,
        "genui-reg-scene",
        "Regression scene",
        &["OpenUI", "Mermaid", "Fallbacks", "Mixed"],
        Some(lab.scene.index()),
        |s: &mut UiState, i, _| set_scene(s, GenUiScene::from_index(i)),
    );
    let streaming = side::switch_row(
        &k,
        "genui-reg-stream",
        "Streaming mode",
        lab.body == Body::Streaming,
        |s: &mut UiState| {
            if let Some(l) = s.lab_mut::<GenUiRegressionLab>() {
                l.body = if l.body == Body::Streaming { Body::Settled } else { Body::Streaming };
            }
        },
    );

    let fam_text = if metrics.families.is_empty() {
        "none".to_owned()
    } else {
        metrics.families.iter().map(|(f, n)| format!("{f}:{n}")).collect::<Vec<_>>().join(", ")
    };
    let telemetry = col()
        .key("genui-reg-telemetry")
        .w_full()
        .gap(4.0)
        .child(text(format!("openui: {} (err {})", metrics.openui_blocks, metrics.openui_errors)).font(k.ty.caption()).color(k.c.text_muted))
        .child(text(format!("mermaid: {} (err {})", metrics.mermaid_blocks, metrics.mermaid_errors)).font(k.ty.caption()).color(k.c.text_muted))
        .child(text(format!("fallbacks: {}", metrics.fallback_count)).font(k.ty.caption()).color(if metrics.fallback_count > 0 { k.c.warning.icon } else { k.c.success.icon }))
        .child(text(format!("families: {fam_text}")).font(k.ty.caption()).color(k.c.text_faint).wrap());

    col()
        .w_full()
        .gap(10.0)
        .child(side::section(&k, "Scene", [picker, streaming]))
        .child(side::section(&k, "Turn telemetry", [telemetry]))
}
