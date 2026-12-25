//! Loom's one visual language for "something is happening": a halftone dot field, ordered-dither
//! (Bayer) thresholded. No text glyphs are ever used as visuals.
//!
//! The field's look is a handful of continuous parameters (dot density, wave and pulse depth, a
//! left-to-right fill, how far the ink leans to the accent colour). Each one eases toward the
//! target of the current [`Mode`] on a critically damped spring that keeps its velocity when the
//! target moves, so a state change mid-flight bends the motion instead of restarting it. Nothing
//! here is a keyframe loop: the picture is a pure function of those parameters and a phase.

use rune::{Color, El, Shape};

/// The inline thread-working field: 24 x 7 dots on a 2 pt pitch, 48 x 14 pt.
pub const COLS: usize = 24;
pub const ROWS: usize = 7;
pub const PITCH: f32 = 2.0;
pub const W: f32 = COLS as f32 * PITCH;
pub const H: f32 = ROWS as f32 * PITCH;

/// The 8 x 8 ordered-dither matrix.
const BAYER: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// The dither threshold of a cell, in (0, 1).
pub fn threshold(col: usize, row: usize) -> f32 {
    (BAYER[row % 8][col % 8] as f32 + 0.5) / 64.0
}

/// How lit a dot is for a local density: 0 below its threshold, 1 well above, soft in between,
/// so a moving density fades dots in and out instead of popping them.
pub fn dot(density: f32, col: usize, row: usize) -> f32 {
    smooth((density * 1.1 - threshold(col, row)) / 0.12)
}

fn smooth(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// What the field is saying. One mode at a time; the strip picks it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// Near-empty and still.
    Quiet,
    /// A slow density wave travels across the field.
    Thinking,
    /// Density rises and holds with a soft pulse; more active threads, denser.
    Tool { active: u32 },
    /// Frozen at mid-density in the accent colour. The freeze is the signal.
    Waiting,
    /// Drained, then refilled in proportion to the time elapsed toward the reset.
    Parked { frac: f32 },
    /// Sweeps to a solid band; the strip holds it a beat, then moves on and it dissolves.
    Finished,
}

/// Parameter targets for a mode: `[base, wave, pulse, fill, fill_amt, accent, speed]`.
const N: usize = 7;
const BASE: usize = 0;
const WAVE: usize = 1;
const PULSE: usize = 2;
const FILL: usize = 3;
const FILL_AMT: usize = 4;
const ACCENT: usize = 5;
const SPEED: usize = 6;

fn targets(mode: Mode) -> [f32; N] {
    match mode {
        Mode::Quiet => [0.045, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        Mode::Thinking => [0.34, 0.24, 0.0, 0.0, 0.0, 0.25, 0.34],
        Mode::Tool { active } => [(0.56 + 0.16 * active.saturating_sub(1).min(2) as f32).min(0.9), 0.05, 0.07, 0.0, 0.0, 0.45, 0.8],
        Mode::Waiting => [0.5, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        Mode::Parked { frac } => [0.05, 0.0, 0.0, frac.clamp(0.0, 1.0), 0.9, 0.0, 0.0],
        Mode::Finished => [0.2, 0.0, 0.0, 1.2, 1.0, 0.8, 0.0],
    }
}

/// How quickly each parameter follows its target (rad/s of the critically damped spring).
/// 14 rad/s settles in roughly 0.3 s; the freeze (speed) and the completion sweep are quicker.
const OMEGA: [f32; N] = [14.0, 12.0, 12.0, 11.0, 16.0, 16.0, 30.0];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Eased {
    x: f32,
    v: f32,
    target: f32,
}

impl Eased {
    /// Exact step of a critically damped spring: stable for any `dt`, never overshoots from rest.
    fn step(&mut self, dt: f32, omega: f32) {
        let d = self.x - self.target;
        let e = (-omega * dt).exp();
        let k = self.v + omega * d;
        self.x = self.target + (d + k * dt) * e;
        self.v = (self.v - omega * k * dt) * e;
        // Close enough is there: a field at rest stays bit-for-bit still.
        if self.settled() {
            self.x = self.target;
            self.v = 0.0;
        }
    }
    fn settled(&self) -> bool {
        (self.x - self.target).abs() < 0.002 && self.v.abs() < 0.01
    }
}

/// The animated state behind the strip's dither field.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    p: [Eased; N],
    /// Wave travel and pulse, in cycles. Advances by the eased speed, so a freeze glides to a stop.
    phase: f32,
    mode: Mode,
}

impl Default for Field {
    fn default() -> Self {
        Field::at(Mode::Quiet)
    }
}

/// One frame of the field: plain numbers the canvas closure can own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub base: f32,
    pub wave: f32,
    pub pulse: f32,
    pub fill: f32,
    pub fill_amt: f32,
    pub accent: f32,
    pub phase: f32,
}

