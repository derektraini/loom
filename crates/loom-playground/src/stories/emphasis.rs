//! Tier 1 lab: `Components/Status Pills & Emphasis` — renders real `loom_app::prose::markdown_with`
//! and `loom_app::emphasis` across all seven pill groups, lead labels, scan marks, typed inline
//! code, `@t-NNNN` thread links, fenced code Copy buttons, and all nine `DisplayState`s.

use crate::side;
use crate::stories::ui_stage_frame;
use loom_app::bridge;
use loom_app::prose::{Body, Links, Weight, Wrap, markdown_with};
use loom_app::state::UiState;
use loom_app::theme;
use loom_app::view::openui::ActionTarget;
use loom_core::model::{DisplayState, Project, ProjectStatus, StateKind, ThreadMeta};
use rune::{Cx, El, Story, Tx, col, row};
use rune_kit::ButtonVariant;

#[derive(Clone)]
pub struct EmphasisLab {
    weight: Weight,
    body: Body,
    worst_case: bool,
    width: f32,
}

impl Default for EmphasisLab {
    fn default() -> Self {
        Self { weight: Weight::Normal, body: Body::Settled, worst_case: false, width: theme::COLUMN }
    }
}

pub fn story() -> Story<UiState> {
    Story::new("Components/Status Pills & Emphasis", init, view)
        .poll(bridge::poll)
        .side(side_panel)
        .trigger('q', "Toggle quiet pills", |s, _| {
            if let Some(lab) = s.lab_mut::<EmphasisLab>() {
                lab.weight = if lab.weight == Weight::Quiet { Weight::Normal } else { Weight::Quiet };
            }
        })
        .trigger('t', "Toggle streaming", |s, _| {
            if let Some(lab) = s.lab_mut::<EmphasisLab>() {
                lab.body = if lab.body == Body::Streaming { Body::Settled } else { Body::Streaming };
            }
        })
        .variant("All tones & labels", |_| {})
        .variant("Quiet (older reply)", |s| {
            if let Some(lab) = s.lab_mut::<EmphasisLab>() {
                lab.weight = Weight::Quiet;
            }
        })
        .variant("Streaming prose", |s| {
            if let Some(lab) = s.lab_mut::<EmphasisLab>() {
                lab.body = Body::Streaming;
            }
        })
        .variant("Worst-case wrap", |s| {
            if let Some(lab) = s.lab_mut::<EmphasisLab>() {
                lab.worst_case = true;
                lab.width = 400.0;
            }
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
        next_thread: 3,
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
    let pv = s.views.entry("demo".to_owned()).or_default();
    pv.threads.push(sample_thread("t-0001", "Fix flaky checkout total test", StateKind::ReadyForReview));
    pv.threads.push(sample_thread("t-0002", "Wire Apple Pay sheet", StateKind::WaitingOnYou));
    s.set_lab(EmphasisLab::default());
    s
}

fn sample_thread(id: &str, title: &str, state: StateKind) -> ThreadMeta {
    ThreadMeta {
        id: id.to_owned(),
        title: title.to_owned(),
        state: loom_core::model::ThreadState::from_old(state, ""),
        provider: "pi".to_owned(),
        native_session_id: String::new(),
        model: "claude-opus-5-5".to_owned(),
        effort: "medium".to_owned(),
        workspace: loom_core::model::Workspace::Research,
        cwd: "/tmp".to_owned(),
        origin: loom_core::model::ThreadOrigin::Coordinator,
        created: 0,
        updated: 0,
        turns: 1,
        started: true,
        memory_rev: String::new(),
        context_hash: String::new(),
        git: Default::default(),
        silenced_tests: Vec::new(),
        last_report: String::new(),
        cost_checkpoint_usd: 0.0,
        run_seq: 1,
        pending_prompt: false,
        allowed_tools: Vec::new(),
        prepared: true,
        limit_continued: false,
        retried: false,
        reseed: false,
        checkpoint_tree: None,
        steps: None,
        segments: Vec::new(),
        seed_packet: None,
        pr: None,
        pr_notices: Default::default(),
        work_secs: 0,
        imported: None,
        port_slot: None,
        coord_pending: false,
        user_driven: false,
        quiet: false,
        model_trail: Vec::new(),
        thinking_levels: Vec::new(),
        pending_model: None,
        model_notice: None,
        after: Vec::new(),
        waits: Vec::new(),
        no_reply: Vec::new(),
        safeguard_nudged_head: None,
        autopilot: None,
        autopilot_state: Default::default(),
        routed_by: Default::default(),
        initial_route: None,
        resume_key: None,
        start_oid: None,
        forked_from: None,
        spawned_from: None,
        idea_lineage: None,
        schedule_job_id: None,
        run_spend_usd: 0.0,
    }
}

fn sample_markdown(worst_case: bool) -> &'static str {
    if worst_case {
        "**Finding:** [[Blocked]] [[Needs you · 2 decisions]] [[Passed 212/212]] [[Destructive]] [[Implement]] [[Owned]] [[New]]\n\n\
         VeryLongUnbreakableTokenInsideProse `crates/loom-app/src/playground/stories/emphasis_stress_test_fixture_path.rs` wraps cleanly at `5923ms` with `\"Pay now\"`.\n\n\
         **Next:** See @t-0001 and @t-0002, then check `https://example.com/issues/123`.\n\
         ✓ Token contrast verified → Ready\n\
         ✗ Missing border check"
    } else {
        "**Status:** [[Passed 42/42]] [[Needs you · 1 decision]] [[Blocked]] [[Destructive]]\n\n\
         **Kind & Context:** [[Investigate]] [[Implement]] [[Qualify]] [[Owned]] [[Shared]] [[New]] [[Inferred]]\n\n\
         **Evidence:** Updated `crates/loom-app/src/theme.rs` in `182ms` with label `\"Pay now\"`. Thread @t-0001 is ready while @t-0002 waits; see https://example.com/issues/123.\n\n\
         - ✓ Static lints pass → **Next:** Run `./bin/agent-cli gate --changed`\n\
         - ✗ Legacy branch missing\n\n\
         ```sh\n\
         ./bin/agent-cli playground components-status-pills-emphasis\n\
         ```"
    }
}

fn view(s: &UiState, cx: &mut Cx<UiState>) -> El {
    let k = theme::kit(cx.system_dark());
    let lab = s.lab::<EmphasisLab>().cloned().unwrap_or_default();
    let links = Links::project(s, "demo");
    let md = markdown_with(
        &k,
        sample_markdown(lab.worst_case),
        "lab-emphasis",
        Wrap::Anywhere,
        lab.body,
        lab.weight,
        &links,
        &ActionTarget::coordinator("demo", ProjectStatus::Active),
    );
    let prose_card = theme::lifted_card(&k)
        .key("emphasis-prose-card")
        .padding(14.0)
        .gap(10.0)
        .child(theme::heading(&k, "Agent prose emphasis (real prose::markdown_with)"))
        .child(md);

    let all_states = [
        DisplayState::Working,
        DisplayState::Merging,
        DisplayState::WaitingOnYou,
        DisplayState::ParkedOnLimit { manual: true },
        DisplayState::ParkedOnLimit { manual: false },
        DisplayState::Failed,
        DisplayState::ReadyForReview,
        DisplayState::Queued,
        DisplayState::Stopped,
        DisplayState::Done,
    ];
    let state_chips = row()
        .w_full()
        .gap(6.0)
        .flex_wrap()
        .children(all_states.into_iter().map(|st| theme::pill(&k, st.label(), theme::state_color(&k, st))));
    let states_card = theme::lifted_card(&k)
        .key("emphasis-states-card")
        .padding(14.0)
        .gap(8.0)
        .child(theme::heading(&k, "Canonical DisplayState pills (The Five Inks Rule)"))
        .child(state_chips);

    ui_stage_frame(s, &k, lab.width, col().w_full().gap(14.0).child(prose_card).child(states_card), Vec::new())
}

fn side_panel(s: &UiState, cx: &mut Cx<UiState>) -> El {
    let k = theme::kit(cx.system_dark());
    let lab = s.lab::<EmphasisLab>().cloned().unwrap_or_default();
    let quiet = side::switch_row(&k, "emph-quiet", "Quiet (older reply)", lab.weight == Weight::Quiet, |s: &mut UiState| {
        if let Some(l) = s.lab_mut::<EmphasisLab>() {
            l.weight = if l.weight == Weight::Quiet { Weight::Normal } else { Weight::Quiet };
        }
    });
    let streaming = side::switch_row(&k, "emph-stream", "Streaming prose", lab.body == Body::Streaming, |s: &mut UiState| {
        if let Some(l) = s.lab_mut::<EmphasisLab>() {
            l.body = if l.body == Body::Streaming { Body::Settled } else { Body::Streaming };
        }
    });
    let worst = side::switch_row(&k, "emph-worst", "Worst-case wrap", lab.worst_case, |s: &mut UiState| {
        if let Some(l) = s.lab_mut::<EmphasisLab>() {
            l.worst_case = !l.worst_case;
        }
    });
    let width = side::slider_row(
        &k,
        side::SliderSpec {
            key: "emph-width",
            label: "Prose column width",
            value: lab.width,
            range: 300.0..=theme::COLUMN,
            step: 20.0,
            readout: format!("{:.0} pt", lab.width),
        },
        |s: &mut UiState, v, _| {
            if let Some(l) = s.lab_mut::<EmphasisLab>() {
                l.width = v;
            }
        },
    );
    let copy = side::copy_btn(&k, "emph-copy", "Copy sample Markdown", |s: &UiState| {
        let worst = s.lab::<EmphasisLab>().is_some_and(|l| l.worst_case);
        sample_markdown(worst).to_owned()
    });
    let reset = side::action_btn(&k, "emph-reset", "Reset defaults", ButtonVariant::Outline, |s: &mut UiState, _: &mut Tx| {
        s.set_lab(EmphasisLab::default());
    });
    col()
        .w_full()
        .gap(10.0)
        .child(side::section(&k, "Prose options", [quiet, streaming, worst, width]))
        .child(side::section(&k, "Actions", [copy, reset]))
}
