//! The dot scope: Loom's bottom-bar state signal. Three to four asymmetric digital filaments weave
//! along a solid, recessed track at a surface's bottom edge (the composers, queue cards and rows),
//! drawn as a luminous bed of dots inspired by Hex's `dot_scope` optics (`src/rune_hud/dot_scope`)
//! and Destiny 2's Strand lifecycle:
//!
//! - **Asymmetric filaments:** four independent strands with incommensurate frequencies
//!   (`0.92`, `1.47`, `2.13`, `0.61` + golden-ratio harmonics), distinct phase speeds and vertical
//!   biases so they never close into repeating symmetric `∞` chain links. Steep stretches dim like
//!   a CRT beam (`0.45 + 0.55 / sqrt(1 + 0.22 slope²)`), and organic crossings flare hot-core.
//! - **Lifecycle from ideation to completion:** loose drifting raw filaments (`Queued`), lengthening
//!   and gathering (`Thinking`), pulling taut and interlacing with traveling surges (`Working`),
//!   pinched taut around a held suspension knot (`Waiting`), woven to a stop point (`Parked`),
//!   snapped and frayed apart (`Failed`), converged into a unified calm cord (`Ready`), and settled
//!   into a quiet finished wire (`Merged`).
//! - **Dual-decay phosphor & dot optics:** exact distance to each strand (three subsamples a column)
//!   plus a two-speed phosphor (`0.15 s` head, `0.60 s` tail) sampled from recent lags ([`LAGS`]),
//!   variable dot radius (`(0.24 + 0.18 power^0.6) pitch`), hot-core incandescence, subtle 2x halo,
//!   and a quiet unlit dot bed.
//!
//! Only the single focal centre composer moves (when Working or Thinking on `Screen::Main`).
//! Queue `Needs you` cards render still lifecycle pictures (`Waiting`, `Ready`, `Failed`,
//! `Parked`), and `In progress` rows stay compact without a bar so peripheral chrome never
//! competes with the reading column (Single Focal Strand + Still Surface Rule). Reduce Motion
//! shows active states as a still woven frame.

use loom_core::model::DisplayState;
use rune::{Color, El, Shape};
use std::f32::consts::TAU;

/// Dot pitch of the bars, in points.
pub const PITCH: f32 = 2.8;
/// The composer's bar: seven rows of dots (four asymmetric filaments).
pub const COMPOSER_H: f32 = 22.0;
/// Queue cards and In progress rows' bar: five rows of dots (three asymmetric filaments).
pub const CARD_H: f32 = 16.0;
/// Active focus rows and page strips' slim bottom Strand edge: two rows of dots, static.
pub const FOCUS_H: f32 = 6.0;
/// Subsamples of each filament per dot column, for exact distance (Hex's `SUB`).
const SUB: usize = 3;
/// How far back the phosphor looks, in seconds. Dense near 0 for the head, sparse to the tail.
const LAGS: [f32; 5] = [0.0, 0.05, 0.12, 0.26, 0.5];
const HEAD_DECAY: f32 = 0.15;
const TAIL_DECAY: f32 = 0.60;
/// Soft shoulder light either side of a filament, tuned so bars stay crisp at 16–22 pt.
const GLOW: f32 = 0.32;

/// One asymmetric filament's parameters. Irrational frequency ratios prevent symmetric chain ovals.
#[derive(Clone, Copy)]
struct Fiber {
    f1: f32,
    f2: f32,
    spd: f32,
    ph: f32,
    bias: f32,
    weight: f32,
    surge: f32,
}

const FIBERS: [Fiber; 4] = [
    Fiber { f1: 0.92, f2: 1.618, spd: 1.00, ph: 0.3, bias: -0.10, weight: 1.00, surge: 0.42 },
    Fiber { f1: 1.47, f2: 2.310, spd: -0.78, ph: 2.1, bias: 0.14, weight: 0.86, surge: -0.34 },
    Fiber { f1: 2.13, f2: 0.710, spd: 1.34, ph: 4.4, bias: -0.04, weight: 0.68, surge: 0.58 },
    Fiber { f1: 0.61, f2: 1.890, spd: -0.45, ph: 1.2, bias: 0.06, weight: 0.48, surge: 0.22 },
];

/// Physical lifecycle parameters for one tone.
#[derive(Clone, Copy)]
struct Phase {
    spread: f32,
    tightness: f32,
    continuity: f32,
    speed: f32,
    energy: f32,
    cut: f32,
    sever: f32,
    knot: f32,
    knot_amt: f32,
    tangle: f32,
}

/// Duration of the one-shot Landing Convergence Pulse in seconds (Callback 01).
pub const LANDING_PULSE_SECS: f64 = 0.6;
/// Horizontal nexus coordinate (`u = 0.56`, echoing Icon A) for the Landing Convergence Pulse.
pub const LANDING_NEXUS_U: f32 = 0.56;
/// Horizontal knot coordinate (`u = 0.50`) for Merge Conflict Tangle geometry (Callback 02).
pub const TANGLE_KNOT_U: f32 = 0.50;
/// Target alignment ease (`0..1`) when hovering a Rebase/Retry action for a tangled conflict.
pub const TANGLE_HOVER_TARGET: f32 = 0.65;
/// One-shot 600 ms Landing Convergence Pulse state tracked on `UiState`.
#[derive(Clone, Debug, PartialEq)]
pub struct LandingPulse {
    pub slug: String,
    /// `Some(tid)` for an open thread's composer, or `None` for the Coordinator composer.
    pub tid: Option<String>,
    pub started_at: f64,
}

/// What the bar says: one tone per lifecycle phase and state ink.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    /// Active weaving: asymmetric filaments pull taut, interlace rapidly and flare at crossings.
    Working,
    /// Gathering: filaments lengthen and draw together with slower traveling surges.
    Thinking,
    /// Suspended: frozen taut mid-weave around one luminous amber knot (`u = 0.58`).
    Waiting,
    /// Tangled (merge conflict): continuous Failed Red filaments cross-bound in a still knot at
    /// `u = 0.50`, distinct from snapped-and-frayed [`Tone::Failed`] and amber [`Tone::Waiting`].
    Tangled,
    /// Woven complete: all filaments converge into one calm, unified luminous cord.
    Ready,
    /// Severed: filaments snap mid-bar and fray apart into whipping broken strands.
    Failed,
    /// Ideation: loose, fragmented raw filaments resting on the dot bed.
    Queued,
    /// Paused: woven cleanly to the stop point, trailing into loose wisps beyond.
    Parked,
    /// Settled: quiet, low-intensity finished wire.
    Merged,
}

impl Tone {
    pub fn of(d: DisplayState) -> Tone {
        match d {
            DisplayState::Working | DisplayState::Merging => Tone::Working,
            DisplayState::WaitingOnYou | DisplayState::ParkedOnLimit { manual: true } => Tone::Waiting,
            DisplayState::ParkedOnLimit { manual: false } => Tone::Parked,
            DisplayState::ReadyForReview => Tone::Ready,
            DisplayState::Failed => Tone::Failed,
            DisplayState::Queued => Tone::Queued,
            DisplayState::Stopped | DisplayState::Done => Tone::Merged,
        }
    }
    /// Whether the bar moves in this tone (and so asks for frames).
    pub fn moves(self) -> bool {
        matches!(self, Tone::Working | Tone::Thinking)
    }
    fn phase(self) -> Phase {
        match self {
            Tone::Queued => Phase { spread: 0.96, tightness: 0.22, continuity: 0.44, speed: 0.0, energy: 0.56, cut: 1.0, sever: -1.0, knot: -1.0, knot_amt: 0.0, tangle: 0.0 },
            Tone::Thinking => Phase { spread: 0.86, tightness: 0.62, continuity: 0.88, speed: 0.52, energy: 0.68, cut: 1.0, sever: -1.0, knot: -1.0, knot_amt: 0.0, tangle: 0.0 },
            Tone::Working => Phase { spread: 0.82, tightness: 0.95, continuity: 1.00, speed: 1.05, energy: 1.02, cut: 1.0, sever: -1.0, knot: -1.0, knot_amt: 0.0, tangle: 0.0 },
            Tone::Waiting => Phase { spread: 0.74, tightness: 0.92, continuity: 1.00, speed: 0.0, energy: 0.82, cut: 1.0, sever: -1.0, knot: 0.58, knot_amt: 1.0, tangle: 0.0 },
            Tone::Tangled => Phase { spread: 0.88, tightness: 0.94, continuity: 1.00, speed: 0.0, energy: 0.88, cut: 1.0, sever: -1.0, knot: -1.0, knot_amt: 0.0, tangle: 1.0 },
            Tone::Parked => Phase { spread: 0.78, tightness: 0.85, continuity: 1.00, speed: 0.0, energy: 0.76, cut: 0.46, sever: -1.0, knot: 0.46, knot_amt: 0.7, tangle: 0.0 },
            Tone::Failed => Phase { spread: 0.92, tightness: 0.72, continuity: 1.00, speed: 0.0, energy: 0.84, cut: 1.0, sever: 0.50, knot: -1.0, knot_amt: 0.0, tangle: 0.0 },
            Tone::Ready => Phase { spread: 0.24, tightness: 1.00, continuity: 1.00, speed: 0.0, energy: 0.72, cut: 1.0, sever: -1.0, knot: -1.0, knot_amt: 0.0, tangle: 0.0 },
            Tone::Merged => Phase { spread: 0.14, tightness: 1.00, continuity: 1.00, speed: 0.0, energy: 0.36, cut: 1.0, sever: -1.0, knot: -1.0, knot_amt: 0.0, tangle: 0.0 },
        }
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
fn bump(d: f32, w: f32) -> f32 {
    (-(d / w) * (d / w)).exp()
}
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn eval_fiber_wave(f: &Fiber, idx: usize, u: f32, cycles: f32, tt: f64, w: [f32; 3]) -> f32 {
    let tau64 = std::f64::consts::TAU;
    let u64 = u as f64;
    let w1 = (tau64 * f.f1 as f64 * cycles as f64 * u64 - tt * f.spd as f64 * w[0] as f64 + f.ph as f64).sin() as f32;
    let w2 = (tau64 * f.f2 as f64 * cycles as f64 * u64 + tt * f.spd as f64 * w[1] as f64 - f.ph as f64 * 1.7).sin() as f32;
    let drift = (tau64 * 0.43 * u64 + tt * 0.35 * if idx % 2 == 1 { 1.0 } else { -1.0 } + f.ph as f64).sin() as f32;
    0.62 * w1 + 0.38 * w2 + w[2] * drift
}

fn eval_tangle(tangle: f32, u: f32, idx: usize, ph: f32, untangle: f32, amp: f32) -> (f32, f32, f32) {
    if tangle <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let env = bump(u - TANGLE_KNOT_U, 0.115);
    let dir = if idx.is_multiple_of(2) { 1.0 } else { -1.0 };
    let twist = (TAU * (4.6 * (u - TANGLE_KNOT_U) * dir) + ph).sin() * env * amp * (1.0 - 0.78 * untangle);
    let cinch = bump(u - TANGLE_KNOT_U, 0.036) * (1.0 - 0.68 * untangle);
    (twist, cinch, cinch * 0.92 + env * 0.24 * (1.0 - 0.5 * untangle))
}

fn eval_sever(sever: f32, u: f32, idx: usize, scale: f32, amp: [f32; 2]) -> (f32, f32) {
    if sever <= 0.0 || u <= sever {
        return (0.0, 1.0);
    }
    let past = (u - sever) / (1.0 - sever);
    let dir = if idx.is_multiple_of(2) { 1.0 } else { -1.0 } * scale;
    let whip = dir * past.powf(0.85) * amp[0] + amp[1] * (u * 29.0 + idx as f32 * 2.3).sin() * past;
    let fade = (1.0 - smoothstep(0.05, 0.85, past)) * if (u * 42.0 + idx as f32 * 3.1).sin() > 0.15 { 0.18 } else { 0.9 };
    (whip, fade)
}

fn eval_fiber_masks(f: &Fiber, p: Phase, u: f32, idx: usize, tt: f64, active: bool, strides: [f32; 2]) -> (f32, f32, f32) {
    let tau64 = std::f64::consts::TAU;
    let seg_mask = if p.continuity < 0.98 {
        let seg = 0.5 + 0.5 * (tau64 * (u as f64 * (2.6 + idx as f64 * strides[0] as f64) - tt * 0.25 * f.spd as f64) + f.ph as f64 * 2.0).sin() as f32;
        smoothstep(1.0 - p.continuity, 1.0 - p.continuity + 0.25, seg)
    } else {
        1.0
    };
    let cut_mask = if p.cut < 0.99 && u > p.cut {
        let past = (u - p.cut) / (1.0 - p.cut);
        let seg = 0.5 + 0.5 * (TAU * (u * 3.4 + idx as f32 * 1.3)).sin();
        0.24 * smoothstep(0.45, 0.8, seg) * (1.0 - 0.5 * past)
    } else {
        1.0
    };
    let surge = if active {
        let sp = 0.55 + idx as f32 * strides[1];
        let s_pos = (tt * f.surge as f64).rem_euclid(sp as f64) as f32;
        let ds = (u - s_pos + sp / 2.0).rem_euclid(sp) - sp / 2.0;
        bump(ds, 0.085) * 0.85
    } else {
        0.0
    };
    (seg_mask, cut_mask, surge)
}

fn apply_slope_dimming(ys: &[f32], br: &mut [f32], sub: usize) {
    let n = ys.len();
    for s in 0..n {
        let slope = (ys[(s + 1).min(n - 1)] - ys[s.saturating_sub(1)]) * sub as f32 * 0.5;
        br[s] *= 0.45 + 0.55 / (1.0 + 0.22 * slope * slope).sqrt();
    }
}

fn sample_scope_dot(i: usize, j: usize, cols: usize, samples: usize, num_f: usize, weights: &[[f32; 2]], pasts: &[Vec<(Vec<f32>, Vec<f32>)>]) -> [f32; 2] {
    let dx = 1.0 / SUB as f32;
    let (s0, s1) = (i.saturating_sub(1) * SUB, ((i + 1) * SUB).min(samples - 1));
    let (mut inv_now, mut head, mut tail, mut now_sum) = (1.0f32, 0.0f32, 0.0f32, 0.0f32);
    for (n, (w, past)) in weights.iter().zip(pasts).enumerate() {
        for (ys, br) in past.iter().take(num_f) {
            if n > 0 {
                let slope = (ys[(i + 1).min(cols - 1)] - ys[i.saturating_sub(1)]) * 0.5;
                let d = (j as f32 - ys[i]) / (1.0 + slope * slope).sqrt();
                if d.abs() < 2.0 {
                    let core = (-(d * d) / 0.25).exp() * br[i];
                    head = head.max(core * w[0]);
                    tail = tail.max(core * w[1]);
                }
                continue;
            }
            let (lo, hi) = ys[s0..=s1].iter().fold((f32::MAX, f32::MIN), |(a, b), &y| (a.min(y), b.max(y)));
            let gap = (lo - j as f32).max(j as f32 - hi);
            if gap > 2.0 {
                let inst = (GLOW * (-gap / 0.8).exp() * br[i * SUB]).min(1.0);
                inv_now *= 1.0 - inst;
                now_sum += inst;
                continue;
            }
            let (mut best, mut nearest) = (f32::MAX, i * SUB);
            for s in s0..s1 {
                let (ay, dy) = (ys[s], ys[s + 1] - ys[s]);
                let (px, py) = (i as f32 - s as f32 * dx, j as f32 - ay);
                let q = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                let (ex, ey) = (px - q * dx, py - q * dy);
                let d2 = ex * ex + ey * ey;
                if d2 < best {
                    (best, nearest) = (d2, s);
                }
            }
            let b = br[nearest];
            let on_beam = (-best / 0.25).exp();
            let core = on_beam * b;
            let inst = ((on_beam + GLOW * (-best.sqrt() / 0.8).exp()).min(1.25) * b).min(1.0);
            inv_now *= 1.0 - inst;
            now_sum += inst;
            head = head.max(core * w[0]);
            tail = tail.max(core * w[1]);
        }
    }
    let total = (1.0 - inv_now).max(head).max(0.55 * tail);
    [total.clamp(0.0, 1.0), (now_sum / total.max(1e-4)).min(1.0)]
}

/// Chroma-preserving deep core for light-mode Strand dots: darkens OKLab lightness (`L * 0.84`)
/// while lifting OKLab chroma (`a * 1.12`, `b * 1.12`) instead of desaturating toward black.
pub(crate) fn light_core(ink: Color) -> Color {
    let [l, a, b, alpha] = ink.to_oklab();
    Color::from_oklab([(l * 0.84).clamp(0.0, 1.0), a * 1.12, b * 1.12, alpha])
}

/// The dot grid that fits a bar of `size` points.
pub fn grid(size: [f32; 2]) -> (usize, usize) {
    (((size[0] - 6.0) / PITCH).floor().max(8.0) as usize, ((size[1] - 1.0) / PITCH).floor().max(2.0) as usize)
}

/// One picture of the bar: what it shows, when, and on how many dots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scope {
    pub tone: Tone,
    /// Seconds on the scope clock, or `None` for the still picture (Reduce Motion, fixtures).
    pub clock: Option<f32>,
    /// Continuously integrated phase (from [`PhaseTracker`]); when `None`, falls back to
    /// `clock * tone.speed` for direct unit-test construction.
    pub phase: Option<f64>,
    /// Sets each bar's phase apart, so two working cards never move in step.
    pub seed: f32,
    pub cols: usize,
    pub rows: usize,
    /// Optional alignment ease (`0.0` at rest -> up to [`TANGLE_HOVER_TARGET`] on Rebase/Retry hover)
    /// for [`Tone::Tangled`]. Always `0.0` for non-tangled tones and under Reduce Motion.
    pub untangle: f32,
}

impl Scope {
    fn moving(&self) -> bool {
        self.tone.moves() && self.clock.is_some()
    }

