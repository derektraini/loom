//! Tier 1 lab: `Motion/Dither & Transitions` — Bayer dither field (`dither::Field`),
//! single-tone & braided Strand bars (`scope::bar`, `scope::braided_bar`, `scope::focus_edge_progress`,
//! `scope::fresh_home_scope`), launch mark & veil, and `theme::motion::appear` transitions.

use crate::side;
use crate::stories::stage_frame;
use loom_app::dither::{self, Field, Mode};
use loom_app::scope::{self, BraidFiber, BraidedScope, Inks, Tone};
use loom_app::theme;
use loom_core::model::DisplayState;
use rune::{Cx, El, Story, Tx, col, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

#[derive(Clone, Copy, PartialEq, Eq)]
enum MotionPreset {
    Quiet,
    Thinking,
    Tool,
    Waiting,
    Parked,
    Finished,
}

impl MotionPreset {
    const ALL: [MotionPreset; 6] = [
        MotionPreset::Quiet,
        MotionPreset::Thinking,
        MotionPreset::Tool,
        MotionPreset::Waiting,
        MotionPreset::Parked,
        MotionPreset::Finished,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|&m| m == self).unwrap_or(0)
    }

    fn mode(self, active: u32, frac: f32) -> Mode {
        match self {
            MotionPreset::Quiet => Mode::Quiet,
            MotionPreset::Thinking => Mode::Thinking,
            MotionPreset::Tool => Mode::Tool { active },
            MotionPreset::Waiting => Mode::Waiting,
            MotionPreset::Parked => Mode::Parked { frac },
            MotionPreset::Finished => Mode::Finished,
        }
    }

    fn scope_tone(self) -> Tone {
        match self {
            MotionPreset::Quiet => Tone::Queued,
            MotionPreset::Thinking => Tone::Thinking,
            MotionPreset::Tool => Tone::Working,
            MotionPreset::Waiting => Tone::Waiting,
            MotionPreset::Parked => Tone::Parked,
            MotionPreset::Finished => Tone::Ready,
        }
    }

    fn ink(self, k: &Kit) -> rune::Color {
        match self {
            MotionPreset::Quiet => k.c.text_muted,
            MotionPreset::Thinking | MotionPreset::Tool => k.c.text_accent,
            MotionPreset::Waiting => k.c.warning.icon,
            MotionPreset::Parked => k.c.text_muted,
            MotionPreset::Finished => k.c.success.icon,
        }
    }
}

pub struct MotionLab {
    preset: MotionPreset,
    active_tools: u32,
    parked_frac: f32,
    tension: f32,
    veil_cover: f32,
    paused: bool,
    show_appear_card: bool,
    field: Field,
    clock: f32,
    last_t: f64,
}

impl Default for MotionLab {
    fn default() -> Self {
        Self {
            preset: MotionPreset::Thinking,
            active_tools: 2,
            parked_frac: 0.55,
            tension: 0.45,
            veil_cover: 0.35,
            paused: false,
            show_appear_card: true,
            field: Field::at(Mode::Thinking),
            clock: 1.2,
            last_t: 0.0,
        }
    }
}

pub fn story() -> Story<MotionLab> {
    Story::new("Motion/Dither & Transitions", MotionLab::default, view)
        .poll(poll)
        .side(side_panel)
        .trigger('m', "Cycle dither mode", |s, _| {
            let next = (s.preset.index() + 1) % MotionPreset::ALL.len();
            s.preset = MotionPreset::ALL[next];
        })
        .trigger('a', "Toggle appear card", |s, _| {
            s.show_appear_card = !s.show_appear_card;
        })
        .variant("Bayer Field & Scopes", |_| {})
        .variant("Active Tool Weaving", |s| {
            s.preset = MotionPreset::Tool;
            s.active_tools = 3;
            s.field = Field::at(Mode::Tool { active: 3 });
        })
        .variant("Waiting & Parked Freeze", |s| {
            s.preset = MotionPreset::Waiting;
            s.field = Field::at(Mode::Waiting);
        })
        .variant("Fresh Home & Veil", |s| {
            s.tension = 0.85;
            s.veil_cover = 0.55;
        })
}

