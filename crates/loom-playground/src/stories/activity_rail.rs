//! Tier 1 lab: `Components/Activity Rail` — hosts `loom_app::view::activity_rail::wrap` across
//! `Anchor::{Run, Prose, Card}`, `Mark::{Quiet, Failed, Waiting}`, phase/step labels, the
//! animated running head pulse + sweep, and live step-append transitions.

use crate::side;
use crate::stories::stage_frame;
use loom_app::theme;
use loom_app::view::activity_rail::{self, Anchor, Mark, Slot};
use loom_core::activity::{Label, Phase};
use rune::{Cx, El, Story, Tx, col, row, text};
use rune_kit::{ButtonVariant, Kit};

#[derive(Clone)]
struct RailEntry {
    id: u64,
    verb: String,
    object: String,
    detail: String,
    anchor: Anchor,
    mark: Mark,
    phase: Option<Phase>,
    step: &'static str,
    fresh: bool,
}

pub struct ActivityRailLab {
    entries: Vec<RailEntry>,
    head_running: bool,
    use_step_labels: bool,
    visible: usize,
    next_id: u64,
}

impl Default for ActivityRailLab {
    fn default() -> Self {
        Self {
            entries: vec![
                RailEntry {
                    id: 1,
                    verb: "Read".to_owned(),
                    object: "crates/loom-app/src/theme.rs".to_owned(),
                    detail: "180 lines · OKLab tokens".to_owned(),
                    anchor: Anchor::Run,
                    mark: Mark::Quiet,
                    phase: Some(Phase::Exploring),
                    step: "Inspect design tokens and palette hierarchy",
                    fresh: false,
                },
                RailEntry {
                    id: 2,
                    verb: "Edited".to_owned(),
                    object: "crates/loom-playground/src/side.rs".to_owned(),
                    detail: "+42 −6 · rune-kit controls".to_owned(),
                    anchor: Anchor::Run,
                    mark: Mark::Quiet,
                    phase: Some(Phase::Editing),
                    step: "Build custom rune-kit side panel helpers",
                    fresh: false,
                },
                RailEntry {
                    id: 3,
                    verb: "Ran".to_owned(),
                    object: "./bin/agent-cli checks".to_owned(),
                    detail: "14/14 static lints passed".to_owned(),
                    anchor: Anchor::Prose,
                    mark: Mark::Quiet,
                    phase: Some(Phase::Testing),
                    step: "Verify repo static lints and boundaries",
                    fresh: false,
                },
                RailEntry {
                    id: 4,
                    verb: "Report".to_owned(),
                    object: "Safeguards ready for review".to_owned(),
                    detail: "All four checks verified at current head".to_owned(),
                    anchor: Anchor::Card,
                    mark: Mark::Quiet,
                    phase: None,
                    step: "",
                    fresh: true,
                },
            ],
            head_running: true,
            use_step_labels: false,
            visible: 4,
            next_id: 5,
        }
    }
}

impl ActivityRailLab {
    fn append_step(&mut self) {
        let id = self.next_id;
        self.next_id += 1;
        for e in &mut self.entries {
            e.fresh = false;
        }
        self.entries.push(RailEntry {
            id,
            verb: "Ran".to_owned(),
            object: format!("cargo test -p loom-playground --test smoke_{id}"),
            detail: "2 passed · 0.4 s".to_owned(),
            anchor: Anchor::Run,
            mark: Mark::Quiet,
            phase: Some(Phase::Testing),
            step: "Run headless playground smoke assertions",
            fresh: true,
        });
        self.visible = self.entries.len();
        self.head_running = true;
    }
}

pub fn story() -> Story<ActivityRailLab> {
    Story::new("Components/Activity Rail", ActivityRailLab::default, view)
        .side(side_panel)
        .trigger('a', "Append fresh step", |s, _| s.append_step())
        .trigger('c', "Toggle head running", |s, _| s.head_running = !s.head_running)
        .variant("Mixed Turn (Running Head)", |_| {})
        .variant("All Settled", |s| s.head_running = false)
        .variant("Failed Run + Interrupted", |s| {
            s.head_running = false;
            if let Some(e) = s.entries.get_mut(2) {
                e.mark = Mark::Failed;
                e.detail = "failed (exit 101) · clippy lint".to_owned();
            }
            if let Some(e) = s.entries.get_mut(3) {
                e.mark = Mark::Waiting;
                e.object = "Waiting on user confirmation".to_owned();
            }
        })
        .variant("TodoWrite Step Labels", |s| {
            s.use_step_labels = true;
        })
}