    fn fiber_count(&self) -> usize {
        if self.rows <= 5 { 3 } else { 4 }
    }

    /// The asymmetric filaments at integrated phase offset `phase_adv`: their row position and
    /// brightness at `sub` samples a column, including CRT slope dimming and organic crossing flares.
    fn strands(&self, phase_adv: f64, sub: usize) -> Vec<(Vec<f32>, Vec<f32>)> {
        let samples = (self.cols - 1) * sub + 1;
        let width = (self.cols as f32 - 1.0) * PITCH;
        let cycles = (1.35 * (width / 180.0)).clamp(1.1, 3.6);
        let p = self.tone.phase();
        let num_f = self.fiber_count();
        let tt: f64 = if self.moving() { self.seed as f64 * 8.0 + phase_adv } else { 2.35 + self.seed as f64 * 1.6 };
        let mut out: Vec<(Vec<f32>, Vec<f32>)> = (0..num_f).map(|k| self.sample_fiber(k, samples, sub, cycles, tt)).collect();
        for s in 0..samples {
            for a in 0..num_f {
                for b in (a + 1)..num_f {
                    let gap = (out[a].0[s] - out[b].0[s]).abs();
                    if gap < 0.65 {
                        let flare = (1.0 - gap / 0.65) * 0.34 * p.tightness * p.energy;
                        out[a].1[s] += flare;
                        out[b].1[s] += flare;
                    }
                }
            }
        }
        out
    }

    fn sample_fiber(&self, k: usize, samples: usize, sub: usize, cycles: f32, tt: f64) -> (Vec<f32>, Vec<f32>) {
        let mid = (self.rows as f32 - 1.0) / 2.0;
        let half = (mid - 0.2).max(0.75);
        let p = self.tone.phase();
        let active = self.moving();
        let f = FIBERS[k];
        let (mut ys, mut br) = (vec![0.0; samples], vec![0.0; samples]);
        let untangle = if p.tangle > 0.0 { self.untangle.clamp(0.0, 1.0) } else { 0.0 };
        let spread = if p.tangle > 0.0 { lerp(p.spread, 0.34, untangle * 0.72) } else { p.spread };
        for s in 0..samples {
            let u = s as f32 / (samples - 1) as f32;
            let ends = smoothstep(0.0, 0.055, u).min(smoothstep(0.0, 0.055, 1.0 - u));
            let wave = eval_fiber_wave(&f, k, u, cycles, tt, [1.6, 0.9, 0.25]);
            let knot_pin = if p.knot >= 0.0 { bump(u - p.knot, 0.045) * p.knot_amt } else { 0.0 };
            let (tangle_twist, tangle_cinch, tangle_glow) = eval_tangle(p.tangle, u, k, f.ph, untangle, 1.15);
            let (sever_whip, sever_fade) = eval_sever(p.sever, u, k, 1.0 + 0.35 * k as f32, [1.45, 0.35]);
            let raw_y = (wave + f.bias * (1.4 - p.tightness)) * spread + tangle_twist;
            let pinched_y = raw_y * (1.0 - 0.88 * knot_pin.max(tangle_cinch)) + sever_whip;
            ys[s] = mid + half * (pinched_y / 0.95).tanh() * ends;
            let (seg_mask, cut_mask, surge) = eval_fiber_masks(&f, p, u, k, tt, active, [0.9, 0.13]);
            let sever_spark = if p.sever > 0.0 { bump(u - p.sever, 0.022) * 0.95 } else { 0.0 };
            br[s] = f.weight * (0.42 + surge) * p.energy * seg_mask * cut_mask * sever_fade * (0.45 + 0.55 * ends)
                + knot_pin * 0.95
                + tangle_glow
                + sever_spark;
        }
        apply_slope_dimming(&ys, &mut br, sub);
        (ys, br)
    }

    /// Each dot's `(power, freshness)`, row by row: how lit it is, and how much of that light is
    /// the filaments now rather than the phosphor holding where they were. Still tones are cached
    /// across frames; moving frames compute directly so they never evict still lifecycle cards.
    pub fn dots(&self) -> std::rc::Rc<Vec<[f32; 2]>> {
        if self.moving() || (self.tone == Tone::Tangled && self.untangle > 0.0) {
            return std::rc::Rc::new(self.compute());
        }
        type ScopeCache = Vec<(Scope, std::rc::Rc<Vec<[f32; 2]>>)>;
        thread_local! {
            static SEEN: std::cell::RefCell<ScopeCache> = const { std::cell::RefCell::new(Vec::new()) };
        }
        if let Some(hit) = SEEN.with(|c| c.borrow().iter().find(|(s, _)| s == self).map(|(_, d)| d.clone())) {
            return hit;
        }
        let d = std::rc::Rc::new(self.compute());
        SEEN.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= 24 {
                c.remove(0);
            }
            c.push((*self, d.clone()));
        });
        d
    }

    fn compute(&self) -> Vec<[f32; 2]> {
        let (cols, rows) = (self.cols, self.rows);
        let num_f = self.fiber_count();
        let lags: &[f32] = if self.moving() { &LAGS } else { &LAGS[..1] };
        let speed = self.tone.phase().speed as f64;
        let base_phase = self.phase.unwrap_or_else(|| self.clock.unwrap_or(0.0) as f64 * speed);
        let pasts: Vec<_> = lags.iter().enumerate().map(|(n, lag)| self.strands(base_phase - *lag as f64 * speed, if n == 0 { SUB } else { 1 })).collect();
        let weights: Vec<[f32; 2]> = lags.iter().map(|lag| [(-lag / HEAD_DECAY).exp(), (-lag / TAIL_DECAY).exp()]).collect();
        let samples = (cols - 1) * SUB + 1;
        let mut out = vec![[0.0; 2]; cols * rows];
        for j in 0..rows {
            for i in 0..cols {
                out[j * cols + i] = sample_scope_dot(i, j, cols, samples, num_f, &weights, &pasts);
            }
        }
        out
    }

    /// The bar's dots as a shape on `size`, from `ink` (the state's colour) to its hot core. Dots
    /// outside bottom corners rounded by `corner` are left out, so none sit on a surface's edge.
    pub fn shape(&self, size: [f32; 2], ink: Color, dark: bool, corner: f32) -> Shape {
        let mut shape = Shape::with_capacity(self.cols * self.rows + self.cols);
        if size[0] <= 0.0 || size[1] <= 0.0 {
            return shape;
        }
        let core = if dark { ink.mix(Color::WHITE, 0.52) } else { light_core(ink) };
        let (unlit, full, curve, halo) = if dark { (0.085, 0.92, 0.78, 0.15) } else { (0.08, 0.98, 0.52, 0.14) };
        let (cx0, cy0) = (size[0] / 2.0, size[1] / 2.0);
        let (ox, oy) = ((self.cols as f32 - 1.0) / 2.0, (self.rows as f32 - 1.0) / 2.0);
        let half_h = (size[1] / 2.0).max(1.0);
        for (n, &[power, fresh]) in self.dots().iter().enumerate() {
            let (i, j) = (n % self.cols, n / self.cols);
            let (cx, cy) = (cx0 + (i as f32 - ox) * PITCH, cy0 + (j as f32 - oy) * PITCH);
            if corner > 0.0 && cy > size[1] - corner {
                let qx = (corner - cx).max(cx - (size[0] - corner)).max(0.0);
                if qx > 0.0 && qx.hypot(cy - (size[1] - corner)) > corner - 1.5 {
                    continue;
                }
            }
            let floor = unlit * (1.0 - 0.5 * smoothstep(0.35, 0.95, (cy - cy0).abs() / half_h));
            let power = power.max(1e-5);
            let alpha = floor + (full - floor) * power.powf(curve * lerp(1.38, 1.0, fresh));
            let r = (0.24 + 0.18 * power.powf(0.6)) * lerp(1.0, lerp(0.82, 1.0, fresh), smoothstep(0.03, 0.2, power)) * PITCH;
            let color = ink.mix(core, (power * power * 1.15).clamp(0.0, 0.92) * lerp(0.3, 1.0, fresh));
            // The halo only where a filament actually lights the bed: crossings, knots and surges.
            if power > 0.3 {
                let h = 2.05 * r;
                shape = shape.rounded_rect([cx - h, cy - h, 2.0 * h, 2.0 * h], h, color.alpha(color.a * (halo * power * power).clamp(0.0, 0.45)));
            }
            shape = shape.rounded_rect([cx - r, cy - r, 2.0 * r, 2.0 * r], r, color.alpha(color.a * alpha.clamp(0.0, 1.0)));
        }
        shape
    }
}

/// The colours of a bar: the state's ink, and the recessed track it runs in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inks {
    pub ink: Color,
    pub well: Color,
    pub edge: Color,
    pub dark: bool,
    /// The radius of the track's bottom corners (the surface's own, less its border).
    pub corner: f32,
}

impl Inks {
    pub fn new(k: &rune_kit::Kit, ink: Color) -> Inks {
        Inks { ink, well: crate::theme::rail(k), edge: k.c.border_base.alpha(k.c.border_base.a * 0.6), dark: k.dark, corner: 0.0 }
    }
    /// Round the track's bottom corners to `r`, to sit inside a surface rounded to it.
    pub fn rounded(self, r: f32) -> Inks {
        Inks { corner: r.max(0.0), ..self }
    }
}

/// A seed in `[0, 1)` from a surface's key, so bars side by side stay out of step.
pub fn seed(key: &str) -> f32 {
    let h = key.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    (h % 1000) as f32 / 1000.0
}

/// Stable filament slot in `0..MAX_BRAID_FIBERS` derived from a thread's ID.
/// Parses trailing digits (e.g. `t-0042` -> `42 % 6`) so consecutive threads get distinct
/// filaments without colliding, falling back to FNV-1a hash for non-numeric keys.
pub fn fiber_slot(key: &str) -> usize {
    if let Some(digits) = key.rsplit_once('-').map(|(_, d)| d).filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        && let Ok(n) = digits.parse::<usize>()
    {
        return n % MAX_BRAID_FIBERS;
    }
    let h = key.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    (h as usize) % MAX_BRAID_FIBERS
}

#[derive(Clone, Debug)]
struct ProjectPhases {
    coord: f64,
    threads: std::collections::HashMap<String, f64>,
    slots: std::collections::HashMap<String, usize>,
}

impl Default for ProjectPhases {
    fn default() -> Self {
        Self { coord: 1.2, threads: std::collections::HashMap::new(), slots: std::collections::HashMap::new() }
    }
}

/// Continuously integrated phase accumulators (`phase += dt * speed`) and sticky braided filament
/// slots per project slug for the Coordinator and active threads. Integrating speed incrementally
/// avoids the `t * (speed_a - speed_b)` phase jump whenever a moving filament switches between
/// `Tone::Thinking` and `Tone::Working`, sticky slots ensure up to 6 woven threads always get
/// distinct `BRAID_FIBERS` entries without swapping slots when peers join, leave, or update
/// recency, and per-project keying preserves phases and slots across project switches.
#[derive(Clone, Debug, Default)]
pub struct PhaseTracker {
    projects: std::collections::HashMap<String, ProjectPhases>,
}

impl PhaseTracker {
    pub fn coord(&self, slug: Option<&str>) -> f64 {
        slug.and_then(|sl| self.projects.get(sl)).map_or(1.2, |p| p.coord)
    }

    pub fn thread(&self, slug: Option<&str>, tid: &str) -> f64 {
        slug.and_then(|sl| self.projects.get(sl)).and_then(|p| p.threads.get(tid)).copied().unwrap_or(1.2)
    }

    fn slots(&self, slug: Option<&str>) -> Option<&std::collections::HashMap<String, usize>> {
        slug.and_then(|sl| self.projects.get(sl)).map(|p| &p.slots)
    }
}

#[derive(Clone, Debug)]
struct LiveSnapshot {
    clock: f32,
    phases: PhaseTracker,
    pulse: Option<f32>,
    tangle_ease: f32,
}

/// The scope clock and phases as the last tick published them, for moving bars to read when
/// they paint. `bridge::strip_tick` publishes at 30 fps (60 fps during the one-shot 600 ms
/// landing pulse) and bumps `rev`, which repaints the moving bars without building the view
/// again: a view build per tick made every frame rebuild the whole window while a thread worked,
/// which dropped frames in big projects. Until the first publish (fixtures, tests), a bar draws
/// the clock and phase its view captured.
#[derive(Clone, Debug, Default)]
pub struct LiveClock {
    rev: rune::LiveRev,
    now: std::sync::Arc<std::sync::Mutex<Option<LiveSnapshot>>>,
}

impl LiveClock {
    /// Makes `clock`, `phases`, optional landing `pulse` progress, and `tangle_ease` what live
    /// bars draw, and repaints them.
    pub fn publish(&self, clock: f32, phases: &PhaseTracker, pulse: Option<f32>, tangle_ease: f32) {
        *self.now.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(LiveSnapshot {
            clock,
            phases: phases.clone(),
            pulse,
            tangle_ease,
        });
        self.rev.bump();
    }

    /// The published clock and what `phase` reads from the published phases, if any were.
    fn read(&self, phase: impl FnOnce(&PhaseTracker) -> Option<f64>) -> Option<(f32, Option<f64>)> {
        self.now.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().map(|s| (s.clock, phase(&s.phases)))
    }

    /// The published one-shot Landing Convergence Pulse progress (`0.0..=1.0`), if active.
    fn read_pulse(&self) -> Option<f32> {
        self.now.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().and_then(|s| s.pulse)
    }

    /// The published hover untangle ease (`0.0..=1.0`) for a tangled conflict bar.
    fn read_tangle(&self) -> Option<f32> {
        self.now.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().map(|s| s.tangle_ease)
    }
}

/// One-shot 600 ms Landing Convergence Pulse (Callback 01): pulls the 4 composer filaments into
/// Icon A's `u = 0.56` nexus with a Ready Green flare before settling smoothly into [`Tone::Merged`].
/// Never runs under Reduce Motion (which swaps directly to [`Tone::Merged`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConvergenceScope {
    /// Normalized progress in `0.0..=1.0` over [`LANDING_PULSE_SECS`].
    pub progress: f32,
    pub seed: f32,
    pub cols: usize,
    pub rows: usize,
}

impl ConvergenceScope {
    /// Each dot's `[power, nexus_flare]` across the composer dot bed at `progress`.
    pub fn dots(&self) -> Vec<[f32; 2]> {
        let (cols, rows) = (self.cols, self.rows);
        let mid = (rows as f32 - 1.0) / 2.0;
        let half = (mid - 0.2).max(0.75);
        let width = (cols as f32 - 1.0) * PITCH;
        let cycles = (1.35 * (width / 180.0)).clamp(1.1, 3.6);
        let num_f = if rows <= 5 { 3 } else { 4 };
        let p = self.progress.clamp(0.0, 1.0);
        // Strictly ease-out (cubic) so the convergence snaps briskly into u = 0.56 and settles calmly.
        let ease = 1.0 - (1.0 - p).powi(3);
        let spread = lerp(0.82, 0.14, ease);
        let energy = lerp(0.96, 0.36, smoothstep(0.42, 1.0, p));
        let pull_env = (p * std::f32::consts::PI).sin().clamp(0.0, 1.0);
        let flare_env = bump(p - 0.38, 0.24) * (1.0 - smoothstep(0.76, 1.0, p));
        let tt = 2.35 + self.seed as f64 * 1.6 + ease as f64 * 1.35;
        let tau64 = std::f64::consts::TAU;

        let mut ys = vec![vec![0.0f32; cols]; num_f];
        let mut br = vec![vec![0.0f32; cols]; num_f];
        for k in 0..num_f {
            let f = FIBERS[k];
            for i in 0..cols {
                let u = i as f32 / (cols - 1).max(1) as f32;
                let u64 = u as f64;
                let ends = smoothstep(0.0, 0.055, u).min(smoothstep(0.0, 0.055, 1.0 - u));
                let w1 = (tau64 * f.f1 as f64 * cycles as f64 * u64 - tt * f.spd as f64 * 1.6 + f.ph as f64).sin() as f32;
                let w2 = (tau64 * f.f2 as f64 * cycles as f64 * u64 + tt * f.spd as f64 * 0.9 - f.ph as f64 * 1.7).sin() as f32;
                let drift = (tau64 * 0.43 * u64 + tt * 0.35 * if k % 2 == 1 { 1.0 } else { -1.0 } + f.ph as f64).sin() as f32;
                let nexus_pin = bump(u - LANDING_NEXUS_U, 0.11) * pull_env;
                let raw_y = (0.62 * w1 + 0.38 * w2 + 0.25 * drift + f.bias * 0.4) * spread;
                let pinched_y = raw_y * (1.0 - 0.94 * nexus_pin);
                ys[k][i] = mid + half * (pinched_y / 0.95).tanh() * ends;
                let nexus_boost = bump(u - LANDING_NEXUS_U, 0.075) * flare_env * 1.05;
                br[k][i] = f.weight * 0.48 * energy * (0.45 + 0.55 * ends) + nexus_boost;
            }
        }
        let mut out = vec![[0.0f32; 2]; cols * rows];
        for j in 0..rows {
            let v_dist = (j as f32 - mid) / half.max(1.0);
            for i in 0..cols {
                let u = i as f32 / (cols - 1).max(1) as f32;
                let mut inv = 1.0f32;
                for k in 0..num_f {
                    let d = j as f32 - ys[k][i];
                    let b = (-(d * d) / 0.30).exp() * br[k][i];
                    inv *= 1.0 - b.clamp(0.0, 0.96);
                }
                let nexus_spot = bump(u - LANDING_NEXUS_U, 0.055) * (-v_dist * v_dist / 0.55).exp() * flare_env;
                let power = ((1.0 - inv) + nexus_spot * 0.85).clamp(0.0, 1.0);
                out[j * cols + i] = [power, nexus_spot.clamp(0.0, 1.0)];
            }
        }
        out
    }