fn poll(s: &mut MotionLab, clock: f64, tx: &mut Tx) -> bool {
    let dt = (clock - s.last_t).clamp(0.0, 0.1) as f32;
    s.last_t = clock;
    if s.paused {
        return false;
    }
    let target = s.preset.mode(s.active_tools, s.parked_frac);
    s.field.retarget(target);
    let field_moving = s.field.step(dt.max(1.0 / 60.0));
    let scope_moving = s.preset.scope_tone().moves();
    if scope_moving || field_moving {
        s.clock = (s.clock + dt.max(1.0 / 60.0)) % 3600.0;
        tx.wake_at(clock + 1.0 / 30.0);
        return true;
    }
    false
}

fn dither_card(s: &MotionLab, k: &rune_kit::Kit, clk: Option<f32>, reduced: bool) -> El {
    let tone = s.preset.scope_tone();
    let ink = s.preset.ink(k);
    let frame = if reduced { s.field.still_frame() } else { s.field.frame() };
    theme::lifted_card(k)
        .key("motion-dither-card")
        .padding(14.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(theme::heading(k, "Inline Bayer field & single-tone Strand"))
                .child(dither::field(frame, k.c.text_muted, k.c.text_accent).key("motion-bayer-field")),
        )
        .child(text("Critically damped spring eases density, wave, pulse, and fill; Reduce Motion freezes to the still frame.").font(k.ty.caption()).color(k.c.text_muted).wrap())
        .child(
            col()
                .w_full()
                .radius(k.radius.lg)
                .fill(k.c.layer_02)
                .clip_rounded(k.radius.lg)
                .child(row().px(12.0).py(8.0).child(theme::faint(k, format!("Composer dot scope · {:?}", tone))))
                .child(scope::bar(tone, clk, 0.25, Inks::new(k, ink).rounded(k.radius.lg - 1.0), scope::COMPOSER_H)),
        )
}

fn braid_card(k: &rune_kit::Kit, clk: Option<f32>) -> El {
    let fibers = vec![
        BraidFiber { tone: Tone::Working, ink: theme::state_color(k, DisplayState::Working), seed: 0.11, slot: 0, phase: None },
        BraidFiber { tone: Tone::Waiting, ink: theme::state_color(k, DisplayState::WaitingOnYou), seed: 0.37, slot: 1, phase: None },
        BraidFiber { tone: Tone::Ready, ink: theme::state_color(k, DisplayState::ReadyForReview), seed: 0.61, slot: 2, phase: None },
        BraidFiber { tone: Tone::Failed, ink: theme::state_color(k, DisplayState::Failed), seed: 0.83, slot: 3, phase: None },
    ];
    let muted = k.c.text_muted;
    let dark = k.dark;
    let radius = k.radius.lg - 1.0;
    col()
        .w_full()
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .clip_rounded(k.radius.lg)
        .child(row().px(12.0).py(8.0).child(theme::faint(k, "Coordinator multi-thread braided Strand (Working + Waiting + Ready + Failed)")))
        .child(
            rune::canvas_with(move |size, _| {
                let (cols, rows) = scope::grid(size);
                BraidedScope { fibers: fibers.clone(), clock: clk, cols, rows }.shape(size, muted, dark, radius)
            })
            .w_full()
            .h(scope::COMPOSER_H),
        )
}

fn fresh_card(s: &MotionLab, k: &rune_kit::Kit) -> El {
    theme::lifted_card(k)
        .key("motion-fresh-card")
        .padding(14.0)
        .gap(10.0)
        .child(theme::heading(k, "Fresh Home ideation Strand & Launch mark"))
        .child(scope::fresh_home_scope(s.tension, k))
        .child(
            row()
                .w_full()
                .gap(16.0)
                .center_y()
                .child(dither::mark(64.0, 1.0 - s.veil_cover * 0.6, k.c.text_accent))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .padding(10.0)
                        .radius(k.radius.md)
                        .fill(k.c.layer_02)
                        .clip_rounded(k.radius.md)
                        .child(text("Checkout redesign").font(theme::serif_style(k, 20.0, 24.0, -0.35)).color(k.c.text_base))
                        .child(dither::veil(s.veil_cover, k.c.layer_02, k.c.text_accent).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))),
                ),
        )
}