fn view(s: &ActivityRailLab, cx: &mut Cx<ActivityRailLab>) -> El {
    let k = theme::kit(cx.system_dark());
    let reduced = cx.is_reduced_motion();
    let count = s.visible.min(s.entries.len());
    let shown = &s.entries[..count];
    let mut rail_col = col().key("activity-rail-list").w_full().pl(28.0).gap(theme::ENTRY_GAP);

    let mut prev_label: Option<String> = None;
    for (idx, e) in shown.iter().enumerate() {
        let label = if s.use_step_labels && !e.step.is_empty() {
            Some(Label::Step(e.step))
        } else {
            e.phase.map(Label::Phase)
        };
        let shown_label = match label {
            Some(l) if prev_label.as_deref() != Some(l.words()) => {
                prev_label = Some(l.words().to_owned());
                Some(l)
            }
            _ => None,
        };
        let is_last = idx + 1 == shown.len();
        let join = match (idx > 0, !is_last) {
            (false, false) => activity_rail::Join::Single,
            (false, true) => activity_rail::Join::Start,
            (true, true) => activity_rail::Join::Middle,
            (true, false) => activity_rail::Join::End,
        };
        let motion = match (e.fresh, reduced) {
            (false, _) => activity_rail::RailMotion::Static,
            (true, true) => activity_rail::RailMotion::FreshReduced,
            (true, false) => activity_rail::RailMotion::FreshAnimate,
        };
        let entry_el = render_entry(&k, e);
        rail_col = rail_col.child(activity_rail::wrap(
            &k,
            Slot {
                key: format!("lab-rail-{}", e.id),
                mark: e.mark,
                anchor: e.anchor,
                join,
                head: is_last && s.head_running,
                label: shown_label,
                max_w: theme::COLUMN,
                rhythm: theme::COMFORTABLE,
                motion,
            },
            entry_el,
        ));
    }

    stage_frame(&k, theme::COLUMN, rail_col)
}

fn render_entry(k: &Kit, e: &RailEntry) -> El {
    match e.anchor {
        Anchor::Run => row()
            .w_full()
            .min_h(24.0)
            .gap(6.0)
            .center_y()
            .child(text(e.verb.clone()).font(k.ty.small).color(k.c.text_muted).nowrap())
            .child(theme::meta_badge(k, None, theme::tech(k, e.object.clone()).color(k.c.text_base).nowrap()))
            .child(text(e.detail.clone()).font(k.ty.text_xsmall).color(if e.mark == Mark::Failed { k.c.danger.icon } else { k.c.text_faint }).wrap().grow(1.0).shrink().min_w(0.0)),
        Anchor::Prose => row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(text(format!("{} — {}", e.object, e.detail)).font(k.ty.body).color(k.c.text_base).wrap().grow(1.0).shrink().min_w(0.0))
            .children((e.mark == Mark::Failed).then(|| theme::pill(k, "Failed", k.c.danger.icon))),
        Anchor::Card => theme::lifted_card(k)
            .padding(12.0)
            .gap(4.0)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(text(e.object.clone()).font(k.ty.ui_medium).color(k.c.text_base))
                    .children((e.mark == Mark::Waiting).then(|| theme::pill(k, "Waiting on you", k.c.warning.icon))),
            )
            .child(text(e.detail.clone()).font(k.ty.caption()).color(k.c.text_muted).wrap()),
    }
}

fn side_panel(s: &ActivityRailLab, cx: &mut Cx<ActivityRailLab>) -> El {
    let k = theme::kit(cx.system_dark());
    let head = side::switch_row(&k, "rail-side-head", "Head entry running", s.head_running, |s: &mut ActivityRailLab| {
        s.head_running = !s.head_running;
    });
    let step = side::switch_row(&k, "rail-side-steps", "TodoWrite step labels", s.use_step_labels, |s: &mut ActivityRailLab| {
        s.use_step_labels = !s.use_step_labels;
    });
    let visible = side::slider_row(
        &k,
        side::SliderSpec {
            key: "rail-side-count",
            label: "Visible entries",
            value: s.visible as f32,
            range: 1.0..=(s.entries.len().max(1) as f32),
            step: 1.0,
            readout: format!("{} entries", s.visible.min(s.entries.len())),
        },
        |s: &mut ActivityRailLab, v, _| s.visible = v.round() as usize,
    );
    let append = side::action_btn(&k, "rail-side-append", "Append fresh step (A)", ButtonVariant::Outline, |s: &mut ActivityRailLab, _: &mut Tx| {
        s.append_step();
    });
    let reset = side::action_btn(&k, "rail-side-reset", "Reset rail", ButtonVariant::Ghost, |s: &mut ActivityRailLab, _: &mut Tx| {
        *s = ActivityRailLab::default();
    });
    col()
        .w_full()
        .gap(10.0)
        .child(side::section(&k, "Rail controls", [head, step, visible]))
        .child(side::section(&k, "Triggers", [append, reset]))
}