impl Frame {
    /// Local density at a column centre (rows share it; the dither matrix makes the texture).
    pub fn density(&self, col: usize) -> f32 {
        let u = (col as f32 + 0.5) / COLS as f32;
        let tau = std::f32::consts::TAU;
        let d = self.base + self.wave * (tau * (u - self.phase)).sin() + self.pulse * (tau * self.phase).sin();
        let band = smooth((self.fill - u) / 0.16 + 0.5);
        (d + (1.0 - d) * self.fill_amt * band).clamp(0.0, 1.0)
    }
    /// Mean lit fraction of the whole field (what a test, or a screen reader label, can read).
    pub fn coverage(&self) -> f32 {
        let mut sum = 0.0;
        for c in 0..COLS {
            for r in 0..ROWS {
                sum += dot(self.density(c), c, r);
            }
        }
        sum / (COLS * ROWS) as f32
    }
}

impl Field {
    /// A field already at rest in `mode` (fixture scenes, reduced motion).
    pub fn at(mode: Mode) -> Field {
        let t = targets(mode);
        let mut p = [Eased::default(); N];
        for i in 0..N {
            p[i] = Eased { x: t[i], v: 0.0, target: t[i] };
        }
        Field { p, phase: 0.2, mode }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Point the field at a mode. Positions and velocities are kept: this is safe to call every
    /// frame and mid-flight.
    pub fn retarget(&mut self, mode: Mode) {
        // A fill that has fully dissolved starts its next sweep from the left edge.
        let filling = matches!(mode, Mode::Parked { .. } | Mode::Finished);
        if filling && !matches!(self.mode, Mode::Parked { .. } | Mode::Finished) && self.p[FILL_AMT].x < 0.02 {
            self.p[FILL] = Eased { x: -0.2, v: 0.0, target: 0.0 };
        }
        self.mode = mode;
        let t = targets(mode);
        for i in 0..N {
            // Leaving a fill mode dissolves the band where it stands instead of sliding it back.
            if i == FILL && !filling {
                self.p[i].target = self.p[i].x;
                self.p[i].v = 0.0;
                continue;
            }
            self.p[i].target = t[i];
        }
    }

    /// Advance by `dt` seconds. Returns whether the picture is still changing (so the caller
    /// knows to ask for another frame); a still field asks for none.
    pub fn step(&mut self, dt: f32) -> bool {
        let dt = dt.clamp(0.0, 0.1);
        for i in 0..N {
            self.p[i].step(dt, OMEGA[i]);
        }
        self.phase = (self.phase + self.p[SPEED].x.max(0.0) * dt).fract();
        self.moving()
    }

    pub fn moving(&self) -> bool {
        self.p.iter().any(|e| !e.settled()) || self.p[SPEED].x > 0.005
    }

    pub fn frame(&self) -> Frame {
        Frame { base: self.p[BASE].x, wave: self.p[WAVE].x, pulse: self.p[PULSE].x, fill: self.p[FILL].x, fill_amt: self.p[FILL_AMT].x, accent: self.p[ACCENT].x.clamp(0.0, 1.0), phase: self.phase }
    }

    /// The still picture of the current mode: density and colour only (reduced motion).
    pub fn still_frame(&self) -> Frame {
        let t = targets(self.mode);
        Frame { base: t[BASE] + t[WAVE] * 0.4, wave: 0.0, pulse: 0.0, fill: t[FILL], fill_amt: t[FILL_AMT], accent: t[ACCENT], phase: 0.0 }
    }
}

/// The field as an element (an inline indicator beside its words): `ink` at rest, leaning to
/// `accent` as the frame asks.
pub fn field(frame: Frame, ink: Color, accent: Color) -> El {
    sized(rune::canvas_with(move |size, _| field_shape(frame, size, ink, accent)))
}

/// The strip's field as frames `bridge::strip_tick` publishes (30 fps), for [`live`] fields to
/// paint without a view build: a view build per step rebuilt the whole window every frame
/// while a thread worked.
#[derive(Clone, Debug, Default)]
pub struct LiveFrame {
    rev: rune::LiveRev,
    now: std::sync::Arc<std::sync::Mutex<Option<Frame>>>,
}

impl LiveFrame {
    /// Makes `frame` what live fields draw, and repaints them.
    pub fn publish(&self, frame: Frame) {
        *self.now.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(frame);
        self.rev.bump();
    }