    /// Render the convergence pulse dots from Ready Green (`ready_ink`) settling into `settled_ink`.
    pub fn shape(&self, size: [f32; 2], ready_ink: Color, settled_ink: Color, dark: bool, corner: f32) -> Shape {
        let mut shape = Shape::with_capacity(self.cols * self.rows + self.cols);
        if size[0] <= 0.0 || size[1] <= 0.0 {
            return shape;
        }
        let p = self.progress.clamp(0.0, 1.0);
        let settle = smoothstep(0.55, 1.0, p);
        let base_ink = ready_ink.mix(settled_ink, settle);
        let (unlit, full, curve, halo) = if dark { (0.085, 0.94, 0.78, 0.15) } else { (0.08, 0.98, 0.52, 0.14) };
        let (cx0, cy0) = (size[0] / 2.0, size[1] / 2.0);
        let (ox, oy) = ((self.cols as f32 - 1.0) / 2.0, (self.rows as f32 - 1.0) / 2.0);
        let half_h = (size[1] / 2.0).max(1.0);
        for (n, &[power, nexus]) in self.dots().iter().enumerate() {
            let (i, j) = (n % self.cols, n / self.cols);
            let (cx, cy) = (cx0 + (i as f32 - ox) * PITCH, cy0 + (j as f32 - oy) * PITCH);
            if corner > 0.0 && cy > size[1] - corner {
                let qx = (corner - cx).max(cx - (size[0] - corner)).max(0.0);
                if qx > 0.0 && qx.hypot(cy - (size[1] - corner)) > corner - 1.5 {
                    continue;
                }
            }
            let floor = unlit * (1.0 - 0.5 * smoothstep(0.35, 0.95, (cy - cy0).abs() / half_h));
            let dot_ink = base_ink.mix(ready_ink, (nexus * 0.9).clamp(0.0, 1.0));
            let core = if dark { dot_ink.mix(Color::WHITE, 0.58) } else { light_core(dot_ink) };
            let color = dot_ink.mix(core, (power * power * 1.15 + nexus * 0.45).clamp(0.0, 0.95));
            let p_clamped = power.max(1e-5);
            let alpha = floor + (full - floor) * p_clamped.powf(curve);
            let r = (0.24 + 0.19 * p_clamped.powf(0.6) + 0.05 * nexus) * PITCH;
            if power > 0.28 {
                let h = 2.1 * r;
                shape = shape.rounded_rect([cx - h, cy - h, 2.0 * h, 2.0 * h], h, color.alpha(color.a * (halo * (power * power + nexus * 0.5)).clamp(0.0, 0.48)));
            }
            shape = shape.rounded_rect([cx - r, cy - r, 2.0 * r, 2.0 * r], r, color.alpha(color.a * alpha.clamp(0.0, 1.0)));
        }
        shape
    }
}

fn convergence_bar_live(progress: f32, live: Option<LiveClock>, seed: f32, ready_inks: Inks, settled_ink: Color, h: f32) -> El {
    let Inks { ink: ready_ink, well, edge, dark, corner } = ready_inks;
    let draw = move |size: [f32; 2], live: Option<&LiveClock>| {
        let (cols, rows) = grid(size);
        let prog = live.and_then(LiveClock::read_pulse).unwrap_or(progress);
        ConvergenceScope { progress: prog, seed, cols, rows }.shape(size, ready_ink, settled_ink, dark, corner)
    };
    let dots = match live {
        Some(live) => rune::canvas_with_live(&live.rev.clone(), move |size, _, _| draw(size, Some(&live))),
        None => rune::canvas_with(move |size, _| draw(size, None)),
    }
    .w_full()
    .grow(1.0);
    rune::col().key("dot-scope").w_full().h(h).fill(well).corners([0.0, 0.0, corner, corner]).child(rune::el().w_full().h(1.0).fill(edge)).child(dots).inert().a11y_hidden()
}

/// A canvas that repaints on each `live` publish, drawn from its size and the published clock
/// (`None` before the first publish).
pub fn live_canvas(live: &LiveClock, draw: impl Fn([f32; 2], Option<f32>) -> Shape + 'static) -> El {
    let src = live.clone();
    rune::canvas_with_live(&live.rev, move |size, _, _| draw(size, src.read(|_| None).map(|(c, _)| c)))
}

/// Whose integrated phase a moving bar draws at.
#[derive(Clone)]
enum PhaseOf {
    Coord(Option<String>),
    Thread(Option<String>, String),
}

impl PhaseOf {
    fn read(&self, p: &PhaseTracker) -> f64 {
        match self {
            PhaseOf::Coord(slug) => p.coord(slug.as_deref()),
            PhaseOf::Thread(slug, tid) => p.thread(slug.as_deref(), tid),
        }
    }
}

/// Assign a distinct `0..MAX_BRAID_FIBERS` slot to each thread in `tids` (at most `MAX_BRAID_FIBERS`).
/// Threads that already have a sticky slot in `sticky` keep it, and newcomers linearly probe from
/// `fiber_slot(tid)` for the first unused slot — guaranteeing both zero collisions (even for IDs
/// like `t-0001` and `t-0007` with equal `n % 6`) and zero slot swaps when peers enter/leave.
fn assign_slots(tids: &[&str], sticky: Option<&std::collections::HashMap<String, usize>>) -> Vec<usize> {
    let mut used = [false; MAX_BRAID_FIBERS];
    let mut out = vec![None; tids.len()];
    if let Some(sticky) = sticky {
        for (i, tid) in tids.iter().enumerate() {
            if let Some(&slot) = sticky.get(*tid)
                && slot < MAX_BRAID_FIBERS
                && !used[slot]
            {
                used[slot] = true;
                out[i] = Some(slot);
            }
        }
    }
    for (i, tid) in tids.iter().enumerate() {
        if out[i].is_none() {
            let pref = fiber_slot(tid);
            let slot = (0..MAX_BRAID_FIBERS).map(|k| (pref + k) % MAX_BRAID_FIBERS).find(|&s| !used[s]).unwrap_or(pref);
            used[slot] = true;
            out[i] = Some(slot);
        }
    }
    out.into_iter().map(|s| s.unwrap_or(0)).collect()
}

/// Advance integrated strand phases and refresh sticky braided slots for the current project by `dt` seconds.
pub fn advance_phases(s: &mut crate::state::UiState, dt: f64) {
    if dt <= 0.0 {
        return;
    }
    let Some(slug) = s.current.clone() else { return };
    let Some(v) = s.view() else { return };
    let coord_busy = v.busy;
    let thread_speeds: Vec<(String, f64)> = v
        .threads
        .iter()
        .map(|t| {
            let tone = thread_tone(s, t);
            let spd = if tone.moves() { tone.phase().speed as f64 } else { 0.0 };
            (t.id.clone(), spd)
        })
        .collect();
    let braided_ids: Vec<String> = braided_thread_tones(s).0.into_iter().map(|(t, _, _)| t.id.clone()).collect();
    let p = s.scope_phases.projects.entry(slug).or_default();
    if coord_busy {
        p.coord += dt * coordinator_tone(crate::dither::Mode::Thinking, true).phase().speed as f64;
    }
    for (tid, spd) in &thread_speeds {
        if *spd > 0.0 {
            *p.threads.entry(tid.clone()).or_insert(1.2) += dt * *spd;
        }
    }
    p.threads.retain(|tid, _| thread_speeds.iter().any(|(id, _)| id == tid));
    let tid_refs: Vec<&str> = braided_ids.iter().map(String::as_str).collect();
    let assigned = assign_slots(&tid_refs, Some(&p.slots));
    p.slots = braided_ids.into_iter().zip(assigned).collect();
    s.scope_phases.projects.retain(|k, _| s.views.contains_key(k));
}

/// Maximum number of project threads woven into the Coordinator composer's braided Strand bar.
pub const MAX_BRAID_FIBERS: usize = 6;

const BRAID_FIBERS: [Fiber; MAX_BRAID_FIBERS] = [
    FIBERS[0],
    FIBERS[1],
    FIBERS[2],
    FIBERS[3],
    Fiber { f1: 1.19, f2: 2.570, spd: 0.88, ph: 3.5, bias: -0.13, weight: 0.78, surge: -0.49 },
    Fiber { f1: 1.77, f2: 0.890, spd: -1.12, ph: 5.2, bias: 0.11, weight: 0.64, surge: 0.37 },
];

/// One thread's filament in a multi-thread braided Strand bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BraidFiber {
    pub tone: Tone,
    pub ink: Color,
    pub seed: f32,
    /// Stable slot into [`BRAID_FIBERS`], derived from thread identity so reordering never swaps waves.
    pub slot: usize,
    /// Continuously integrated phase (from [`PhaseTracker`]), or `None` to fall back to `clock * speed`.
    pub phase: Option<f64>,
}

/// Multi-thread braided Strand frame: up to [`MAX_BRAID_FIBERS`] independent colored lifecycle
/// filaments sharing one 22 pt dot bed on the Coordinator composer floor.
#[derive(Clone, Debug, PartialEq)]
pub struct BraidedScope {
    pub fibers: Vec<BraidFiber>,
    /// Seconds on the scope clock, or `None` under Reduce Motion (freezes all moving fibers).
    pub clock: Option<f32>,
    pub cols: usize,
    pub rows: usize,
}

impl BraidedScope {
    /// True when at least one fiber is in a moving tone and motion is allowed.
    pub fn moving(&self) -> bool {
        self.clock.is_some() && self.fibers.iter().any(|f| f.tone.moves())
    }

    /// Each dot's `[power, r, g, b]` row by row, cached when static (all fibers still or Reduce
    /// Motion) so static Coordinator frames never recompute or evict single-tone card caches.
    pub fn dots(&self) -> std::rc::Rc<Vec<[f32; 4]>> {
        if self.moving() {
            return std::rc::Rc::new(self.compute());
        }
        type BraidCache = Vec<(BraidedScope, std::rc::Rc<Vec<[f32; 4]>>)>;
        thread_local! {
            static BRAID_SEEN: std::cell::RefCell<BraidCache> = const { std::cell::RefCell::new(Vec::new()) };
        }
        if let Some(hit) = BRAID_SEEN.with(|c| c.borrow().iter().find(|(s, _)| s == self).map(|(_, d)| d.clone())) {
            return hit;
        }
        let d = std::rc::Rc::new(self.compute());
        BRAID_SEEN.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= 16 {
                c.remove(0);
            }
            c.push((self.clone(), d.clone()));
        });
        d
    }

    fn compute(&self) -> Vec<[f32; 4]> {
        let (cols, rows) = (self.cols, self.rows);
        let width = (cols as f32 - 1.0) * PITCH;
        let cycles = (1.35 * (width / 180.0)).clamp(1.1, 3.6);
        let n = self.fibers.len().min(MAX_BRAID_FIBERS);
        let cap = if n == 1 { 3 } else { n };
        let mut ys_all: Vec<Vec<f32>> = Vec::with_capacity(cap);
        let mut br_all: Vec<Vec<f32>> = Vec::with_capacity(cap);
        let mut inks_all: Vec<Color> = Vec::with_capacity(cap);
        if n == 1 {
            // Single active thread: weave a 3-filament harmonic cord in that thread's ink so 1
            // thread reads clearly in both Light and Dark regardless of slot or tone.
            let bf = &self.fibers[0];
            let knot_u = bf.tone.phase().knot;
            for (h, &wt) in [1.0_f32, 0.74, 0.56].iter().enumerate() {
                let slot = (bf.slot + h) % MAX_BRAID_FIBERS;
                let (ys, br) = self.sample_braid_fiber(bf, slot, wt, 0.56, cycles, knot_u);
                ys_all.push(ys);
                br_all.push(br);
                inks_all.push(bf.ink);
            }
        } else {
            let mut knot_count = 0usize;
            for bf in self.fibers.iter().take(n) {
                let knot_u = if bf.tone.phase().knot >= 0.0 {
                    let u = 0.34 + (knot_count % 3) as f32 * 0.22;
                    knot_count += 1;
                    u
                } else {
                    -1.0
                };
                let slot = bf.slot % MAX_BRAID_FIBERS;
                let (ys, br) = self.sample_braid_fiber(bf, slot, BRAID_FIBERS[slot].weight, 0.52, cycles, knot_u);
                ys_all.push(ys);
                br_all.push(br);
                inks_all.push(bf.ink);
            }
        }
        let m = ys_all.len();
        for i in 0..cols {
            for a in 0..m {
                for b in (a + 1)..m {
                    let gap = (ys_all[a][i] - ys_all[b][i]).abs();
                    if gap < 0.65 {
                        let flare = (1.0 - gap / 0.65) * 0.28;
                        br_all[a][i] += flare;
                        br_all[b][i] += flare;
                    }
                }
            }
        }
        self.blend_braid_dots(cols, rows, &ys_all, &br_all, &inks_all)
    }

    fn sample_braid_fiber(&self, bf: &BraidFiber, slot: usize, weight: f32, base: f32, cycles: f32, knot_u: f32) -> (Vec<f32>, Vec<f32>) {
        let cols = self.cols;
        let mid = (self.rows as f32 - 1.0) / 2.0;
        let half = (mid - 0.2).max(0.75);
        let f = BRAID_FIBERS[slot];
        let p = bf.tone.phase();
        let active = self.clock.is_some() && bf.tone.moves();
        let adv = bf.phase.unwrap_or(self.clock.unwrap_or(0.0) as f64 * p.speed as f64);
        let tt: f64 = if active { bf.seed as f64 * 8.0 + slot as f64 * 2.1 + adv } else { 2.35 + bf.seed as f64 * 1.6 + slot as f64 * 1.4 };
        let (mut ys, mut br) = (vec![0.0f32; cols], vec![0.0f32; cols]);
        for i in 0..cols {
            let u = i as f32 / (cols - 1).max(1) as f32;
            let ends = smoothstep(0.0, 0.055, u).min(smoothstep(0.0, 0.055, 1.0 - u));
            let wave = eval_fiber_wave(&f, slot, u, cycles, tt, [1.55, 0.85, 0.22]);
            let knot_pin = if knot_u >= 0.0 { bump(u - knot_u, 0.042) * p.knot_amt } else { 0.0 };
            let (tangle_twist, tangle_cinch, tangle_glow) = eval_tangle(p.tangle, u, slot, f.ph, 0.0, 1.1);
            let (sever_whip, sever_fade) = eval_sever(p.sever, u, slot, 1.0 + 0.25 * (slot % 3) as f32, [1.35, 0.30]);
            let raw_y = (wave + f.bias * (1.4 - p.tightness)) * p.spread + tangle_twist;
            let pinched_y = raw_y * (1.0 - 0.88 * knot_pin.max(tangle_cinch)) + sever_whip;
            ys[i] = mid + half * (pinched_y / 0.95).tanh() * ends;
            let (seg_mask, cut_mask, surge) = eval_fiber_masks(&f, p, u, slot, tt, active, [0.7, 0.11]);
            let sever_spark = if p.sever > 0.0 { bump(u - p.sever, 0.022) * 0.95 } else { 0.0 };
            br[i] = weight * (base + surge) * p.energy * seg_mask * cut_mask * sever_fade * (0.45 + 0.55 * ends)
                + knot_pin * 0.98
                + tangle_glow
                + sever_spark;
        }
        apply_slope_dimming(&ys, &mut br, 1);
        (ys, br)
    }

    fn blend_braid_dots(&self, cols: usize, rows: usize, ys_all: &[Vec<f32>], br_all: &[Vec<f32>], inks_all: &[Color]) -> Vec<[f32; 4]> {
        let n = ys_all.len();
        let mut out = vec![[0.0f32; 4]; cols * rows];
        for j in 0..rows {
            for i in 0..cols {
                let (mut inv, mut w_sum, mut r_sum, mut g_sum, mut b_sum) = (1.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
                for k in 0..n {
                    let d = (j as f32 - ys_all[k][i]).abs();
                    let on_beam = (-(d * d) / 0.34).exp();
                    let contrib = ((on_beam + GLOW * (-d / 0.8).exp()).min(1.25) * br_all[k][i]).min(0.96);
                    if contrib > 0.01 {
                        inv *= 1.0 - contrib;
                        let ink = inks_all[k];
                        w_sum += contrib;
                        r_sum += ink.r * contrib;
                        g_sum += ink.g * contrib;
                        b_sum += ink.b * contrib;
                    }
                }
                let power = (1.0 - inv).clamp(0.0, 1.0);
                let (r, g, b) = if w_sum > 0.01 { (r_sum / w_sum, g_sum / w_sum, b_sum / w_sum) } else { (-1.0, -1.0, -1.0) };
                out[j * cols + i] = [power, r, g, b];
            }
        }
        out
    }

    /// Render the braided dots onto `size`, using `bed_ink` for unlit dots and rounding bottom
    /// corners by `corner`.
    pub fn shape(&self, size: [f32; 2], bed_ink: Color, dark: bool, corner: f32) -> Shape {
        let mut shape = Shape::with_capacity(self.cols * self.rows + self.cols);
        if size[0] <= 0.0 || size[1] <= 0.0 {
            return shape;
        }
        let (unlit, full, curve, halo) = if dark { (0.08, 0.92, 0.78, 0.15) } else { (0.08, 0.98, 0.52, 0.14) };
        let (cx0, cy0) = (size[0] / 2.0, size[1] / 2.0);
        let (ox, oy) = ((self.cols as f32 - 1.0) / 2.0, (self.rows as f32 - 1.0) / 2.0);
        let half_h = (size[1] / 2.0).max(1.0);
        for (n, &[power, fr, fg, fb]) in self.dots().iter().enumerate() {
            let (i, j) = (n % self.cols, n / self.cols);
            let (cx, cy) = (cx0 + (i as f32 - ox) * PITCH, cy0 + (j as f32 - oy) * PITCH);
            if corner > 0.0 && cy > size[1] - corner {
                let qx = (corner - cx).max(cx - (size[0] - corner)).max(0.0);
                if qx > 0.0 && qx.hypot(cy - (size[1] - corner)) > corner - 1.5 {
                    continue;
                }
            }
            let floor = unlit * (1.0 - 0.5 * smoothstep(0.35, 0.95, (cy - cy0).abs() / half_h));
            let base = if fr >= 0.0 { Color { r: fr, g: fg, b: fb, a: 1.0 } } else { bed_ink };
            let core = if dark { base.mix(Color::WHITE, 0.52) } else { light_core(base) };
            let color = base.mix(core, (power * power * 1.1).clamp(0.0, 0.92));
            let power_clamped = power.max(1e-5);
            let alpha = floor + (full - floor) * power_clamped.powf(curve);
            let r = (0.23 + 0.19 * power_clamped.powf(0.6)) * PITCH;
            if power > 0.34 {
                let h = 2.0 * r;
                shape = shape.rounded_rect([cx - h, cy - h, 2.0 * h, 2.0 * h], h, color.alpha((halo * power * power).clamp(0.0, 0.45)));
            }
            shape = shape.rounded_rect([cx - r, cy - r, 2.0 * r, 2.0 * r], r, color.alpha(alpha.clamp(0.0, 1.0)));
        }
        shape
    }
}