fn appear_wrap(s: &MotionLab, k: &rune_kit::Kit) -> El {
    col().key("motion-appear-wrap").w_full().gap(8.0).children(s.show_appear_card.then(|| {
        theme::motion::appear(
            theme::lifted_card(k)
                .key("motion-appear-sample")
                .padding(12.0)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .center_y()
                        .child(text("Appear card (180 ms ease-out, scale 0.95)").font(k.ty.small_medium).color(k.c.text_base))
                        .child(
                            Button::new("Dismiss")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Small)
                                .on_press(|s: &mut MotionLab| s.show_appear_card = false)
                                .build(k)
                                .press_scale(theme::motion::PRESS_SCALE)
                                .key("motion-appear-dismiss"),
                        ),
                ),
            theme::motion::CARD,
        )
    }))
}

fn view(s: &MotionLab, cx: &mut Cx<MotionLab>) -> El {
    let k = theme::kit(cx.system_dark());
    let reduced = cx.is_reduced_motion();
    let clk = (!reduced && !s.paused).then_some(s.clock);
    let focus_row = theme::lifted_card(&k)
        .padding(12.0)
        .clip_rounded(k.radius.lg)
        .child(row().w_full().pb(4.0).child(text("Static 6 pt Strand focus edge (zero motion)").font(k.ty.small).color(k.c.text_base)))
        .child(scope::focus_edge_progress(k.c.text_accent, k.dark, None));

    let stack = col()
        .key("motion-lab")
        .w_full()
        .gap(14.0)
        .child(dither_card(s, &k, clk, reduced))
        .child(braid_card(&k, clk))
        .child(focus_row)
        .child(fresh_card(s, &k))
        .child(appear_wrap(s, &k));
    stage_frame(&k, theme::COLUMN, stack)
}

fn dither_section(s: &MotionLab, k: &rune_kit::Kit) -> El {
    let cur = s.preset.index();
    let mode = side::segments(k, "motion-mode-a", "Active phase", &["Quiet", "Think", "Tool"], (cur < 3).then_some(cur), |s: &mut MotionLab, i, _| {
        s.preset = MotionPreset::ALL[i];
    });
    let state_mode = side::segments(k, "motion-mode-b", "Settled tone", &["Wait", "Park", "Done"], (cur >= 3).then(|| cur - 3), |s: &mut MotionLab, i, _| {
        s.preset = MotionPreset::ALL[3 + i];
    });
    let tools = side::slider_row(
        k,
        side::SliderSpec { key: "motion-tools", label: "Active tool count", value: s.active_tools as f32, range: 1.0..=4.0, step: 1.0, readout: format!("{}", s.active_tools) },
        |s: &mut MotionLab, v, _| s.active_tools = v.round() as u32,
    );
    let parked = side::slider_row(
        k,
        side::SliderSpec { key: "motion-parked", label: "Parked refill fraction", value: s.parked_frac, range: 0.0..=1.0, step: 0.05, readout: format!("{:.0}%", s.parked_frac * 100.0) },
        |s: &mut MotionLab, v, _| s.parked_frac = v,
    );
    side::section(k, "Dither & Strand mode", [mode, state_mode, tools, parked])
}

fn emblem_section(s: &MotionLab, k: &rune_kit::Kit) -> El {
    let tension = side::slider_row(
        k,
        side::SliderSpec { key: "motion-tension", label: "Fresh Home tension", value: s.tension, range: 0.0..=1.0, step: 0.05, readout: format!("{:.2}", s.tension) },
        |s: &mut MotionLab, v, _| s.tension = v,
    );
    let veil = side::slider_row(
        k,
        side::SliderSpec { key: "motion-veil", label: "Dither veil cover", value: s.veil_cover, range: 0.0..=1.0, step: 0.05, readout: format!("{:.2}", s.veil_cover) },
        |s: &mut MotionLab, v, _| s.veil_cover = v,
    );
    let paused = side::switch_row(k, "motion-pause", "Pause stage simulation", s.paused, |s: &mut MotionLab| s.paused = !s.paused);
    let appear = side::switch_row(k, "motion-appear", "Show appear card", s.show_appear_card, |s: &mut MotionLab| s.show_appear_card = !s.show_appear_card);
    let reset = side::action_btn(k, "motion-reset", "Reset defaults", ButtonVariant::Outline, |s: &mut MotionLab, _: &mut Tx| {
        *s = MotionLab::default();
    });
    side::section(k, "Emblems & entrance", [tension, veil, paused, appear, spacer().h(2.0), reset])
}

fn side_panel(s: &MotionLab, cx: &mut Cx<MotionLab>) -> El {
    let k = theme::kit(cx.system_dark());
    col().w_full().gap(10.0).child(dither_section(s, &k)).child(emblem_section(s, &k))
}