    fn get(&self) -> Option<Frame> {
        *self.now.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// An inline "working" indicator: the strip's live field, or its still picture under Reduce
/// Motion. Until the first publish (fixtures), it draws the frame the view saw.
pub fn live(s: &crate::state::UiState, ink: Color, accent: Color) -> El {
    if s.reduced_motion.get() {
        return field(s.field.still_frame(), ink, accent);
    }
    let (seen, live) = (s.field.frame(), s.field_live.clone());
    sized(rune::canvas_with_live(&s.field_live.rev, move |size, _, _| field_shape(live.get().unwrap_or(seen), size, ink, accent)))
}

fn sized(canvas: El) -> El {
    // Keyed so a scene can count the fields on screen (R3.9: one outside a thread panel).
    canvas.size(W, H).key("dither-field")
}

fn field_shape(frame: Frame, size: [f32; 2], ink: Color, accent: Color) -> Shape {
    let (cw, ch) = (size[0] / COLS as f32, size[1] / ROWS as f32);
    let d = cw.min(ch) * 0.78;
    let color = ink.mix(accent, frame.accent);
    let mut shape = Shape::new();
    for c in 0..COLS {
        let density = frame.density(c);
        for r in 0..ROWS {
            // A faint ghost of every dot keeps the field's footprint readable when it is quiet.
            let a = 0.07 + 0.93 * dot(density, c, r);
            shape = shape.rounded_rect([c as f32 * cw + (cw - d) / 2.0, r as f32 * ch + (ch - d) / 2.0, d, d], d / 2.0, color.alpha(color.a * a));
        }
    }
    shape
}

// ---- still pictures -------------------------------------------------------------------------

/// A still Strand ideation picture for empty states: loose asymmetric filaments on a quiet dot
/// bed, echoing Icon A (Converging Strands). No motion, ever.
pub fn loom_illustration(w: f32, h: f32, ink: Color) -> El {
    crate::scope::empty_scope(w, h, ink)
}

/// Unsigned Euclidean distance from `(u, v)` to the ellipse `(u / a)^2 + (v / b)^2 = 1`.
fn ellipse_dist(u: f32, v: f32, a: f32, b: f32) -> f32 {
    let ((x, y), ab2) = ((u.abs(), v.abs()), b * b - a * a);
    let mut t = (a * y).atan2(b * x);
    for _ in 0..3 {
        let (st, ct) = t.sin_cos();
        let (g, gp) = (ab2 * st * ct + a * x * st - b * y * ct, ab2 * (ct * ct - st * st) + a * x * ct + b * y * st);
        if gp > 1e-6 { t = (t - g / gp).clamp(0.0, std::f32::consts::FRAC_PI_2); }
    }
    let (st, ct) = t.sin_cos();
    (x - a * ct).hypot(y - b * st)
}

/// Density of Loom's Direction G (Multi-Filament Knot) emblem (two ±45° elliptical filament
/// bundles interlacing at four over-under crossings) at `(u, v)` in the unit square.
pub fn mark_density(u: f32, v: f32) -> f32 {
    let ((dx, dy), s) = ((u - 0.5, v - 0.5), std::f32::consts::FRAC_1_SQRT_2);
    let d1 = ellipse_dist((dx + dy) * s, (-dx + dy) * s, 0.36, 0.195);
    let d2 = ellipse_dist((dx - dy) * s, (dx + dy) * s, 0.36, 0.195);
    let (band, gap) = (|d: f32| (-(d * d) / 0.0022).exp(), |d: f32| smooth((d - 0.042) / 0.045));
    let (b1, b2) = if dy.abs() > dx.abs() { (band(d1), band(d2) * 0.84 * gap(d1)) } else { (band(d1) * gap(d2), band(d2) * 0.88) };
    b1.max(b2).clamp(0.0, 1.0)
}

/// The Direction G (Multi-Filament Knot) emblem on a dot bed at `presence` (1 = whole, 0 = gone).
pub fn mark(size: f32, presence: f32, ink: Color) -> El {
    rune::canvas_with(move |sz, _| {
        let pitch = 4.0;
        let n = (sz[0] / pitch).floor().max(8.0) as usize;
        let core = ink.mix(Color::WHITE, 0.65);
        let mut shape = Shape::with_capacity(n * n);
        for c in 0..n {
            for r in 0..n {
                let d = mark_density((c as f32 + 0.5) / n as f32, (r as f32 + 0.5) / n as f32) * presence;
                if d > 0.04 {
                    let rad = (0.18 + 0.24 * d.powf(0.65)) * pitch;
                    let cx = (c as f32 + 0.5) * pitch;
                    let cy = (r as f32 + 0.5) * pitch;
                    let color = ink.mix(core, (d * d * 0.85).clamp(0.0, 0.85));
                    shape = shape.rounded_rect([cx - rad, cy - rad, 2.0 * rad, 2.0 * rad], rad, color.alpha(color.a * d.clamp(0.0, 1.0)));
                }
            }
        }
        shape
    })
    .size(size, size)
    .a11y_hidden()
}

/// A dither veil over freshly created text: at `cover` 1 it hides what is under it, and it
/// dissolves left to right as `cover` falls to 0, so the text materialises through the dots.
pub fn veil(cover: f32, paper: Color, spark: Color) -> El {
    rune::canvas_with(move |size, _| {
        let pitch = 2.0;
        let (cols, rows) = ((size[0] / pitch).ceil() as usize, (size[1] / pitch).ceil() as usize);
        let mut shape = Shape::new();
        for c in 0..cols {
            let u = (c as f32 + 0.5) / cols.max(1) as f32;
            // The dissolve front runs ahead on the left.
            let d = (cover * 1.6 - (1.0 - u) * 0.6).clamp(0.0, 1.0);
            for r in 0..rows {
                let a = dot(d, c, r);
                if a > 0.02 {
                    // Dots about to vanish take the accent, so the front reads as a weave of light.
                    let near = (d * 1.1 - threshold(c, r)).abs() < 0.08;
                    let color = if near { spark } else { paper };
                    shape = shape.rect([c as f32 * pitch, r as f32 * pitch, pitch, pitch], color.alpha(color.a * a));
                }
            }
        }
        shape
    })
    .a11y_hidden()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    fn run(f: &mut Field, secs: f32) {
        for _ in 0..(secs / DT) as usize {
            f.step(DT);
        }
    }

    #[test]
    fn the_matrix_is_a_real_bayer_dither() {
        let mut seen = [false; 64];
        for r in 0..8 {
            for c in 0..8 {
                seen[BAYER[r][c] as usize] = true;
            }
        }
        assert!(seen.iter().all(|s| *s), "every threshold 0..64 appears once");
        // Ordered dither: coverage tracks density.
        let cov = |d: f32| (0..8).flat_map(|r| (0..8).map(move |c| (c, r))).filter(|(c, r)| d > threshold(*c, *r)).count();
        assert_eq!(cov(0.0), 0);
        assert_eq!(cov(0.5), 32);
        assert_eq!(cov(1.0), 64);
    }

    #[test]
    fn quiet_is_near_empty_and_still() {
        let mut f = Field::at(Mode::Quiet);
        assert!(!f.step(DT), "a quiet field asks for no frames");
        assert!(f.frame().coverage() < 0.08, "{}", f.frame().coverage());
        let a = f.frame();
        run(&mut f, 1.0);
        assert_eq!(a, f.frame(), "nothing moves while quiet");
    }

    #[test]
    fn thinking_travels_a_wave_and_tool_is_denser_with_more_work() {
        let mut f = Field::at(Mode::Quiet);
        f.retarget(Mode::Thinking);
        run(&mut f, 1.0);
        let a = f.frame();
        assert!(f.moving());
        assert!(a.wave > 0.2);
        let left_then = a.density(2);
        run(&mut f, 0.7);
        assert!((f.frame().density(2) - left_then).abs() > 0.05, "the wave moved across the field");

        let dens = |n: u32| {
            let mut f = Field::at(Mode::Quiet);
            f.retarget(Mode::Tool { active: n });
            run(&mut f, 1.5);
            f.frame().base
        };
        assert!(dens(1) > 0.5 && dens(2) > dens(1) + 0.1, "denser means more active");
        let mut f = Field::at(Mode::Tool { active: 1 });
        run(&mut f, 0.5);
        assert!(f.frame().pulse > 0.05 && f.moving(), "a tool run holds with a soft pulse");
    }

    #[test]
    fn waiting_freezes_at_mid_density_in_the_accent() {
        let mut f = Field::at(Mode::Thinking);
        run(&mut f, 0.8);
        f.retarget(Mode::Waiting);
        run(&mut f, 1.2);
        assert!(!f.moving(), "the freeze is the signal: no frames while waiting");
        let fr = f.frame();
        assert!((fr.base - 0.5).abs() < 0.01 && fr.wave.abs() < 0.01 && fr.accent > 0.98);
        let before = f.frame();
        run(&mut f, 1.0);
        assert_eq!(before, f.frame());
    }

    #[test]
    fn parked_refills_with_the_time_elapsed_toward_the_reset() {
        let cov = |frac: f32| Field::at(Mode::Parked { frac }).frame().coverage();
        assert!(cov(0.0) < 0.12, "drained at the start: {}", cov(0.0));
        assert!(cov(0.5) > cov(0.1) + 0.2 && cov(1.0) > cov(0.5) + 0.2, "{} {} {}", cov(0.1), cov(0.5), cov(1.0));
        // The fill grows from the left: the field is the countdown.
        let fr = Field::at(Mode::Parked { frac: 0.5 }).frame();
        assert!(fr.density(2) > 0.8 && fr.density(COLS - 2) < 0.2);
    }

    #[test]
    fn finished_sweeps_to_a_solid_band_then_dissolves_to_quiet() {
        let mut f = Field::at(Mode::Tool { active: 1 });
        f.retarget(Mode::Finished);
        run(&mut f, 0.2);
        let mid = f.frame();
        assert!(mid.density(1) > mid.density(COLS - 1), "the band sweeps in from the left");
        run(&mut f, 0.6);
        assert!(f.frame().coverage() > 0.95, "solid band: {}", f.frame().coverage());
        f.retarget(Mode::Quiet);
        run(&mut f, 1.2);
        assert!(f.frame().coverage() < 0.08 && !f.moving(), "dissolved back to quiet");
    }

    #[test]
    fn density_is_continuous_and_retargets_mid_flight() {
        // Change the target every few frames, mid-motion, through every mode. No parameter may
        // jump: the largest step between two frames stays small, and velocity carries over.
        let modes = [Mode::Thinking, Mode::Tool { active: 2 }, Mode::Waiting, Mode::Parked { frac: 0.4 }, Mode::Finished, Mode::Quiet, Mode::Tool { active: 1 }, Mode::Thinking];
        let mut f = Field::at(Mode::Quiet);
        let mut prev = f.frame();
        let mut worst = 0.0f32;
        for i in 0..600 {
            if i % 7 == 0 {
                f.retarget(modes[(i / 7) % modes.len()]);
            }
            f.step(DT);
            let cur = f.frame();
            for (a, b) in [(prev.base, cur.base), (prev.wave, cur.wave), (prev.pulse, cur.pulse), (prev.accent, cur.accent), (prev.fill_amt, cur.fill_amt)] {
                worst = worst.max((a - b).abs());
            }
            prev = cur;
        }
        assert!(worst < 0.09, "largest per-frame change {worst}: stepped, not eased");
        // And an interrupted move does not restart: retargeting to the same place is a no-op.
        let mut a = Field::at(Mode::Quiet);
        a.retarget(Mode::Tool { active: 1 });
        run(&mut a, 0.1);
        let mut b = a.clone();
        b.retarget(Mode::Tool { active: 1 });
        a.step(DT);
        b.step(DT);
        assert_eq!(a.frame(), b.frame());
    }

    #[test]
    fn the_still_frame_is_density_and_colour_only() {
        let f = Field::at(Mode::Thinking);
        let s = f.still_frame();
        assert_eq!((s.wave, s.pulse), (0.0, 0.0));
        assert!(s.base > 0.3);
        assert!(Field::at(Mode::Waiting).still_frame().accent > 0.99);
    }

    #[test]
    fn the_still_pictures_have_ink_and_gaps() {
        let lit = |f: &dyn Fn(f32, f32) -> f32| {
            let mut n = 0;
            for c in 0..32 {
                for r in 0..32 {
                    if dot(f((c as f32 + 0.5) / 32.0, (r as f32 + 0.5) / 32.0), c, r) > 0.5 {
                        n += 1;
                    }
                }
            }
            n as f32 / 1024.0
        };
        let mark = lit(&mark_density);
        assert!(mark > 0.1 && mark < 0.6, "{mark}");
        // Direction G central aperture is open, and the four symmetric crossings are lit.
        assert!(mark_density(0.5, 0.5) < 0.05, "center aperture should stay open");
        assert!(mark_density(0.5, 0.26) > 0.8, "top crossing should be lit");
        assert!(mark_density(0.5, 0.74) > 0.8, "bottom crossing should be lit");
        assert!(mark_density(0.26, 0.5) > 0.7, "left crossing should be lit");
        assert!(mark_density(0.74, 0.5) > 0.7, "right crossing should be lit");
    }

}