/// True when a thread has an active local or GitHub merge conflict.
pub fn is_conflict(t: &loom_core::model::ThreadMeta) -> bool {
    loom_core::readiness::Conflict::of(t) != loom_core::readiness::Conflict::None
}

/// True when a thread should render as a still Failed Red [`Tone::Tangled`] conflict knot.
/// Active (`Working`, `Merging`), `Queued`, `Failed`, and `Done` states take precedence so a
/// live GitHub PR still reporting `mergeable == Conflicting` never hides an in-progress rebase,
/// merge, or turn failure.
pub fn is_tangled_conflict(t: &loom_core::model::ThreadMeta) -> bool {
    !matches!(
        t.display_state(),
        DisplayState::Working | DisplayState::Merging | DisplayState::Queued | DisplayState::Failed | DisplayState::Done
    ) && is_conflict(t)
}

/// Active 22 pt composer Working/Thinking Strand ink: shifts to calibrated editorial Veridian
/// (`theme::veridian_strand`) ONLY when the user opts in (`s.strand_palette.is_veridian()`) and only on the
/// 22 pt composer dot bed while actively moving. All other surfaces and states keep `default_ink`.
pub fn active_composer_ink(s: &crate::state::UiState, k: &rune_kit::Kit, default_ink: Color, tone: Tone, h: f32) -> Color {
    if s.strand_palette.is_veridian() && (h - COMPOSER_H).abs() < 0.5 && tone.moves() {
        crate::theme::veridian_strand(k.dark)
    } else {
        default_ink
    }
}

/// Progress (`0.0..=1.0`) of an active one-shot 600 ms Landing Convergence Pulse for the mounted
/// composer on `Screen::Main` (`tid = Some(id)` for a thread composer, `None` for Coordinator).
/// Always returns `None` under Reduce Motion so merges swap directly to [`Tone::Merged`].
pub fn landing_pulse_progress(s: &crate::state::UiState, tid: Option<&str>) -> Option<f32> {
    if s.reduced_motion.get() || s.motion.force_reduced || s.screen != crate::state::Screen::Main {
        return None;
    }
    let pulse = s.landing_pulse.as_ref()?;
    if s.current.as_deref() != Some(pulse.slug.as_str()) || pulse.tid.as_deref() != tid {
        return None;
    }
    let elapsed = (s.clock - pulse.started_at).max(0.0);
    (elapsed < LANDING_PULSE_SECS).then_some((elapsed / LANDING_PULSE_SECS) as f32)
}

/// Target alignment ease for the currently open tangled thread (`0.0` at rest or under Reduce Motion).
pub fn tangle_hover_target(s: &crate::state::UiState) -> f32 {
    if s.reduced_motion.get() || s.motion.force_reduced || s.screen != crate::state::Screen::Main {
        return 0.0;
    }
    let Some(tid) = s.open_thread.as_deref() else { return 0.0 };
    if s.tangle_hover.as_deref() == Some(tid) && s.thread(tid).is_some_and(is_tangled_conflict) {
        TANGLE_HOVER_TARGET
    } else {
        0.0
    }
}

/// True while a tangled conflict's hover ease is mid-transition (zero at rest and under Reduce Motion).
pub fn tangle_animating(s: &crate::state::UiState) -> bool {
    if s.reduced_motion.get() || s.motion.force_reduced {
        return false;
    }
    (s.tangle_ease - tangle_hover_target(s)).abs() > 0.005
}

/// Rank and classify up to [`MAX_BRAID_FIBERS`] project threads for the Coordinator composer's
/// braided Strand track, and how many more were left off it. Stalled threads map to amber frozen
/// knots (`Tone::Waiting`); merge conflicts map to Failed Red tangled knots (`Tone::Tangled`).
fn braided_thread_tones(s: &crate::state::UiState) -> (Vec<(&loom_core::model::ThreadMeta, Tone, DisplayState)>, usize) {
    let Some(v) = s.view() else { return (Vec::new(), 0) };
    let mut ranked: Vec<(u8, std::cmp::Reverse<i64>, &loom_core::model::ThreadMeta, Tone, DisplayState)> = Vec::new();
    for t in &v.threads {
        let stalled = v.stalls.contains_key(&t.id);
        let d = t.display_state();
        let (prio, tone, ink_state) = if stalled {
            (0, Tone::Waiting, DisplayState::WaitingOnYou)
        } else if is_tangled_conflict(t) {
            (1, Tone::Tangled, DisplayState::Failed)
        } else {
            match d {
                DisplayState::WaitingOnYou | DisplayState::ParkedOnLimit { manual: true } => (0, Tone::Waiting, DisplayState::WaitingOnYou),
                DisplayState::Failed => (1, Tone::Failed, DisplayState::Failed),
                DisplayState::Working | DisplayState::Merging => (2, thread_tone(s, t), DisplayState::Working),
                DisplayState::ReadyForReview => (3, Tone::Ready, DisplayState::ReadyForReview),
                DisplayState::ParkedOnLimit { manual: false } => (4, Tone::Parked, DisplayState::ParkedOnLimit { manual: false }),
                DisplayState::Queued => (5, Tone::Queued, DisplayState::Queued),
                DisplayState::Stopped | DisplayState::Done => {
                    // Idle/Stopped threads with a live PR still sit in Ready to land.
                    if matches!(crate::view::board::slot(s, t), loom_core::readiness::Slot::Ready | loom_core::readiness::Slot::Held) {
                        (3, Tone::Ready, DisplayState::ReadyForReview)
                    } else {
                        continue;
                    }
                }
            }
        };
        ranked.push((prio, std::cmp::Reverse(t.updated), t, tone, ink_state));
    }
    ranked.sort_by_key(|(prio, rev, t, _, _)| (*prio, *rev, t.id.as_str()));
    // Sort the selected top fibers canonically by thread ID so `t.updated` churn never reorders
    // waiting knots, crossing order, or static cache keys.
    let more = ranked.len().saturating_sub(MAX_BRAID_FIBERS);
    let mut top: Vec<_> = ranked.into_iter().take(MAX_BRAID_FIBERS).map(|(_, _, t, tone, ink_state)| (t, tone, ink_state)).collect();
    top.sort_by(|(a, _, _), (b, _, _)| a.id.cmp(&b.id));
    (top, more)
}

/// Up to [`MAX_BRAID_FIBERS`] colored lifecycle filaments representing the project's active,
/// waiting, failed, queued, and ready threads for the Coordinator composer's 22 pt Strand track,
/// paired with each fiber's thread id.
fn coordinator_fibers_and_ids(s: &crate::state::UiState, k: &rune_kit::Kit) -> (Vec<BraidFiber>, Vec<String>) {
    let moving_allowed = clock(s).is_some();
    let slug = s.current.as_deref();
    let items = braided_thread_tones(s).0;
    let tids: Vec<&str> = items.iter().map(|(t, _, _)| t.id.as_str()).collect();
    let slots = assign_slots(&tids, s.scope_phases.slots(slug));
    let ids = tids.iter().map(|t| (*t).to_owned()).collect();
    let fibers = items
        .into_iter()
        .zip(slots)
        .map(|((t, tone, ink_state), slot)| BraidFiber {
            tone,
            ink: active_composer_ink(s, k, crate::theme::state_color(k, ink_state), tone, COMPOSER_H),
            seed: seed(&t.id),
            slot,
            phase: (moving_allowed && tone.moves()).then(|| s.scope_phases.thread(slug, &t.id)),
        })
        .collect();
    (fibers, ids)
}

/// Concise accessible label describing the Coordinator's braided multi-thread Strand.
pub fn coordinator_braid_label(s: &crate::state::UiState) -> String {
    let (items, more) = braided_thread_tones(s);
    if items.is_empty() {
        return "Quiet".to_owned();
    }
    let waiting = items.iter().filter(|(_, t, _)| *t == Tone::Waiting).count();
    let conflicts = items.iter().filter(|(_, t, _)| *t == Tone::Tangled).count();
    let failed = items.iter().filter(|(_, t, _)| *t == Tone::Failed).count();
    let working = items.iter().filter(|(_, t, _)| matches!(t, Tone::Working | Tone::Thinking)).count();
    let ready = items.iter().filter(|(_, t, _)| *t == Tone::Ready).count();
    let queued = items.iter().filter(|(_, t, _)| matches!(t, Tone::Queued | Tone::Parked)).count();
    let mut parts = Vec::new();
    if waiting > 0 { parts.push(format!("{waiting} waiting")); }
    if conflicts > 0 { parts.push(format!("{conflicts} conflicting")); }
    if failed > 0 { parts.push(format!("{failed} failed")); }
    if working > 0 { parts.push(format!("{working} working")); }
    if ready > 0 { parts.push(format!("{ready} ready")); }
    if queued > 0 { parts.push(format!("{queued} queued")); }
    if more > 0 { parts.push(format!("{more} more not shown")); }
    parts.join(", ")
}

/// Plain-first hover tooltip describing the Coordinator's Strand track.
pub fn coordinator_braid_tooltip(s: &crate::state::UiState, busy: bool) -> String {
    if busy { return "Coordinator is working".to_owned(); }
    let (items, more) = braided_thread_tones(s);
    if items.is_empty() { return "Quiet · no active threads".to_owned(); }
    let count = |f: fn(Tone) -> bool| items.iter().filter(|(_, t, _)| f(*t)).count();
    let (working, waiting, conflicts, failed, ready, queued) = (
        count(|t| matches!(t, Tone::Working | Tone::Thinking)),
        count(|t| t == Tone::Waiting),
        count(|t| t == Tone::Tangled),
        count(|t| t == Tone::Failed),
        count(|t| t == Tone::Ready),
        count(|t| matches!(t, Tone::Queued | Tone::Parked)),
    );
    let strand = |n| if n == 1 { "strand" } else { "strands" };
    let mut parts = Vec::new();
    if working > 0 { parts.push(format!("{working} {} in motion", strand(working))); }
    if waiting > 0 {
        parts.push(if parts.is_empty() { format!("{waiting} {} suspended on your reply", strand(waiting)) } else { format!("{waiting} suspended on your reply") });
    }
    if conflicts > 0 { parts.push(format!("{conflicts} conflicting")); }
    if failed > 0 { parts.push(format!("{failed} failed")); }
    if ready > 0 { parts.push(format!("{ready} ready for review")); }
    if queued > 0 { parts.push(format!("{queued} queued")); }
    if more > 0 { parts.push(format!("+{more} more")); }
    parts.join(" · ")
}

/// Multi-thread braided bar element on the same recessed track as [`bar`] that, while it moves,
/// paints at `live`'s clock and phases (the clock, the project's slug and each fiber's thread id)
/// without a view build.
fn braided_bar_live(fibers: Vec<BraidFiber>, clock: Option<f32>, live: Option<(LiveClock, Option<String>, Vec<String>)>, inks: Inks, h: f32, more: Option<El>) -> El {
    let Inks { ink: bed_ink, well, edge, dark, corner } = inks;
    let any_moving = fibers.iter().any(|f| f.tone.moves());
    let draw = move |size: [f32; 2], live: Option<&(LiveClock, Option<String>, Vec<String>)>| {
        let (cols, rows) = grid(size);
        let mut fibers = fibers.clone();
        let mut clock = if any_moving { clock } else { None };
        if let (Some(_), Some((lc, slug, tids))) = (clock, live) {
            let read = lc.read(|p| {
                for (f, tid) in fibers.iter_mut().zip(tids) {
                    if f.phase.is_some() {
                        f.phase = Some(p.thread(slug.as_deref(), tid));
                    }
                }
                None
            });
            if let Some((c, _)) = read {
                clock = Some(c);
            }
        }
        BraidedScope { fibers, clock, cols, rows }.shape(size, bed_ink, dark, corner)
    };
    let dots = match live.filter(|_| any_moving && clock.is_some()) {
        Some(live) => rune::canvas_with_live(&live.0.rev.clone(), move |size, _, _| draw(size, Some(&live))),
        None => rune::canvas_with(move |size, _| draw(size, None)),
    }
    .w_full()
    .grow(1.0);
    // Threads past the cap: a quiet "+N more" at the track's end, so none is silently hidden.
    let dots = match more {
        Some(label) => rune::row().w_full().grow(1.0).center_y().gap(6.0).pr(8.0).child(dots.h_full()).child(label.nowrap()),
        None => dots,
    };
    rune::col().key("dot-scope").w_full().h(h).fill(well).corners([0.0, 0.0, corner, corner]).child(rune::el().w_full().h(1.0).fill(edge)).child(dots).inert().a11y_hidden()
}

/// The Coordinator composer's 22 pt bottom Strand bar (`composer-scope`): yields to Coordinator
/// Indigo while this project's Coordinator is actively busy, otherwise weaves up to 6
/// active/waiting/ready/failed/queued project threads as colored lifecycle filaments (or rests as
/// a quiet muted wire when no threads are active). Transient post-turn outcome lines and other
/// projects' coordinator activity never hijack this project's strand.
pub fn coordinator_bar(s: &crate::state::UiState, k: &rune_kit::Kit, busy: bool) -> El {
    let inks_for = |ink| Inks::new(k, ink).rounded(k.radius.lg - 1.0);
    let tooltip = coordinator_braid_tooltip(s, busy);
    let wrap = |inner, lbl: String| rune::col().key("composer-scope").w_full().label(lbl).help(tooltip).a11y_hidden().child(inner);
    if !busy
        && let Some(prog) = landing_pulse_progress(s, None)
    {
        return wrap(
            convergence_bar_live(prog, Some(s.scope_live.clone()), 0.17, inks_for(k.c.success.icon), k.c.text_muted, COMPOSER_H),
            "Merged".to_owned(),
        );
    }
    if busy {
        let tone = coordinator_tone(crate::dither::Mode::Thinking, true);
        let clk = clock(s);
        let phase = clk.map(|_| s.scope_phases.coord(s.current.as_deref()));
        let live = (s.scope_live.clone(), Some(PhaseOf::Coord(s.current.clone())));
        let ink = active_composer_ink(s, k, k.c.text_accent, tone, COMPOSER_H);
        return wrap(bar_with_phase(tone, clk, phase, 0.0, Some(live), 0.17, inks_for(ink), COMPOSER_H), crate::strip::mode_label(crate::dither::Mode::Thinking).to_owned());
    }
    let (fibers, ids) = coordinator_fibers_and_ids(s, k);
    if fibers.is_empty() {
        return wrap(bar(Tone::Merged, None, 0.17, inks_for(k.c.text_muted), COMPOSER_H), "Quiet".to_owned());
    }
    let more = Some(braided_thread_tones(s).1).filter(|n| *n > 0).map(|n| crate::theme::tech(k, format!("+{n} more")).key("composer-scope-more"));
    wrap(braided_bar_live(fibers, clock(s), Some((s.scope_live.clone(), s.current.clone(), ids)), inks_for(k.c.text_muted), COMPOSER_H, more), coordinator_braid_label(s))
}

/// Whether a moving dot scope or mounted Advisor indicator is actually on screen (Single Focal
/// Strand + Still Surface Rule): only the active centre composer moves, and never on non-Main
/// screens or under an open full-pane sheet.
pub fn animating(s: &crate::state::UiState) -> bool {
    if s.reduced_motion.get() || s.motion.force_reduced {
        return false;
    }
    if s.whats_new.open {
        return crate::view::whats_new::has_live_strand(s);
    }
    if s.screen != crate::state::Screen::Main || s.overview_open || s.constellation_open() || s.checkpoints_open().is_some() || s.prompt_snapshot_open().is_some() {
        return false;
    }
    if landing_pulse_progress(s, s.open_thread.as_deref()).is_some() || tangle_animating(s) {
        return true;
    }
    let Some(v) = s.view() else { return false };
    if v.constellation.is_pending() {
        return true;
    }
    if let Some(tid) = s.open_thread.as_deref() {
        let improve_busy = v.improves.get(&loom_core::model::Target::Thread(tid.to_owned())).is_some_and(|i| i.is_running());
        v.threads.iter().find(|t| t.id == tid).is_some_and(|t| {
            !t.read_only()
                && (thread_tone(s, t).moves()
                    || improve_busy
                    || v.advisors.get(tid).is_some_and(|a| a.status == loom_core::advisor::ReviewStatus::Running))
        })
    } else {
        let braid_or_coord = if v.busy {
            coordinator_tone(crate::dither::Mode::Thinking, true).moves()
        } else {
            // Braided Coordinator composer Strand moves only when at least one woven filament is
            // Working or Thinking (stalled/waiting/ready/failed/queued fibers stay still).
            braided_thread_tones(s).0.iter().any(|(_, tone, _)| tone.moves())
        };
        // Also tick while the Coordinator composer's Advisor chip pulses its 7 pt Reviewing dot
        // or while an unfolded /btw or Depth Slip runs its calm Strand dot-scope bar (all freeze
        // under Reduce Motion because animating() returns false above).
        let btw_busy = v.btw.as_ref().is_some_and(|b| b.busy && !b.folded);
        let improve_busy = v.improves.get(&loom_core::model::Target::Coordinator).is_some_and(|i| i.is_running());
        braid_or_coord || btw_busy || improve_busy || v.advisors.values().any(|a| a.status == loom_core::advisor::ReviewStatus::Running)
    }
}

/// Calm Strand dot-scope bar for an in-flight Coordinator `/btw` side question or prompt-improving
/// Depth Slip (repaints from `scope_live` at 30 fps without rebuilding the view; static under Reduce Motion).
pub fn btw_bar(s: &crate::state::UiState, k: &rune_kit::Kit) -> El {
    let inks = Inks { ink: k.c.text_accent, well: crate::theme::log_well(k), edge: k.c.border_weak, dark: k.dark, corner: 4.0 };
    let live = Some((s.scope_live.clone(), None));
    rune::col()
        .key("btw-scope")
        .w_full()
        .radius(4.0)
        .clip_rounded(4.0)
        .a11y_hidden()
        .child(bar_with_phase(Tone::Thinking, clock(s), None, 0.0, live, seed("btw"), inks, 14.0))
}

/// The scope clock a bar draws at: `None` under Reduce Motion, for the still picture.
pub fn clock(s: &crate::state::UiState) -> Option<f32> {
    (!(s.reduced_motion.get() || s.motion.force_reduced)).then_some(s.scope_clock)
}

/// The coordinator composer's tone while active, from what the activity field says (`strip::model`).
pub fn coordinator_tone(mode: crate::dither::Mode, busy: bool) -> Tone {
    use crate::dither::Mode;
    // The coordinator's own turn always leads with a steady moving tone, never flipped by
    // background threads starting/stopping tools or waiting on you.
    if busy {
        return Tone::Thinking;
    }
    match mode {
        Mode::Tool { .. } => Tone::Working,
        Mode::Thinking => Tone::Thinking,
        Mode::Waiting => Tone::Waiting,
        Mode::Parked { .. } => Tone::Parked,
        Mode::Finished => Tone::Ready,
        Mode::Quiet => Tone::Merged,
    }
}

/// A thread's tone: `Tone::Thinking` while starting, thinking, or writing prose, `Tone::Working`
/// when actively running a tool call or merging, and `Tone::Tangled` on a settled merge conflict.
/// Active (`Working`, `Merging`), `Queued`, `Failed`, and `Done` states take precedence over a
/// stale GitHub PR conflict so an in-progress rebase stays visibly moving.
pub fn thread_tone(s: &crate::state::UiState, t: &loom_core::model::ThreadMeta) -> Tone {
    let d = t.display_state();
    if d == DisplayState::Working {
        let running_tool = s
            .view()
            .and_then(|v| v.activity.iter().find(|a| a.tid == t.id))
            .is_some_and(|a| !matches!(a.action.as_str(), loom_core::activity::STARTING | loom_core::activity::THINKING | loom_core::activity::WRITING));
        return if running_tool { Tone::Working } else { Tone::Thinking };
    }
    if is_tangled_conflict(t) {
        return Tone::Tangled;
    }
    Tone::of(d)
}

/// True when the active centre composer already shows a live moving Strand dot-scope bar
/// (enforces DESIGN.md's "One signal per surface" by suppressing inline 48×14 Bayer dither fields).
pub fn centre_has_live_strand(s: &crate::state::UiState) -> bool {
    if s.screen != crate::state::Screen::Main { return false; }
    if let Some(tid) = s.open_thread.as_deref() { return s.thread(tid).is_some_and(|t| thread_tone(s, t).moves()); }
    s.view().is_some_and(|v| coordinator_tone(crate::strip::model(s).mode, v.busy).moves())
}

/// A thread's bar, keyed by its id: its state's tone and ink, on the shared clock, its bottom
/// corners rounded to `corner`.
pub fn thread_bar(s: &crate::state::UiState, k: &rune_kit::Kit, t: &loom_core::model::ThreadMeta, h: f32, corner: f32) -> El {
    if (h - COMPOSER_H).abs() < 0.5
        && let Some(prog) = landing_pulse_progress(s, Some(&t.id))
    {
        return convergence_bar_live(prog, Some(s.scope_live.clone()), seed(&t.id), Inks::new(k, k.c.success.icon).rounded(corner), k.c.text_muted, h);
    }
    let d = t.display_state();
    let conflict = is_tangled_conflict(t);
    let tone = thread_tone(s, t);
    let clk = clock(s);
    let phase = (clk.is_some() && tone.moves()).then(|| s.scope_phases.thread(s.current.as_deref(), &t.id));
    let untangle = if conflict && clk.is_some() && s.open_thread.as_deref() == Some(t.id.as_str()) { s.tangle_ease } else { 0.0 };
    let tangle_live = conflict && clk.is_some() && s.open_thread.as_deref() == Some(t.id.as_str()) && (s.tangle_hover.as_deref() == Some(t.id.as_str()) || s.tangle_ease > 0.005);
    let live = (tone.moves() || tangle_live).then(|| (s.scope_live.clone(), Some(PhaseOf::Thread(s.current.clone(), t.id.clone()))));
    let base_ink = if conflict { k.c.danger.icon } else { crate::theme::state_color(k, d) };
    let ink = active_composer_ink(s, k, base_ink, tone, h);
    bar_with_phase(tone, clk, phase, untangle, live, seed(&t.id), Inks::new(k, ink).rounded(corner), h)
}

/// The bar as an element: a solid recessed track `h` points tall, full width, with a hairline on
/// top and the dot scope in it. Mount it as a surface's last child (or pinned to its bottom edge)
/// inside a container that clips its rounded corners. It is decoration: the surface says its
/// state in words (The Words With the Weave Rule).
pub fn bar(tone: Tone, clock: Option<f32>, seed: f32, inks: Inks, h: f32) -> El {
    bar_with_phase(tone, clock, None, 0.0, None, seed, inks, h)
}

/// A bar at `phase`. With `live`, a moving bar (or a tangled conflict mid-hover ease) paints at
/// the published snapshot (see [`LiveClock`]) without a view build.
#[expect(clippy::too_many_arguments, reason = "internal dot-scope constructor taking explicit geometry and live-clock inputs")]
fn bar_with_phase(tone: Tone, clock: Option<f32>, phase: Option<f64>, untangle: f32, live: Option<(LiveClock, Option<PhaseOf>)>, seed: f32, inks: Inks, h: f32) -> El {
    let Inks { ink, well, edge, dark, corner } = inks;
    let live_active = (tone.moves() || tone == Tone::Tangled) && clock.is_some();
    let draw = move |size: [f32; 2], live: Option<&(LiveClock, Option<PhaseOf>)>| {
        let (cols, rows) = grid(size);
        // A still tone ignores the clock and phase: drop them, so the picture is remembered across frames.
        let (mut clock, mut phase) = if tone.moves() { (clock, phase) } else { (None, None) };
        let mut untangle = if tone == Tone::Tangled { untangle } else { 0.0 };
        if let Some((lc, of)) = live {
            if clock.is_some()
                && let Some((c, p)) = lc.read(|p| of.as_ref().and_then(|o| phase.map(|_| o.read(p))))
            {
                (clock, phase) = (Some(c), p);
            }
            if tone == Tone::Tangled
                && let Some(u) = lc.read_tangle()
            {
                untangle = u;
            }
        }
        Scope { tone, clock, phase, seed, cols, rows, untangle }.shape(size, ink, dark, corner)
    };
    let dots = match live.filter(|_| live_active) {
        Some(live) => rune::canvas_with_live(&live.0.rev.clone(), move |size, _, _| draw(size, Some(&live))),
        None => rune::canvas_with(move |size, _| draw(size, None)),
    }
    .w_full()
    .grow(1.0);
    rune::col().key("dot-scope").w_full().h(h).fill(well).corners([0.0, 0.0, corner, corner]).child(rune::el().w_full().h(1.0).fill(edge)).child(dots).inert().a11y_hidden()
}

/// Slim, static bottom Strand edge (6 pt, 2 dot rows) for active focus rows (sidebar, Coordinator,
/// Overview) and headers (thread strip, Review) — replacing the legacy Bayer `top_mist`.
pub fn focus_edge_shape(size: [f32; 2], ink: Color, dark: bool) -> Shape {
    focus_edge_progress_shape(size, ink, dark, None)
}

/// Static 6 pt Strand edge optionally quantized to a determinate progress ratio (`0.0..=1.0`).
/// When `progress` is `Some(ratio)`, columns at or past `(ratio * cols).round()` stay on the
/// quiet unlit dot bed, with a subtle woven tip at the progress frontier. Strictly static.
pub fn focus_edge_progress_shape(size: [f32; 2], ink: Color, dark: bool, progress: Option<f32>) -> Shape {
    if size[0] <= 0.0 || size[1] <= 0.0 {
        return Shape::new();
    }
    let pitch = 2.2;
    let cols = ((size[0] - 6.0) / pitch).floor().max(8.0) as usize;
    let rows = ((size[1] - 1.0) / pitch).floor().clamp(2.0, 3.0) as usize;
    let core = if dark { ink.mix(Color::WHITE, 0.68) } else { light_core(ink) };
    let (unlit, full) = if dark { (0.08, 0.88) } else { (0.10, 0.90) };
    let unlit_bed = if dark { Color::WHITE.alpha(0.11) } else { Color::BLACK.alpha(0.12) };
    let ratio = progress.map(|r| r.clamp(0.0, 1.0));
    let split_col = ratio.map_or(cols + 1, |r| (r * cols as f32).round() as usize);
    let (cx0, cy0) = (size[0] / 2.0, size[1] / 2.0);
    let (ox, oy) = ((cols as f32 - 1.0) / 2.0, (rows as f32 - 1.0) / 2.0);
    let mut shape = Shape::with_capacity(cols * rows);
    for j in 0..rows {
        let cy = cy0 + (j as f32 - oy) * pitch;
        for i in 0..cols {
            let cx = cx0 + (i as f32 - ox) * pitch;
            if ratio.is_some() && i >= split_col {
                let r = 0.24 * pitch;
                shape = shape.rounded_rect([cx - r, cy - r, 2.0 * r, 2.0 * r], r, unlit_bed);
                continue;
            }
            let u = i as f32 / (cols - 1).max(1) as f32;
            let ends = smoothstep(0.0, 0.06, u).min(smoothstep(0.0, 0.06, 1.0 - u));
            // Two quiet asymmetric settled filaments along the slim edge.
            let y0 = oy + 0.36 * (TAU * 1.45 * u + 0.4).sin() * ends;
            let y1 = oy - 0.32 * (TAU * 2.28 * u - 1.1).sin() * ends;
            let d0 = (j as f32 - y0).abs();
            let d1 = (j as f32 - y1).abs();
            let b0 = (-d0 * d0 / 0.28).exp() * 0.72;
            let b1 = (-d1 * d1 / 0.28).exp() * 0.56;
            let cross = if (y0 - y1).abs() < 0.35 { 0.22 } else { 0.0 };
            let mut p = (1.0 - (1.0 - b0) * (1.0 - b1) + cross * (-((j as f32 - oy).powi(2)) / 0.35).exp()).clamp(0.0, 1.0) * (0.35 + 0.65 * ends);
            if let Some(r) = ratio && r > 0.0 && r < 1.0 && i + 1 == split_col {
                p = (p + 0.32).min(1.0);
            }
            let a = unlit + (full - unlit) * p.powf(0.9);
            let r = (0.23 + 0.16 * p.powf(0.6)) * pitch;
            let color = ink.mix(core, (p * p * 0.9).clamp(0.0, 0.8));
            shape = shape.rounded_rect([cx - r, cy - r, 2.0 * r, 2.0 * r], r, color.alpha(color.a * a.clamp(0.0, 1.0)));
        }
    }
    shape
}

/// Static 6 pt Strand bottom edge pinned to the floor of an active focus row or header strip.
pub fn focus_edge(ink: Color, dark: bool) -> El {
    focus_edge_progress(ink, dark, None)
}

/// Static 6 pt Strand bottom edge quantized to a determinate `progress` ratio when known.
pub fn focus_edge_progress(ink: Color, dark: bool, progress: Option<f32>) -> El {
    rune::canvas_with(move |size, _| focus_edge_progress_shape(size, ink, dark, progress))
        .h(FOCUS_H)
        .w_full()
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .inert()
        .a11y_hidden()
}

fn fresh_home_strands(cols: usize, oy: f32, half: f32, cycles: f32, ten: f32) -> (Vec<Vec<f32>>, Vec<Vec<f32>>) {
    let (spread, tightness, continuity, energy) = (lerp(0.94, 0.46, ten), lerp(0.28, 0.96, ten), lerp(0.46, 1.0, ten), lerp(0.64, 0.98, ten));
    let t = 2.1 + ten * 1.4;
    let mut strands_y = vec![vec![0.0f32; cols]; 4];
    let mut strands_b = vec![vec![0.0f32; cols]; 4];
    for (k, f) in FIBERS.iter().enumerate() {
        for i in 0..cols {
            let u = i as f32 / (cols - 1).max(1) as f32;
            let ends = smoothstep(0.0, 0.06, u).min(smoothstep(0.0, 0.06, 1.0 - u));
            let w1 = (TAU * f.f1 * cycles * u - t * f.spd * 1.4 + f.ph).sin();
            let w2 = (TAU * f.f2 * cycles * u + t * f.spd * 0.8 - f.ph * 1.7).sin();
            let drift = (TAU * 0.43 * u + t * 0.3 * if k % 2 == 1 { 1.0 } else { -1.0 } + f.ph).sin();
            let raw_y = (0.62 * w1 + 0.38 * w2 + 0.25 * drift + f.bias * (1.4 - tightness)) * spread;
            strands_y[k][i] = oy + half * (raw_y / 0.95).tanh() * ends;
            let seg_m = if continuity < 0.98 {
                let seg = 0.5 + 0.5 * (TAU * (u * (2.6 + k as f32 * 0.9) - t * 0.2 * f.spd) + f.ph * 2.0).sin();
                smoothstep(1.0 - continuity, 1.0 - continuity + 0.25, seg)
            } else {
                1.0
            };
            strands_b[k][i] = f.weight * (0.48 + 0.36 * ten) * energy * seg_m * (0.45 + 0.55 * ends);
        }
    }
    for i in 0..cols {
        for a in 0..4 {
            for b in (a + 1)..4 {
                let gap = (strands_y[a][i] - strands_y[b][i]).abs();
                if gap < 0.75 {
                    let fl = (1.0 - gap / 0.75) * 0.35 * tightness * energy;
                    strands_b[a][i] += fl;
                    strands_b[b][i] += fl;
                }
            }
        }
    }
    (strands_y, strands_b)
}

/// Reactive Fresh Home Strand canvas: loose ideation filaments at rest (`tension = 0.0`) that
/// gather, pull taut, and brighten into Loom Indigo as the user types their first message
/// (`tension` approaches `1.0`). Zero idle redraws: driven purely by draft length.
pub fn fresh_home_shape(size: [f32; 2], tension: f32, ink: Color, dark: bool) -> Shape {
    if size[0] <= 0.0 || size[1] <= 0.0 {
        return Shape::new();
    }
    let ten = tension.clamp(0.0, 1.0);
    let pitch = 3.2;
    let cols = ((size[0] - 12.0) / pitch).floor().max(12.0) as usize;
    let rows = ((size[1] - 6.0) / pitch).floor().max(5.0) as usize;
    let (cx0, cy0) = (size[0] / 2.0, size[1] / 2.0);
    let (ox, oy) = ((cols as f32 - 1.0) / 2.0, (rows as f32 - 1.0) / 2.0);
    let half = (oy - 0.3).max(1.0);
    let cycles = (1.35 * (size[0] / 180.0)).clamp(1.2, 3.4);
    let core = if dark { ink.mix(Color::WHITE, 0.72) } else { light_core(ink) };
    let (unlit, full, halo) = if dark { (0.08, 0.96, 0.16) } else { (0.10, 0.98, 0.10) };
    let (strands_y, strands_b) = fresh_home_strands(cols, oy, half, cycles, ten);

    let mut shape = Shape::with_capacity(cols * rows + cols);
    for j in 0..rows {
        let cy = cy0 + (j as f32 - oy) * pitch;
        let floor = unlit * (1.0 - 0.5 * smoothstep(0.35, 0.95, (cy - cy0).abs() / (size[1] / 2.0).max(1.0)));
        for i in 0..cols {
            let mut inv = 1.0f32;
            for k in 0..4 {
                let d = (j as f32 - strands_y[k][i]).abs();
                let b = (-(d * d) / 0.32).exp() * strands_b[k][i];
                inv *= 1.0 - b.clamp(0.0, 0.98);
            }
            let p = (1.0 - inv).clamp(0.0, 1.0);
            let a = floor + (full - floor) * p.powf(0.88);
            let r = (0.22 + 0.20 * p.powf(0.62)) * pitch;
            let color = ink.mix(core, (p * p * 1.1).clamp(0.0, 0.9));
            let cx = cx0 + (i as f32 - ox) * pitch;
            if p > 0.28 {
                let h = 2.0 * r;
                shape = shape.rounded_rect([cx - h, cy - h, 2.0 * h, 2.0 * h], h, color.alpha(color.a * (halo * p * p).clamp(0.0, 0.42)));
            }
            shape = shape.rounded_rect([cx - r, cy - r, 2.0 * r, 2.0 * r], r, color.alpha(color.a * a.clamp(0.0, 1.0)));
        }
    }
    shape
}

/// Reactive Fresh Home Strand panel (48 pt tall): loose ideation filaments that pull taut as you type.
pub fn fresh_home_scope(tension: f32, k: &rune_kit::Kit) -> El {
    let ten = tension.clamp(0.0, 1.0);
    let ink = k.c.text_muted.mix(k.c.text_accent, 0.50 + 0.50 * ten);
    let dark = k.dark;
    let well = k.c.layer_01.mix(k.c.bg_base, 0.65);
    let edge = k.c.border_base.alpha(k.c.border_base.a * 0.65);
    rune::canvas_with(move |size, _| fresh_home_shape(size, ten, ink, dark))
        .key("conv-welcome-strand")
        .w_full()
        .h(48.0)
        .radius(k.radius.lg)
        .clip_rounded(k.radius.lg)
        .fill(well)
        .border(1.0, edge)
        .inert()
        .a11y_hidden()
}
pub fn empty_scope(w: f32, h: f32, ink: Color) -> El {
    rune::canvas_with(move |size, _| {
        if size[0] <= 0.0 || size[1] <= 0.0 {
            return Shape::new();
        }
        let pitch = if size[0] >= 120.0 { 4.0 } else { 3.4 };
        let cols = ((size[0] - 8.0) / pitch).floor().max(10.0) as usize;
        let rows = ((size[1] - 8.0) / pitch).floor().max(6.0) as usize;
        let (cx0, cy0) = (size[0] / 2.0, size[1] / 2.0);
        let (ox, oy) = ((cols as f32 - 1.0) / 2.0, (rows as f32 - 1.0) / 2.0);
        let core = ink.mix(Color::WHITE, 0.55);
        let mut shape = Shape::with_capacity(cols * rows + 1);
        for j in 0..rows {
            let vn = j as f32 / (rows - 1).max(1) as f32;
            let cy = cy0 + (j as f32 - oy) * pitch;
            for i in 0..cols {
                let un = i as f32 / (cols - 1).max(1) as f32;
                let ends = smoothstep(0.0, 0.08, un).min(smoothstep(0.0, 0.08, 1.0 - un));
                // Three converging ideation strands echoing Icon A (loose left -> nexus -> unified right).
                let converge = smoothstep(0.18, 0.78, un);
                let y_a = lerp(0.24 + 0.08 * (TAU * 1.1 * un).sin(), 0.50, converge);
                let y_b = lerp(0.52 + 0.11 * (TAU * 1.65 * un + 1.2).sin(), 0.50, converge);
                let y_c = lerp(0.76 - 0.09 * (TAU * 0.95 * un + 2.4).sin(), 0.50, converge);
                let mut inv = 1.0f32;
                for (y, wt) in [(y_a, 0.95), (y_b, 0.78), (y_c, 0.75)] {
                    let d = (vn - y) * (rows as f32 - 1.0);
                    let b = (-(d * d) / 0.52).exp() * wt;
                    inv *= 1.0 - b.min(0.95);
                }
                let nexus = (-(un - 0.58).powi(2) / 0.012 - (vn - 0.50).powi(2) / 0.045).exp() * 0.45;
                let p = ((1.0 - inv) * (0.4 + 0.6 * ends) + nexus).clamp(0.0, 1.0);
                let a = 0.08 + 0.86 * p.powf(0.9);
                let r = (0.20 + 0.21 * p.powf(0.65)) * pitch;
                let color = ink.mix(core, (p * p * 0.85).clamp(0.0, 0.85));
                let cx = cx0 + (i as f32 - ox) * pitch;
                shape = shape.rounded_rect([cx - r, cy - r, 2.0 * r, 2.0 * r], r, color.alpha(color.a * a.clamp(0.0, 1.0)));
            }
        }
        shape
    })
    .size(w, h)
    .a11y_hidden()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(s: &Scope, threshold: f32) -> f32 {
        let d = s.dots();
        d.iter().filter(|p| p[0] > threshold).count() as f32 / d.len() as f32
    }
    fn at(tone: Tone, clock: Option<f32>) -> Scope {
        Scope { tone, clock, phase: None, seed: 0.3, cols: 80, rows: 7, untangle: 0.0 }
    }

    #[test]
    fn grids_fit_the_bars() {
        assert_eq!(grid([400.0, COMPOSER_H - 1.0]).1, 7);
        assert_eq!(grid([300.0, CARD_H - 1.0]).1, 5);
        assert_eq!(grid([0.0, 0.0]), (8, 2));
    }

    #[test]
    fn every_tone_lights_filaments_and_leaves_a_bed() {
        for tone in [Tone::Working, Tone::Thinking, Tone::Waiting, Tone::Ready, Tone::Failed, Tone::Queued, Tone::Parked, Tone::Merged] {
            let s = at(tone, Some(1.0));
            let l = lit(&s, 0.2);
            assert!(l > 0.03 && l < 0.85, "{tone:?}: {l}");
            assert!(s.dots().iter().any(|p| p[0] < 0.1), "{tone:?} keeps unlit dots");
        }
    }

    #[test]
    fn only_working_and_thinking_move() {
        for tone in [Tone::Waiting, Tone::Ready, Tone::Failed, Tone::Queued, Tone::Parked, Tone::Merged] {
            assert!(!tone.moves());
            assert_eq!(at(tone, Some(0.4)).dots(), at(tone, Some(2.9)).dots(), "{tone:?} is a still picture");
        }
        for tone in [Tone::Working, Tone::Thinking] {
            assert!(tone.moves());
            assert_ne!(at(tone, Some(0.4)).dots(), at(tone, Some(0.9)).dots(), "{tone:?} moves");
            // Reduce Motion: one still frame, whatever the time.
            assert_eq!(at(tone, None).dots(), at(tone, None).dots());
        }
    }

    #[test]
    fn the_phosphor_holds_light_where_the_filaments_were() {
        // Moving, a dot a filament just left still glows (freshness below 1); still, all light is now.
        let moving = at(Tone::Working, Some(1.3)).dots();
        assert!(moving.iter().any(|p| p[0] > 0.2 && p[1] < 0.9));
        let still = at(Tone::Ready, Some(1.3)).dots();
        assert!(still.iter().filter(|p| p[0] > 0.2).all(|p| p[1] > 0.45));
    }

    #[test]
    fn lifecycle_shapes_tell_states_apart() {
        // Parked: woven left side is brighter than loose right-side wisps.
        let p = at(Tone::Parked, None);
        let d = p.dots();
        let col_power = |i: usize| (0..p.rows).map(|j| d[j * p.cols + i][0]).fold(0.0f32, f32::max);
        assert!(col_power(10) > 0.45 && col_power(p.cols - 10) < 0.3, "{} {}", col_power(10), col_power(p.cols - 10));
        // Ready: filaments converge into a tight unified centre cord (middle row dominates outer rows).
        let r = at(Tone::Ready, None);
        let d = r.dots();
        let row_power = |j: usize| (10..r.cols - 10).map(|i| d[j * r.cols + i][0]).sum::<f32>();
        assert!(row_power(3) > row_power(0) * 3.0, "mid={} top={}", row_power(3), row_power(0));
        // Queued: loose ideation filaments stay sparser and quieter than Working.
        assert!(lit(&at(Tone::Queued, None), 0.35) < lit(&at(Tone::Working, Some(1.0)), 0.35));
    }

    #[test]
    fn the_bar_draws_dots_and_nothing_at_zero_size() {
        let s = at(Tone::Working, Some(0.5));
        assert!(s.shape([0.0, 22.0], Color::WHITE, true, 0.0).is_empty());
        assert!(!s.shape([230.0, 22.0], Color::WHITE, true, 0.0).is_empty());
        // Rounded corners leave out the dots that would sit on the surface's edge.
        let (sq, round) = (s.shape([230.0, 21.0], Color::WHITE, true, 0.0), s.shape([230.0, 21.0], Color::WHITE, true, 11.0));
        assert!(round.ops.len() < sq.ops.len());
        assert_ne!(seed("a"), seed("b"));
    }

    #[test]
    fn fresh_home_filaments_pull_taut_as_tension_rises() {
        let rest = fresh_home_shape([440.0, 48.0], 0.0, Color::WHITE, true);
        let taut = fresh_home_shape([440.0, 48.0], 1.0, Color::WHITE, true);
        assert!(!rest.is_empty() && taut.ops.len() > rest.ops.len());
    }

    #[test]
    fn moving_bars_do_not_evict_still_bars_from_cache() {
        let waiting = at(Tone::Waiting, None);
        let first = waiting.dots();
        for step in 0..40 {
            let _ = at(Tone::Working, Some(step as f32 * 0.033)).dots();
        }
        let second = waiting.dots();
        assert!(std::rc::Rc::ptr_eq(&first, &second), "still lifecycle bar must stay cached across moving frames");
    }

    #[test]
    fn thread_tone_distinguishes_thinking_from_running_tools() {
        use loom_core::activity::ThreadActivity;
        use loom_core::model::ThreadState;

        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        let now = s.now();
        {
            let v = s.view_mut().unwrap();
            let t = v.threads.iter_mut().find(|t| t.id == "t-0001").unwrap();
            t.state = ThreadState::Working;
            v.activity.clear();
        }
        let t = s.thread("t-0001").unwrap().clone();
        assert_eq!(thread_tone(&s, &t), Tone::Thinking, "starting/no activity uses calmer Thinking tone");

        for action in [loom_core::activity::STARTING, loom_core::activity::THINKING, loom_core::activity::WRITING] {
            s.view_mut().unwrap().activity = vec![ThreadActivity {
                tid: "t-0001".into(),
                action: action.into(),
                action_since: now,
                turn_started: now,
                last_event: now,
                queued: 0,
                steps: None,
                wait: None,
                perm_review: None,
            }];
            assert_eq!(thread_tone(&s, &t), Tone::Thinking, "{action} uses Thinking tone");
        }

        s.view_mut().unwrap().activity = vec![ThreadActivity {
            tid: "t-0001".into(),
            action: "running cargo test".into(),
            action_since: now,
            turn_started: now,
            last_event: now,
            queued: 0,
            steps: None,
            wait: None,
            perm_review: None,
        }];
        assert_eq!(thread_tone(&s, &t), Tone::Working, "active tool call uses Working tone");
    }

    #[test]
    fn animating_gates_on_visible_mounted_composer() {
        use crate::state::Screen;
        use loom_core::model::{StateKind, ThreadState};

        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        {
            let v = s.view_mut().unwrap();
            v.busy = false;
            for t in &mut v.threads {
                t.state = StateKind::Idle.into();
            }
            v.threads[0].state = ThreadState::Working;
        }
        // Coordinator view with idle coordinator and a Working thread: the braided composer Strand moves.
        s.open_thread = None;
        s.screen = Screen::Main;
        assert!(animating(&s), "idle coordinator with a Working thread moves its braided composer Strand");

        // When all threads are still (e.g. Ready/Waiting/Failed/Queued/Done), the braided Strand stays still.
        s.view_mut().unwrap().threads[0].state = StateKind::ReadyForReview.into();
        assert!(!animating(&s), "braided Strand with only static threads does not tick 30 fps");

        // Stalled Working thread renders as an Amber frozen knot (Waiting), not a moving wave.
        s.view_mut().unwrap().threads[0].state = ThreadState::Working;
        let working_tid = s.view().unwrap().threads[0].id.clone();
        let stall_since = s.now() - 1200;
        s.view_mut().unwrap().stalls.insert(
            working_tid.clone(),
            loom_core::stall::Stall { tid: working_tid.clone(), kind: loom_core::stall::StallKind::NoProgress, since: stall_since },
        );
        assert!(!animating(&s), "stalled thread freezes as an amber knot without ticking 30 fps");
        s.view_mut().unwrap().stalls.clear();

        // Coordinator busy on Main: yields to Coordinator Indigo composer Strand.
        s.view_mut().unwrap().busy = true;
        assert!(animating(&s), "busy coordinator composer moves on Main");

        // Non-Main screens or open full-pane sheets pause the scope clock.
        s.screen = Screen::Settings;
        assert!(!animating(&s), "Settings screen never ticks scope_clock");
        s.screen = Screen::Review;
        assert!(!animating(&s), "Review screen never ticks scope_clock");
        s.screen = Screen::Main;
        s.overview_open = true;
        assert!(!animating(&s), "Overview sheet pauses scope_clock");
        s.overview_open = false;
        s.view_mut().unwrap().busy = false;

        // Open a Done thread while another thread is Working in the background: nothing on screen moves.
        let working_id = s.view().unwrap().threads[0].id.clone();
        let done_id = s.view().unwrap().threads[1].id.clone();
        s.open_thread = Some(done_id);
        assert!(!animating(&s), "viewing a Done thread does not animate background In progress threads");

        // Open the Working thread: its composer moves, unless Checkpoints sheet covers it.
        s.open_thread = Some(working_id.clone());
        assert!(animating(&s), "open Working thread moves its composer");
        s.checkpoints = Some(working_id);
        assert!(!animating(&s), "Checkpoints sheet pauses scope_clock");
    }

    #[test]
    fn braided_scope_weaves_up_to_six_colored_fibers_and_freezes_under_reduce_motion() {
        let indigo = Color { r: 0.55, g: 0.56, b: 0.94, a: 1.0 };
        let amber = Color { r: 0.94, g: 0.74, b: 0.32, a: 1.0 };
        let green = Color { r: 0.42, g: 0.83, b: 0.59, a: 1.0 };
        let red = Color { r: 1.0, g: 0.56, b: 0.57, a: 1.0 };
        let muted = Color { r: 0.64, g: 0.65, b: 0.67, a: 1.0 };
        let fibers = vec![
            BraidFiber { tone: Tone::Waiting, ink: amber, seed: 0.1, slot: 0, phase: None },
            BraidFiber { tone: Tone::Failed, ink: red, seed: 0.2, slot: 1, phase: None },
            BraidFiber { tone: Tone::Working, ink: indigo, seed: 0.3, slot: 2, phase: None },
            BraidFiber { tone: Tone::Thinking, ink: indigo, seed: 0.4, slot: 3, phase: None },
            BraidFiber { tone: Tone::Ready, ink: green, seed: 0.5, slot: 4, phase: None },
            BraidFiber { tone: Tone::Queued, ink: muted, seed: 0.6, slot: 5, phase: None },
        ];
        let a = BraidedScope { fibers: fibers.clone(), clock: Some(0.5), cols: 80, rows: 7 };
        let b = BraidedScope { fibers: fibers.clone(), clock: Some(1.2), cols: 80, rows: 7 };
        assert!(a.moving());
        assert_ne!(a.dots(), b.dots(), "moving braided fibers advance with the clock");

        // Reduce Motion (clock = None): deterministic still frame, cached across calls.
        let frozen = BraidedScope { fibers: fibers.clone(), clock: None, cols: 80, rows: 7 };
        assert!(!frozen.moving());
        let first = frozen.dots();
        let second = frozen.dots();
        assert!(std::rc::Rc::ptr_eq(&first, &second), "static braided frame is cached");
        assert!(!frozen.shape([400.0, COMPOSER_H], muted, true, 11.0).is_empty());

        // Static-only fibers (Waiting + Ready + Failed + Queued) never move even with a clock.
        let still_only = BraidedScope {
            fibers: vec![
                BraidFiber { tone: Tone::Waiting, ink: amber, seed: 0.1, slot: 0, phase: None },
                BraidFiber { tone: Tone::Ready, ink: green, seed: 0.5, slot: 1, phase: None },
            ],
            clock: Some(1.0),
            cols: 80,
            rows: 7,
        };
        assert!(!still_only.moving());
    }

    #[test]
    fn coordinator_bar_ignores_transient_outcome_and_other_project_status_flashes() {
        use crate::dither::Mode;
        use loom_core::model::{StateKind, ThreadState};

        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        let k = crate::theme::kit(true);
        s.open_thread = None;
        s.clock = 20.0;
        {
            let v = s.view_mut().unwrap();
            v.busy = false;
            for t in &mut v.threads {
                t.state = StateKind::Idle.into();
            }
            v.threads[0].state = ThreadState::Working;
            // Simulate a 7-second post-turn Coordinator outcome AND a waiting thread in another project.
            v.outcome = Some(("Coordinator sent 'Fix tests' to a new thread".into(), 27.0));
        }
        // Add a second project whose Coordinator is busy: must never hijack the open project's strand.
        let mut other = s.projects[0].clone();
        other.slug = "other".into();
        other.name = "Other".into();
        s.projects.push(other);
        s.views.entry("other".into()).or_default().busy = true;

        // Even with outcome active and another project busy, coordinator_bar stays on the braided
        // strand (not hijacked by a global Waiting/Finished/OtherProject flash).
        let _el = coordinator_bar(&s, &k, false);
        assert_eq!(coordinator_braid_label(&s), "1 working");
        assert!(animating(&s));

        // When current project has only static threads (Ready), outcome or another project being
        // busy must not wake 30 fps animation on this project's idle Coordinator strand.
        s.view_mut().unwrap().threads[0].state = StateKind::ReadyForReview.into();
        assert!(!animating(&s), "idle coordinator with only static threads stays still despite outcome or other busy project");

        // While this project's Coordinator IS busy, background Mode::Tool, Mode::Waiting, or
        // Mode::Finished never flips its tone away from steady Thinking.
        assert_eq!(coordinator_tone(Mode::Tool { active: 3 }, true), Tone::Thinking);
        assert_eq!(coordinator_tone(Mode::Waiting, true), Tone::Thinking);
        assert_eq!(coordinator_tone(Mode::Finished, true), Tone::Thinking);
        assert_eq!(coordinator_tone(Mode::Quiet, true), Tone::Thinking);
    }

    #[test]
    fn integrated_phase_and_stable_slots_prevent_jumps_on_tone_or_recency_changes() {
        use loom_core::activity::ThreadActivity;
        use loom_core::model::{StateKind, ThreadState};

        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        let k = crate::theme::kit(true);
        let now = s.now();
        {
            let v = s.view_mut().unwrap();
            v.busy = false;
            for t in &mut v.threads {
                t.state = StateKind::Idle.into();
            }
            v.threads[0].state = ThreadState::Working;
            v.threads[1].state = ThreadState::Working;
            v.threads[0].updated = 100;
            v.threads[1].updated = 200;
            v.activity = vec![
                ThreadActivity { tid: v.threads[0].id.clone(), action: "thinking".into(), action_since: now, turn_started: now, last_event: now, queued: 0, steps: None, wait: None, perm_review: None },
                ThreadActivity { tid: v.threads[1].id.clone(), action: "running cargo test".into(), action_since: now, turn_started: now, last_event: now, queued: 0, steps: None, wait: None, perm_review: None },
            ];
        }
        let tid0 = s.view().unwrap().threads[0].id.clone();
        let tid1 = s.view().unwrap().threads[1].id.clone();

        // Advance for 30 seconds (~900 frames) so any `t * (speed_a - speed_b)` bug would jump by ~16 radians.
        for _ in 0..900 {
            s.scope_clock += 1.0 / 30.0;
            advance_phases(&mut s, 1.0 / 30.0);
        }
        let before = coordinator_fibers_and_ids(&s, &k).0;
        let slot0_before = before.iter().find(|f| f.seed == seed(&tid0)).unwrap().slot;
        let phase0_before = before.iter().find(|f| f.seed == seed(&tid0)).unwrap().phase.unwrap();
        let slot1_before = before.iter().find(|f| f.seed == seed(&tid1)).unwrap().slot;
        let phase1_before = before.iter().find(|f| f.seed == seed(&tid1)).unwrap().phase.unwrap();

        // Flip tid0 from Thinking -> Working, tid1 from Working -> Thinking, AND swap `t.updated` order.
        {
            let v = s.view_mut().unwrap();
            v.threads[0].updated = 500;
            v.threads[1].updated = 100;
            v.activity[0].action = "running cargo test".into();
            v.activity[1].action = "thinking".into();
        }
        s.scope_clock += 1.0 / 30.0;
        advance_phases(&mut s, 1.0 / 30.0);

        let after = coordinator_fibers_and_ids(&s, &k).0;
        let f0 = after.iter().find(|f| f.seed == seed(&tid0)).unwrap();
        let f1 = after.iter().find(|f| f.seed == seed(&tid1)).unwrap();

        // Stable slots: recency reorder never swaps which BRAID_FIBERS entry a thread owns.
        assert_eq!(f0.slot, slot0_before);
        assert_eq!(f1.slot, slot1_before);
        assert_ne!(f0.slot, f1.slot);

        // Continuous phase: one 1/30 s step advances by dt * new_speed (<= 0.04), never a multi-radian jump.
        let d0 = (f0.phase.unwrap() - phase0_before).abs();
        let d1 = (f1.phase.unwrap() - phase1_before).abs();
        assert!(d0 > 0.0 && d0 < 0.05, "tid0 phase jumped by {d0}");
        assert!(d1 > 0.0 && d1 < 0.05, "tid1 phase jumped by {d1}");

        // Verify Scope::strands continuity directly across Thinking -> Working using integrated phase.
        let prev = Scope { tone: Tone::Thinking, clock: Some(s.scope_clock), phase: Some(phase0_before), seed: seed(&tid0), cols: 60, rows: 7, untangle: 0.0 };
        let next = Scope { tone: Tone::Working, clock: Some(s.scope_clock), phase: f0.phase, seed: seed(&tid0), cols: 60, rows: 7, untangle: 0.0 };
        let (ys_prev, _) = &prev.strands(phase0_before, 1)[0];
        let (ys_next, _) = &next.strands(f0.phase.unwrap(), 1)[0];
        let max_dy = ys_prev.iter().zip(ys_next).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(max_dy < 0.65, "filament y-position jumped by {max_dy} rows across Thinking -> Working");
    }

    #[test]
    fn braided_slots_are_distinct_for_colliding_ids_and_sticky_across_departures() {
        use loom_core::model::{StateKind, ThreadState};

        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        let k = crate::theme::kit(true);
        let template = s.view().unwrap().threads[0].clone();
        // Three threads whose numeric IDs all collide under `n % 6` (1, 7, 13 -> all % 6 == 1).
        let ids = ["t-0001", "t-0007", "t-0013"];
        {
            let v = s.view_mut().unwrap();
            v.busy = false;
            v.threads = ids
                .iter()
                .map(|id| {
                    let mut t = template.clone();
                    t.id = (*id).into();
                    t.state = ThreadState::Working;
                    t
                })
                .collect();
        }
        advance_phases(&mut s, 1.0 / 30.0);
        let fibers = coordinator_fibers_and_ids(&s, &k).0;
        let slots: Vec<usize> = fibers.iter().map(|f| f.slot).collect();
        let unique: std::collections::HashSet<usize> = slots.iter().copied().collect();
        assert_eq!(unique.len(), 3, "colliding IDs must receive distinct BRAID_FIBERS slots: {slots:?}");
        let slot_0007 = fibers.iter().find(|f| f.seed == seed("t-0007")).unwrap().slot;
        let slot_0013 = fibers.iter().find(|f| f.seed == seed("t-0013")).unwrap().slot;

        // When t-0001 finishes and leaves the braid, t-0007 and t-0013 keep their sticky slots
        // instead of shifting down and jumping waves.
        s.view_mut().unwrap().threads[0].state = StateKind::Idle.into();
        advance_phases(&mut s, 1.0 / 30.0);
        let after = coordinator_fibers_and_ids(&s, &k).0;
        assert_eq!(after.len(), 2);
        assert_eq!(after.iter().find(|f| f.seed == seed("t-0007")).unwrap().slot, slot_0007);
        assert_eq!(after.iter().find(|f| f.seed == seed("t-0013")).unwrap().slot, slot_0013);
    }

    #[test]
    fn threads_past_the_braid_cap_are_counted_never_silently_dropped() {
        use loom_core::model::ThreadState;

        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        let template = s.view().unwrap().threads[0].clone();
        let make = |s: &mut crate::state::UiState, n: usize| {
            let v = s.view_mut().unwrap();
            v.busy = false;
            v.threads = (1..=n)
                .map(|i| {
                    let mut t = template.clone();
                    t.id = format!("t-{i:04}");
                    t.state = ThreadState::Working;
                    t
                })
                .collect();
        };
        make(&mut s, MAX_BRAID_FIBERS);
        assert_eq!(braided_thread_tones(&s).1, 0, "a full braid hides nothing");
        assert_eq!(coordinator_braid_label(&s), "6 working");
        make(&mut s, MAX_BRAID_FIBERS + 3);
        let (shown, more) = braided_thread_tones(&s);
        assert_eq!((shown.len(), more), (MAX_BRAID_FIBERS, 3));
        assert_eq!(coordinator_braid_label(&s), "6 working, 3 more not shown", "a screen reader hears the rest");
        assert_eq!(coordinator_braid_tooltip(&s, false), "6 strands in motion · +3 more");
        assert_eq!(coordinator_braid_tooltip(&s, true), "Coordinator is working");
    }

    #[test]
    fn coordinator_braid_tooltip_is_plain_first_and_summarizes_states() {
        use loom_core::model::{ThreadState, Wait};

        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        let template = s.view().unwrap().threads[0].clone();
        let mk = |id: &str, state: ThreadState| {
            let mut t = template.clone();
            t.id = id.into();
            t.state = state;
            t
        };

        // Empty -> quiet plain-first tooltip.
        s.view_mut().unwrap().threads.clear();
        assert_eq!(coordinator_braid_tooltip(&s, false), "Quiet · no active threads");

        // 3 working + 1 waiting -> exact plain-first whisper.
        s.view_mut().unwrap().threads = vec![
            mk("t-0001", ThreadState::Working),
            mk("t-0002", ThreadState::Working),
            mk("t-0003", ThreadState::Working),
            mk("t-0004", ThreadState::WaitingOnYou(Wait::Asked { text: "Which?".into() })),
        ];
        assert_eq!(coordinator_braid_tooltip(&s, false), "3 strands in motion · 1 suspended on your reply");

        // Single waiting thread leads with "strand" so it reads clearly alone.
        s.view_mut().unwrap().threads = vec![
            mk("t-0004", ThreadState::WaitingOnYou(Wait::Asked { text: "Which?".into() })),
        ];
        assert_eq!(coordinator_braid_tooltip(&s, false), "1 strand suspended on your reply");
    }

    fn boot_conversation_with_threads() -> rune::Runtime<crate::state::UiState> {
        use loom_core::model::{ThreadState, Wait};
        let mut rt = rune::App::new(crate::spec())
            .init(|| {
                let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
                (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
                let template = s.view().unwrap().threads[0].clone();
                let mk = |id: &str, state: ThreadState| {
                    let mut t = template.clone();
                    t.id = id.into();
                    t.state = state;
                    t
                };
                let v = s.view_mut().unwrap();
                v.busy = false;
                v.threads = vec![
                    mk("t-0001", ThreadState::Working),
                    mk("t-0002", ThreadState::Working),
                    mk("t-0003", ThreadState::Working),
                    mk("t-0004", ThreadState::WaitingOnYou(Wait::Asked { text: "Which?".into() })),
                ];
                s
            })
            .headless_runtime(crate::SIZE, rune::Env::new(true, 2.0));
        rt.frame(1.0 / 60.0);
        rt
    }

    #[test]
    fn coordinator_scope_floor_exposes_tooltip_in_all_branches_without_breaking_composer() {
        use loom_core::model::{ThreadState, Wait};
        let mut rt = boot_conversation_with_threads();
        let scope_help = |rt: &rune::Runtime<crate::state::UiState>| {
            let e = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("composer-scope")).expect("composer-scope mounted");
            (e.rect, e.help)
        };
        let focus_in = |rt: &mut rune::Runtime<crate::state::UiState>, key: &str| {
            let mut inside = false;
            rt.update(|_, tx| inside = tx.focus_within(key));
            inside
        };
        let input_rect = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("composer-input")).expect("composer-input mounted").rect;
        let (ix, iy) = (input_rect[0] + input_rect[2] / 2.0, input_rect[1] + input_rect[3] / 2.0);
        rt.pointer_move(ix, iy);
        rt.frame(1.0 / 60.0);
        rt.pointer_down(ix, iy);
        rt.pointer_up(ix, iy);
        rt.frame(1.0 / 60.0);
        assert!(focus_in(&mut rt, "composer-input"), "composer-input takes focus");

        let scope_el = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("composer-scope")).expect("composer-scope mounted");
        assert_ne!(scope_el.role, "button", "composer-scope stays non-interactive (not promoted to button)");
        assert!(!scope_el.focusable, "composer-scope is not a Tab stop");

        let (rect, help) = scope_help(&rt);
        assert_eq!(help.as_deref(), Some("3 strands in motion · 1 suspended on your reply"));
        rt.pointer_move(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        rt.frame(1.0 / 60.0);
        assert!(focus_in(&mut rt, "composer-input"), "hovering composer-scope keeps composer-input focus");
        rt.key(rune::KeyEvent { key: rune::Key::Text("ok".into()), mods: rune::Mods::default() });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.draft.text, "ok", "typing still lands in composer-input while hovering the floor");

        rt.update(|s, _| {
            let v = s.view_mut().unwrap();
            v.threads.drain(1..);
            v.threads[0].state = ThreadState::WaitingOnYou(Wait::MergeConflict { paths: "src/cart.rs".into() });
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(scope_help(&rt).1.as_deref(), Some("1 conflicting"));

        rt.update(|s, _| { s.view_mut().unwrap().busy = true; });
        rt.frame(1.0 / 60.0);
        assert_eq!(scope_help(&rt).1.as_deref(), Some("Coordinator is working"));

        rt.update(|s, _| {
            let v = s.view_mut().unwrap();
            v.busy = false;
            v.threads.clear();
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(scope_help(&rt).1.as_deref(), Some("Quiet · no active threads"));
    }

    #[test]
    fn switching_projects_preserves_integrated_phases_and_sticky_slots() {
        use loom_core::model::{StateKind, ThreadState};

        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        let k = crate::theme::kit(true);
        let slug_a = s.current.clone().unwrap();
        let template = s.view().unwrap().threads[0].clone();

        // Project A: colliding IDs t-0001 and t-0007; advance 60 frames, then remove t-0001 so
        // t-0007 holds its probed sticky slot (slot 2, not its default preferred slot 1).
        {
            let v = s.view_mut().unwrap();
            v.busy = false;
            v.threads = ["t-0001", "t-0007"]
                .iter()
                .map(|id| {
                    let mut t = template.clone();
                    t.id = (*id).into();
                    t.state = ThreadState::Working;
                    t
                })
                .collect();
        }
        for _ in 0..60 {
            advance_phases(&mut s, 1.0 / 30.0);
        }
        s.view_mut().unwrap().threads[0].state = StateKind::Idle.into();
        advance_phases(&mut s, 1.0 / 30.0);
        let before_a = coordinator_fibers_and_ids(&s, &k).0;
        let slot_a = before_a[0].slot;
        let phase_a = before_a[0].phase.unwrap();
        assert!(phase_a > 2.0, "phase advanced well past default 1.2");

        // Switch to Project B and tick 30 frames there.
        let mut other = s.projects[0].clone();
        other.slug = "other".into();
        other.name = "Other".into();
        s.projects.push(other);
        let mut b_thread = template.clone();
        b_thread.id = "t-0007".into();
        b_thread.state = ThreadState::Working;
        let vb = s.views.entry("other".into()).or_default();
        vb.busy = false;
        vb.threads = vec![b_thread];
        s.current = Some("other".into());
        for _ in 0..30 {
            advance_phases(&mut s, 1.0 / 30.0);
        }

        // Switch back to Project A: both its integrated phase and its sticky slot must survive.
        s.current = Some(slug_a);
        let after_a = coordinator_fibers_and_ids(&s, &k).0;
        assert_eq!(after_a[0].slot, slot_a, "project switch must not reset sticky slot");
        assert!((after_a[0].phase.unwrap() - phase_a).abs() < 1e-9, "project switch must not reset integrated phase");
    }

    #[test]
    fn focus_edge_progress_quantizes_statically_and_handles_edge_ratios() {
        let ink = Color::WHITE;
        let size = [440.0, FOCUS_H];
        assert!(focus_edge_progress_shape([0.0, FOCUS_H], ink, true, Some(0.5)).is_empty());

        let uniform = focus_edge_shape(size, ink, true);
        let none_prog = focus_edge_progress_shape(size, ink, true, None);
        assert_eq!(uniform.ops.len(), none_prog.ops.len(), "None progress matches uniform focus_edge");

        let zero = focus_edge_progress_shape(size, ink, true, Some(0.0));
        let half = focus_edge_progress_shape(size, ink, true, Some(0.5));
        let full = focus_edge_progress_shape(size, ink, true, Some(1.0));
        assert_eq!(zero.ops.len(), uniform.ops.len(), "0% still draws the quiet unlit dot bed");
        assert_eq!(half.ops.len(), uniform.ops.len(), "50% draws lit + unlit dot bed");
        assert_eq!(full.ops.len(), uniform.ops.len(), "100% draws full lit dot bed");
    }

    #[test]
    fn landing_convergence_pulse_flares_at_nexus_settles_to_merged_and_skips_under_reduce_motion() {
        use crate::state::Screen;
        use loom_core::hub::UiEvent;
        use loom_core::model::{StateKind, ThreadState};

        let peak = ConvergenceScope { progress: 0.38, seed: 0.25, cols: 80, rows: 7 };
        let settled = ConvergenceScope { progress: 1.0, seed: 0.25, cols: 80, rows: 7 };
        let peak_dots = peak.dots();
        let settled_dots = settled.dots();
        let nexus_col = (LANDING_NEXUS_U * (peak.cols - 1) as f32).round() as usize;
        let mid_row = peak.rows / 2;
        let peak_nexus = peak_dots[mid_row * peak.cols + nexus_col];
        let settled_nexus = settled_dots[mid_row * settled.cols + nexus_col];
        assert!(peak_nexus[0] > 0.7 && peak_nexus[1] > 0.5, "peak pulse must flare at u=0.56 nexus: {peak_nexus:?}");
        assert!(settled_nexus[1] < 0.05 && settled_nexus[0] < peak_nexus[0], "settled pulse decays calmly into Merged: {settled_nexus:?}");
        let k = crate::theme::kit(true);
        assert!(!peak.shape([400.0, COMPOSER_H], k.c.success.icon, k.c.text_muted, true, 11.0).is_empty());

        // Trigger on clean merge while mounted on Screen::Main.
        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        let slug = s.current.clone().unwrap();
        let tid = s.view().unwrap().threads[0].id.clone();
        s.screen = Screen::Main;
        s.open_thread = Some(tid.clone());
        s.clock = 10.0;
        {
            let v = s.view_mut().unwrap();
            v.busy = false;
            for t in &mut v.threads {
                t.state = StateKind::Idle.into();
            }
            v.threads[0].state = StateKind::ReadyForReview.into();
            v.threads[0].git.landed = false;
        }
        let mut merged_threads = s.view().unwrap().threads.clone();
        merged_threads[0].state = ThreadState::Resolved { at: Some(100), why: "Merged".into() };
        merged_threads[0].git.landed = true;
        s.apply(UiEvent::Threads { slug: slug.clone(), threads: merged_threads.clone() });
        assert!(s.landing_pulse.is_some(), "clean merge on Screen::Main must start 600 ms pulse");
        assert!(landing_pulse_progress(&s, Some(&tid)).is_some());
        assert!(animating(&s), "active convergence pulse animates the mounted composer");

        // Halfway through 600 ms pulse: still animating; past 600 ms: finished & still.
        s.clock = 10.3;
        let mid_p = landing_pulse_progress(&s, Some(&tid)).unwrap();
        assert!((mid_p - 0.5).abs() < 0.02, "expected ~0.5 progress, got {mid_p}");
        s.clock = 10.65;
        assert_eq!(landing_pulse_progress(&s, Some(&tid)), None);
        assert!(!animating(&s), "pulse settles into still Tone::Merged after 600 ms");

        // Reduce Motion: clean merge swaps instantly to Tone::Merged with zero pulse/clock.
        s.landing_pulse = None;
        s.reduced_motion.set(true);
        s.view_mut().unwrap().threads[0].state = StateKind::ReadyForReview.into();
        s.view_mut().unwrap().threads[0].git.landed = false;
        s.clock = 20.0;
        s.apply(UiEvent::Threads { slug, threads: merged_threads });
        assert!(s.landing_pulse.is_none(), "Reduce Motion must never start a landing pulse");
        assert_eq!(clock(&s), None, "Reduce Motion freezes scope::clock to None");
        assert!(!animating(&s));
    }

    #[test]
    fn tangled_conflict_knot_differs_from_severed_failed_and_amber_waiting_and_eases_on_hover() {
        use loom_core::model::{ThreadState, Wait};

        assert!(!Tone::Tangled.moves(), "Tangled conflict is still at rest");
        let t_a = at(Tone::Tangled, Some(0.5));
        let t_b = at(Tone::Tangled, Some(4.0));
        assert_eq!(t_a.dots(), t_b.dots(), "Tangled conflict has zero motion at rest");

        // Geometrically distinct from Severed (Tone::Failed) and Suspended (Tone::Waiting).
        let tangled = at(Tone::Tangled, None);
        assert!(std::rc::Rc::ptr_eq(&tangled.dots(), &at(Tone::Tangled, None).dots()), "still Tangled frame stays cached");
        let severed = at(Tone::Failed, None);
        let waiting = at(Tone::Waiting, None);
        let td = tangled.dots();
        let sd = severed.dots();
        let wd = waiting.dots();
        assert_ne!(td, sd, "Tangled must differ from Severed Failed");
        assert_ne!(td, wd, "Tangled must differ from amber Waiting");

        // Right-hand side continuity: Severed fades out broken wisps on the right, whereas Tangled
        // keeps continuous tense filaments across both sides of u = 0.50.
        let right_power = |d: &[[f32; 2]], cols: usize, rows: usize| -> f32 {
            (0..rows).flat_map(|j| ((cols * 3 / 4)..(cols - 4)).map(move |i| d[j * cols + i][0])).sum()
        };
        assert!(
            right_power(&td, tangled.cols, tangled.rows) > right_power(&sd, severed.cols, severed.rows) * 1.4,
            "Tangled keeps continuous right-hand strands while Severed breaks & fades"
        );

        // Hovering Rebase/Retry eases strands visibly toward alignment.
        let eased = Scope { untangle: TANGLE_HOVER_TARGET, ..tangled };
        assert_ne!(tangled.dots(), eased.dots(), "hover untangle eases knot geometry toward alignment");

        // Merge conflict thread maps to Tone::Tangled and respects Reduce Motion for hover target.
        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        let tid = s.view().unwrap().threads[0].id.clone();
        s.view_mut().unwrap().threads[0].state = ThreadState::WaitingOnYou(Wait::MergeConflict { paths: "src/cart.rs".into() });
        let t = s.thread(&tid).unwrap().clone();
        assert!(is_conflict(&t));
        assert_eq!(thread_tone(&s, &t), Tone::Tangled);
        s.open_thread = Some(tid.clone());
        s.set_tangle_hover(&tid, true);
        assert!((tangle_hover_target(&s) - TANGLE_HOVER_TARGET).abs() < 1e-6);
        s.reduced_motion.set(true);
        assert_eq!(tangle_hover_target(&s), 0.0, "Reduce Motion freezes hover untangle");
        assert!(!tangle_animating(&s));
    }

    #[test]
    fn github_pr_conflict_does_not_mask_working_or_merging_strand() {
        use crate::state::Screen;
        use loom_core::model::{StateKind, ThreadState};
        use loom_core::pr::{Mergeable, PrState, PullRequest};

        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        (crate::scenes::SCENES.iter().find(|(n, _)| *n == "conversation").unwrap().1)(&mut s);
        let tid = s.view().unwrap().threads[0].id.clone();
        s.screen = Screen::Main;
        {
            let v = s.view_mut().unwrap();
            v.busy = false;
            for t in &mut v.threads {
                t.state = StateKind::Idle.into();
            }
            v.threads[0].pr = Some(PullRequest {
                comments: Vec::new(),
                number: 42,
                url: "https://github.com/you/storefront/pull/42".into(),
                state: PrState::Open,
                review: None,
                head: None,
                checked: 0,
                mergeable: Some(Mergeable::Conflicting),
                base_ref: None,
                head_ref: None,
                failing_checks: Vec::new(),
                pending_checks: Vec::new(),
                passed_checks: 0,
                unresolved_threads: 0,
            });
            v.threads[0].state = ThreadState::Working;
            v.activity.clear();
        }
        // Working thread rebasing a conflicting PR: must show moving weave, NOT still Tangled knot.
        let t = s.thread(&tid).unwrap().clone();
        assert!(is_conflict(&t));
        assert!(!is_tangled_conflict(&t), "Working takes precedence over GitHub PR conflict");
        assert_eq!(thread_tone(&s, &t), Tone::Thinking);
        s.open_thread = Some(tid.clone());
        assert!(animating(&s), "open Working thread rebasing a conflicting PR must animate");
        s.open_thread = None;
        let braided = braided_thread_tones(&s).0;
        let fiber = braided.iter().find(|(th, _, _)| th.id == tid).expect("thread in braided strand");
        assert_eq!(fiber.1, Tone::Thinking, "Coordinator braid must show Working/Thinking while rebasing");
        assert!(animating(&s), "Coordinator braid must animate while rebasing a conflicting PR");

        // Merging also takes precedence over a stale Conflicting PR flag.
        s.view_mut().unwrap().threads[0].state = ThreadState::Landing;
        let t_merging = s.thread(&tid).unwrap().clone();
        assert!(!is_tangled_conflict(&t_merging));
        assert_eq!(thread_tone(&s, &t_merging), Tone::Working);

        // Once settled back to ReadyForReview while PR still conflicts, Tangled knot returns.
        s.view_mut().unwrap().threads[0].state = StateKind::ReadyForReview.into();
        let t_ready = s.thread(&tid).unwrap().clone();
        assert!(is_tangled_conflict(&t_ready));
        assert_eq!(thread_tone(&s, &t_ready), Tone::Tangled);
        let braided_after = braided_thread_tones(&s).0;
        let fiber_after = braided_after.iter().find(|(th, _, _)| th.id == tid).expect("thread in braided strand");
        assert_eq!(fiber_after.1, Tone::Tangled);
        assert!(!animating(&s), "settled conflicting PR stays still at rest");
    }

    #[test]
    fn veridian_strand_scopes_strictly_to_active_22pt_composer_track() {
        let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
        assert!(!s.strand_palette.is_veridian(), "Veridian track is off by default");
        assert!(!s.prefs().veridian_strand);

        for dark in [true, false] {
            let k = crate::theme::kit(dark);
            let indigo = k.c.text_accent;
            let veridian = crate::theme::veridian_strand(dark);

            // Off by default: active 22 pt composer stays Loom Indigo.
            s.strand_palette = crate::state::StrandPalette::Indigo;
            assert_eq!(active_composer_ink(&s, &k, indigo, Tone::Working, COMPOSER_H), indigo);
            assert_eq!(active_composer_ink(&s, &k, indigo, Tone::Thinking, COMPOSER_H), indigo);

            // Enabled: shifts ONLY active 22 pt composer Working/Thinking track to Veridian.
            s.strand_palette = crate::state::StrandPalette::Veridian;
            assert_eq!(active_composer_ink(&s, &k, indigo, Tone::Working, COMPOSER_H), veridian);
            assert_eq!(active_composer_ink(&s, &k, indigo, Tone::Thinking, COMPOSER_H), veridian);
            // Non-composer heights (16 pt card, 6 pt strip) and still tones stay untouched.
            assert_eq!(active_composer_ink(&s, &k, indigo, Tone::Working, CARD_H), indigo);
            assert_eq!(active_composer_ink(&s, &k, indigo, Tone::Working, FOCUS_H), indigo);
            for still in [Tone::Waiting, Tone::Tangled, Tone::Failed, Tone::Ready, Tone::Queued, Tone::Parked, Tone::Merged] {
                assert_eq!(active_composer_ink(&s, &k, k.c.warning.icon, still, COMPOSER_H), k.c.warning.icon);
            }
        }

        // UiPrefs persistence round-trips cleanly.
        s.set_veridian_strand(true);
        let json = serde_json::to_string(&s.prefs()).unwrap();
        assert!(json.contains("\"veridian_strand\":true"));
        let decoded: loom_core::model::UiPrefs = serde_json::from_str(&json).unwrap();
        assert!(decoded.veridian_strand);
        s.set_veridian_strand(false);
        assert!(!serde_json::to_string(&s.prefs()).unwrap().contains("veridian_strand"));
    }

    fn boot_settled_scene(name: &str, dark: bool) -> rune::Runtime<crate::state::UiState> {
        let f = crate::scenes::SCENES.iter().find(|(n, _)| *n == name).expect(name).1;
        let mut rt = rune::App::new(crate::spec())
            .init(move || {
                let mut s = crate::bridge::initial_state(crate::bridge::Boot { home: None, providers: None, hub: false });
                f(&mut s);
                s
            })
            .headless_runtime(crate::SIZE, rune::Env::new(dark, 2.0));
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        rt
    }

    fn key_rect(rt: &rune::Runtime<crate::state::UiState>, key: &str) -> [f32; 4] {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing key {key}")).rect
    }

    fn assert_composer_zero_cls(dark: bool) {
        use loom_core::model::{ThreadState, Wait};
        let mut rt = boot_settled_scene("thread-open", dark);
        let base = key_rect(&rt, "thread-composer-scope");
        assert!((base[3] - COMPOSER_H).abs() < 0.5, "dark={dark}: composer track must be 22 pt, got {}", base[3]);

        rt.update(|s, tx| { tx.instant(); s.strand_palette = crate::state::StrandPalette::Veridian; });
        rt.frame(1.0 / 60.0);
        assert_eq!(key_rect(&rt, "thread-composer-scope"), base, "dark={dark}: Veridian toggle causes 0 px CLS");

        rt.update(|s, tx| {
            tx.instant();
            let slug = s.current.clone().unwrap();
            let tid = s.open_thread.clone().unwrap();
            s.clock = 5.2;
            s.landing_pulse = Some(LandingPulse { slug, tid: Some(tid), started_at: 5.0 });
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(key_rect(&rt, "thread-composer-scope"), base, "dark={dark}: Landing pulse causes 0 px CLS");

        rt.update(|s, tx| {
            tx.instant();
            s.landing_pulse = None;
            let tid = s.open_thread.clone().unwrap();
            if let Some(t) = s.view_mut().and_then(|v| v.threads.iter_mut().find(|t| t.id == tid)) {
                t.state = ThreadState::WaitingOnYou(Wait::MergeConflict { paths: "src/cart.rs".into() });
            }
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(key_rect(&rt, "thread-composer-scope")[3], base[3], "dark={dark}: Tangled conflict keeps 22 pt track height");
        let (rx, ry) = rt.find("thread-conflict-rebase").expect("conflict notice shows Rebase action");
        rt.pointer_move(rx, ry);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.tangle_hover.as_deref(), rt.state.open_thread.as_deref(), "dark={dark}: hovering Rebase activates tangle hover ease");
        rt.pointer_move(1.0, 1.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.tangle_hover.is_none(), "dark={dark}: leaving Rebase clears tangle hover");
    }

    #[test]
    fn strand_callbacks_preserve_zero_cls_and_28pt_tile_geometry_in_headless_runtime() {
        for dark in [true, false] {
            assert_composer_zero_cls(dark);

            let mut rt_rev = boot_settled_scene("review-checks-done", dark);
            rt_rev.update(|s, tx| { tx.instant(); s.open_menu = Some("review-safeguards:t-0001".into()); });
            rt_rev.frame(1.0 / 60.0);
            let woven = key_rect(&rt_rev, "review-checks-woven-tile");
            assert!((woven[2] - 28.0).abs() < 0.5 && (woven[3] - 28.0).abs() < 0.5, "dark={dark}: Woven Mail tile must be 28x28 pt, got {woven:?}");

            let mut rt_q = boot_settled_scene("thread-safeguards-done", dark);
            rt_q.update(|s, tx| { tx.instant(); s.open_thread = None; s.inspector.set_open(true); });
            rt_q.frame(1.0 / 60.0);
            let q_woven = key_rect(&rt_q, "needs-ready:t-0001:woven-tile");
            assert!((q_woven[2] - 28.0).abs() < 0.5 && (q_woven[3] - 28.0).abs() < 0.5, "dark={dark}: queue Woven Mail tile must be 28x28 pt, got {q_woven:?}");

            let mut rt_set = boot_settled_scene("loom-settings-advanced", dark);
            assert!(!rt_set.state.strand_palette.is_veridian());
            let (vx, vy) = rt_set.find("loom-settings-veridian-strand").expect("Veridian toggle in Advanced");
            rt_set.pointer_move(vx, vy);
            rt_set.pointer_down(vx, vy);
            rt_set.pointer_up(vx, vy);
            rt_set.frame(1.0 / 60.0);
            assert!(rt_set.state.strand_palette.is_veridian(), "dark={dark}: clicking Advanced toggle turns Veridian track on");
        }
    }

    #[test]
    fn single_thread_braid_lights_harmonic_cord_and_light_core_preserves_chroma() {
        for dark in [true, false] {
            let k = crate::theme::kit(dark);
            // Inks::well on composer Strand tracks uses theme::rail(k) in both themes.
            assert_eq!(Inks::new(&k, k.c.text_accent).well, crate::theme::rail(&k), "dark={dark}: Inks::well uses theme::rail");

            // Full 1-thread BraidedScope sweep: every slot × {Working, Thinking} × {Some, None}
            // must light >= 22% of dots above 0.25 power in both Light and Dark.
            for tone in [Tone::Working, Tone::Thinking] {
                for slot in 0..MAX_BRAID_FIBERS {
                    for clock in [Some(1.0), None] {
                        let single = BraidedScope {
                            fibers: vec![BraidFiber { tone, ink: k.c.text_accent, seed: 0.37, slot, phase: None }],
                            clock,
                            cols: 80,
                            rows: 7,
                        };
                        let dots = single.dots();
                        let frac = dots.iter().filter(|d| d[0] > 0.25).count() as f32 / dots.len() as f32;
                        assert!(
                            frac >= 0.22,
                            "dark={dark}: 1-thread BraidedScope ({tone:?}, slot={slot}, clock={clock:?}) lit only {:.1}% (> 0.25), expected >= 22%",
                            frac * 100.0
                        );
                        assert!(!single.shape([400.0, COMPOSER_H], k.c.text_muted, dark, 11.0).is_empty());
                    }
                }
            }

            // Reduce Motion (clock = None): static and cached across repeated calls.
            let frozen = BraidedScope {
                fibers: vec![BraidFiber { tone: Tone::Thinking, ink: k.c.text_accent, seed: 0.3, slot: 3, phase: None }],
                clock: None,
                cols: 80,
                rows: 7,
            };
            assert!(!frozen.moving());
            let first = frozen.dots();
            let second = frozen.dots();
            assert!(std::rc::Rc::ptr_eq(&first, &second), "dark={dark}: Reduce Motion 1-thread braid must stay cached");
        }

        // Light-mode deep core preserves/lifts OKLab chroma while darkening lightness (vs. black mix).
        let kl = crate::theme::kit(false);
        for (name, ink) in [
            ("accent", kl.c.text_accent),
            ("ready", kl.c.success.icon),
            ("waiting", kl.c.warning.icon),
            ("failed", kl.c.danger.icon),
        ] {
            let [l0, a0, b0, _] = ink.to_oklab();
            let [lc, ac, bc, _] = light_core(ink).to_oklab();
            let [_, ab, bb, _] = ink.mix(Color::BLACK, 0.42).to_oklab();
            let c0 = a0.hypot(b0);
            let cc = ac.hypot(bc);
            let c_black = ab.hypot(bb);
            assert!(lc < l0, "{name}: light_core must darken L ({lc:.3} >= {l0:.3})");
            assert!(cc >= c0 * 0.92, "{name}: light_core must preserve OKLab chroma ({cc:.4} < {:.4})", c0 * 0.92);
            assert!(cc > c_black * 1.15, "{name}: light_core chroma ({cc:.4}) must substantially exceed mix(BLACK, 0.42) ({c_black:.4})");
        }
    }
}
