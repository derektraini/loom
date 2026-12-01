//! Loom's look: a quiet neutral palette with one indigo accent, derived through `Kit::from_palette`
//! so every kit component follows it in light and dark. Plus the few icons the kit lacks and
//! small shared element builders.

use loom_core::model::DisplayState;
use rune::{Color, El, HelpLook, Icon, Tx, col, oklch, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit, PaletteSeed};

pub fn kit(dark: bool) -> Kit {
    let seed = if dark {
        PaletteSeed { bg: oklch(0.2, 0.006, 275.0), fg: oklch(0.94, 0.004, 275.0), accent: oklch(0.72, 0.13, 282.0) }
    } else {
        PaletteSeed { bg: oklch(0.988, 0.002, 275.0), fg: oklch(0.24, 0.012, 275.0), accent: oklch(0.52, 0.17, 282.0) }
    };
    let mut k = Kit::from_palette(seed);
    if !dark {
        light_pass(&mut k);
    }
    k.radius.md = 7.0;
    k.radius.lg = 10.0;
    // Motion tokens (see `motion`). The kit's control/overlay/disclosure slots are typed as
    // springs; they get the token durations with zero bounce, which is an ease-out in shape.
    k.motion.control = rune::Spring::new(motion::PRESS, 0.0);
    k.motion.overlay = rune::Spring::new(motion::POPOVER, 0.0);
    k.motion.disclosure = rune::Spring::new(motion::PANEL, 0.0);
    k.motion.press = Some((motion::ease_out(motion::PRESS).into(), motion::ease_out(motion::PRESS).into()));
    k
}

/// The light theme's own pass (phase 4, R5.20), measured against dark by
/// `the_light_theme_keeps_at_least_the_dark_themes_hierarchy`: the kit derives light as dark
/// inverted, which left the panes, the text tiers and the cards closer together than in dark.
/// Here the sidebar and the window frame sit a step below the page, cards and raised layers
/// step down as far as dark's step up, and muted and faint text are darkened until their
/// contrast on the page and on a card is at least dark's. Dark is untouched.
fn light_pass(k: &mut Kit) {
    let c = &mut k.c;
    let page = c.bg_base;
    let [lp, a, b, _] = page.to_oklab();
    let tone = |l: f32| Color::from_oklab([l, a, b, 1.0]);
    // Surfaces, as OKLab L below the page (dark steps up by 0.04, 0.07, 0.10, 0.13).
    let (l1, l2, l3, l4) = (tone(lp - 0.042), tone(lp - 0.075), tone(lp - 0.105), tone(lp - 0.14));
    c.bg_deep = tone(lp - 0.024);
    c.layer_01 = l1;
    c.layer_02 = l2;
    c.layer_03 = l3;
    c.layer_04 = l4;
    c.bg_button_neutral = l1;
    c.surface_base = l2;
    c.surface_weak = l1;
    c.surface_raised = l1;
    c.surface_raised_base = l1;
    c.surface_raised_hover = l3;
    c.surface_disabled = l2;
    // Text tiers: the lightest ink (toward the page) that still reaches each contrast on both
    // the page and a card. Dark measures muted 7.65 / 6.95 and faint 4.58 / 4.16.
    let fg = c.text_base;
    let fl = fg.to_oklab()[0];
    let ink = |page_min: f32, card_min: f32| {
        let at = |t: f32| tone(lp + (fl - lp) * t);
        let ok = |x: Color| contrast(x, page) >= page_min && contrast(x, l1) >= card_min;
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..30 {
            let mid = (lo + hi) / 2.0;
            if ok(at(mid)) { hi = mid } else { lo = mid }
        }
        at(hi)
    };
    let (muted, faint) = (ink(7.7, 7.0), ink(4.62, 4.2));
    c.text_muted = muted;
    c.text_weak = muted;
    c.icon_muted = muted;
    c.std_icon = muted;
    c.text_faint = faint;
    c.icon_faint = faint;
    c.icon_weaker = faint;
}

/// Loom's motion tokens. Ease-out for entrances, ease-in-out for movement on screen, linear only
/// for constant motion, never ease-in. Nothing in the UI runs past 300 ms except the launch
/// mark, the first-project moment and a completion's band.
///
/// Frequency budget: keyboard-initiated actions and thread switching are instant
/// (`Tx::instant`); hover is the runtime's near-instant default; cards, chips, toasts and state
/// changes get [`appear`]. Everything re-triggerable is state-driven (presence, the dither
/// field), so it retargets mid-flight. Springs are left to drags (the kit's pane resize).
pub mod motion {
    use rune::{Curve, Easing, El, Transition};

    /// `cubic-bezier(0.23, 1, 0.32, 1)`: entrances and exits.
    pub const EASE_OUT: Easing = Easing::cubic(0.23, 1.0, 0.32, 1.0);
    /// `cubic-bezier(0.77, 0, 0.175, 1)`: movement of something already on screen.
    pub const EASE_IN_OUT: Easing = Easing::cubic(0.77, 0.0, 0.175, 1.0);

    /// Press feedback: 100-160 ms.
    pub const PRESS: f32 = 0.12;
    /// Popovers, cards, chips: 125-200 ms.
    pub const POPOVER: f32 = 0.16;
    pub const CARD: f32 = 0.18;
    /// Panels: 200-300 ms.
    pub const PANEL: f32 = 0.24;
    /// Exits run about 20% faster than entrances.
    pub const EXIT_RATIO: f32 = 0.8;
    /// Pressable elements shrink to this while held.
    pub const PRESS_SCALE: f32 = 0.97;
    /// Entrances start from this scale and zero opacity; never from nothing.
    pub const ENTER_SCALE: f32 = 0.95;
    /// The launch letter-mark's whole fade (under 300 ms).
    pub const LAUNCH: f64 = 0.28;
    /// The first project's name materialising: one of the two delight moments. Capped at half
    /// a second (critique: 900 ms of watching a label appear is a loading screen).
    pub const MATERIALIZE: f64 = 0.5;
    /// A tooltip waits this long under a resting pointer before it shows.
    pub const HELP_DELAY: f64 = 0.45;
    /// For this long after one tooltip hides, the next one shows at once (moving along a row of
    /// icon buttons reads each label without waiting again).
    pub const HELP_SKIP: f64 = 0.6;

    pub const fn ease_out(duration: f32) -> Curve {
        Curve::tween(duration, EASE_OUT)
    }
    pub const fn ease_in_out(duration: f32) -> Curve {
        Curve::tween(duration, EASE_IN_OUT)
    }

    /// The standard entrance for a card, chip or segment: scale 0.95 + opacity 0 up to rest,
    /// and out again a little faster. Under Reduce Motion Rune reduces it to a short crossfade.
    pub fn appear(e: El, duration: f32) -> El {
        e.transition(Transition::scale(ENTER_SCALE).combined(Transition::opacity())).transition_motion(ease_out(duration), ease_out(duration * EXIT_RATIO))
    }

    /// Press feedback for anything pressable: scale to 0.97, transform only.
    pub fn press(e: El) -> El {
        e.press_scale(PRESS_SCALE).press_motion(ease_out(PRESS), ease_out(PRESS))
    }

    /// Staggered entrance delay for the `i`-th row of a group (30-80 ms apart, never uniform,
    /// capped so a long list never holds back input).
    pub fn stagger(i: usize) -> f32 {
        const STEPS: [f32; 6] = [0.0, 0.04, 0.075, 0.125, 0.16, 0.21];
        STEPS[i.min(STEPS.len() - 1)]
    }
}

macro_rules! icon {
    ($name:ident, $id:literal, $body:literal) => {
        pub static $name: Icon = Icon { name: $id, view: 16.0, body: $body };
    };
}

icon!(SEND, "loom-send", r#"<path d="M8 12.5V3.5M4 7.5L8 3.5L12 7.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(STOP, "loom-stop", r#"<rect x="4.5" y="4.5" width="7" height="7" rx="1.5" fill="currentColor"/>"#);
icon!(GEAR, "loom-gear", r#"<path d="M3 5H13M3 11H13" stroke="currentColor" stroke-width="1.2" stroke-linecap="round"/><circle cx="6" cy="5" r="1.6" fill="currentColor"/><circle cx="10.5" cy="11" r="1.6" fill="currentColor"/>"#);
icon!(PLUS, "loom-plus", r#"<path d="M8 3.5V12.5M3.5 8H12.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#);
icon!(BACK, "loom-back", r#"<path d="M9.5 3.5L5 8L9.5 12.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(ARROW, "loom-arrow", r#"<path d="M3.5 8H12.5M8.5 4L12.5 8L8.5 12" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(THREAD, "loom-thread", r#"<path d="M4 3.5V9.5C4 10.6 4.9 11.5 6 11.5H12M4 6.5H9.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" fill="none"/>"#);
icon!(CLOCK, "loom-clock", r#"<circle cx="8" cy="8" r="5" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M8 5.2V8L10 9.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" fill="none"/>"#);
icon!(PAUSE, "loom-pause", r#"<path d="M5.5 4V12M10.5 4V12" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#);
icon!(WARN, "loom-warn", r#"<path d="M8 2.8L14 12.8H2Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/><path d="M8 6.5V9.3" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><circle cx="8" cy="11" r="0.8" fill="currentColor"/>"#);
icon!(DOTS, "loom-dots", r#"<circle cx="3.5" cy="8" r="1.2" fill="currentColor"/><circle cx="8" cy="8" r="1.2" fill="currentColor"/><circle cx="12.5" cy="8" r="1.2" fill="currentColor"/>"#);
icon!(TRASH, "loom-trash", r#"<path d="M3.5 4.5H12.5M6.5 4.5V3H9.5V4.5M5 4.5L5.5 13H10.5L11 4.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);
icon!(REVEAL, "loom-reveal", r#"<path d="M6.5 3.5H3.5V12.5H12.5V9.5M9 3.5H12.5V7M12.5 3.5L7.5 8.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#);

/// The house tooltip, set once for the window (`Cx::help_look` in `view::view`): the raised
/// layer with a hairline edge, small type, a short delay and then instant along a row, fading
/// in with the popover token from the entrance scale (out a little faster).
pub fn help_look(k: &Kit) -> HelpLook {
    use motion::*;
    HelpLook::system(k.dark)
        .fill(k.c.surface_raised)
        .ink(k.c.text_base)
        .ring(1.0, k.alpha(k.c.std_border, 0.5))
        .radius(k.radius.md)
        .padding(8.0, 5.0)
        .font(k.ty.text_xsmall)
        .delay(HELP_DELAY)
        .skip_delay(HELP_SKIP)
        .on_focus(true)
        .fade(POPOVER as f64, (POPOVER * EXIT_RATIO) as f64, ENTER_SCALE)
}

/// The one way to make an icon-only button: its label is both its accessible name and its
/// tooltip, so no icon is ever guesswork. Chain what the button does and `.build()` it (press
/// feedback included). `scripts/check_tooltips.py` fails on an `IconButton::new(` anywhere else.
pub fn icon_button<'k>(k: &'k Kit, icon: &'static Icon, label: impl Into<String>) -> IconBtn<'k> {
    let label = label.into();
    IconBtn { k, b: IconButton::new(icon).variant(IconButtonVariant::GhostMuted).label(label.clone()).help(label) }
}

/// An icon-only button on its way to being built (see [`icon_button`]).
pub struct IconBtn<'k> {
    k: &'k Kit,
    b: IconButton,
}

impl IconBtn<'_> {
    pub fn variant(mut self, v: IconButtonVariant) -> Self {
        self.b = self.b.variant(v);
        self
    }
    pub fn control_size(mut self, s: ControlSize) -> Self {
        self.b = self.b.control_size(s);
        self
    }
    pub fn small(self) -> Self {
        self.control_size(ControlSize::Small)
    }
    pub fn disabled(mut self, d: bool) -> Self {
        self.b = self.b.disabled(d);
        self
    }
    pub fn expanded(mut self, on: bool) -> Self {
        self.b = self.b.expanded(on);
        self
    }
    /// A tooltip that says more than the label (a shortcut, say). The label stays the name.
    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.b = self.b.help(text);
        self
    }
    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.b = self.b.on_press(f);
        self
    }
    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.b = self.b.on_press_tx(f);
        self
    }
    pub fn build(self) -> El {
        self.b.build(self.k).press_scale(motion::PRESS_SCALE)
    }
}

/// The colour that names a thread state everywhere (dot, pill, group header), and the only
/// place a state gets one. Five colours in all: accent (something runs), warning (the user is
/// needed), danger (the turn failed), success (ready to review), neutral (nothing asked of anyone). A park Loom will not
/// resume by itself needs the user, so it takes the warning colour.
pub fn state_color(k: &Kit, st: DisplayState) -> Color {
    match st {
        DisplayState::Working | DisplayState::Merging => k.c.text_accent,
        DisplayState::WaitingOnYou | DisplayState::ParkedOnLimit { manual: true } => k.c.warning.icon,
        DisplayState::Failed => k.c.danger.icon,
        DisplayState::ReadyForReview => k.c.success.icon,
        DisplayState::ParkedOnLimit { manual: false } | DisplayState::Queued | DisplayState::Stopped | DisplayState::Done => k.c.text_muted,
    }
}

/// The words and colour for a thread's state pill.
pub fn state_pill(k: &Kit, t: &loom_core::model::ThreadMeta) -> (&'static str, Color) {
    let d = t.display_state();
    (d.label(), state_color(k, d))
}

pub fn dot(c: Color) -> El {
    rune::el().size(8.0, 8.0).radius(4.0).fill(c).a11y_hidden()
}

/// A small rounded label: thread state, origin badge, counts.
pub fn pill(k: &Kit, label: impl Into<String>, ink: Color) -> El {
    row().h(20.0).px(8.0).center().radius(10.0).fill(ink.alpha(0.13)).child(text(label).font(k.ty.text_xsmall_medium).color(ink))
}

pub fn muted(k: &Kit, s: impl Into<String>) -> El {
    text(s).font(k.ty.small).color(k.c.text_muted)
}

pub fn faint(k: &Kit, s: impl Into<String>) -> El {
    text(s).font(k.ty.text_xsmall).color(k.c.text_faint)
}

pub fn heading(k: &Kit, s: impl Into<String>) -> El {
    text(s).font(k.ty.body_medium).color(k.c.text_base)
}

/// A bordered card surface.
pub fn card(k: &Kit) -> El {
    col().w_full().radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_weak)
}

/// A full-width inline banner (paused, CLI missing, coordinator stuck).
pub fn banner(k: &Kit, ink: Color, message: impl Into<String>, action: Option<El>) -> El {
    let mut r = row()
        .w_full()
        .px(14.0)
        .py(9.0)
        .gap(10.0)
        .center_y()
        .radius(k.radius.md)
        .fill(ink.alpha(0.1))
        .border(1.0, ink.alpha(0.3))
        .role("status")
        .child(rune::icon(&WARN, 16.0).color(ink))
        .child(text(message).font(k.ty.small).color(k.c.text_base).wrap().grow(1.0).shrink());
    if let Some(a) = action {
        r = r.child(a);
    }
    r
}

pub fn age(now: i64, then: i64) -> String {
    loom_core::coordinator::prompt::age(now, then)
}

pub fn tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1_000.0),
        _ => format!("{:.2}M", n as f64 / 1_000_000.0),
    }
}

pub fn bytes(n: u64) -> String {
    match n {
        0..=1023 => format!("{n} B"),
        1024..=1_048_575 => format!("{:.1} KB", n as f64 / 1024.0),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0),
    }
}

/// The light theme's measured hierarchy (phase 4, R5.20): what the light-palette test reads,
/// for light and dark alike. Contrast is the WCAG ratio; a lightness step is the OKLab L
/// distance between two surfaces.
#[derive(Clone, Copy, Debug)]
pub struct Hierarchy {
    /// Base, muted and faint text on the page (the main pane).
    pub text_on_page: [f32; 3],
    /// Base, muted and faint text on a card.
    pub text_on_card: [f32; 3],
    /// Page to sidebar, page to card, card to the raised layer above it.
    pub steps: [f32; 3],
    /// A card's border against the page around it.
    pub card_border: f32,
}

pub fn contrast(a: Color, b: Color) -> f32 {
    let (la, lb) = (a.luminance(), b.luminance());
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

pub fn hierarchy(k: &Kit) -> Hierarchy {
    let c = &k.c;
    let l = |x: Color| x.to_oklab()[0];
    let texts = |bg: Color| [contrast(c.text_base, bg), contrast(c.text_muted, bg), contrast(c.text_faint, bg)];
    Hierarchy {
        text_on_page: texts(c.bg_base),
        text_on_card: texts(c.layer_01),
        steps: [(l(c.bg_base) - l(c.bg_deep)).abs(), (l(c.layer_01) - l(c.bg_base)).abs(), (l(c.layer_02) - l(c.layer_01)).abs()],
        card_border: contrast(c.border_weak, c.bg_base),
    }
}

#[cfg(test)]
mod tests {
    use super::motion::*;
    use rune::Easing;

    #[test]
    fn motion_tokens_match_the_design_rules() {
        // Ease-out for entrances, ease-in-out for movement; never ease-in.
        assert_eq!(EASE_OUT, Easing::cubic(0.23, 1.0, 0.32, 1.0));
        assert_eq!(EASE_IN_OUT, Easing::cubic(0.77, 0.0, 0.175, 1.0));
        // Durations: press 100-160 ms, popovers and cards 125-200 ms, panels 200-300 ms.
        assert!((0.10..=0.16).contains(&PRESS));
        assert!((0.125..=0.2).contains(&POPOVER) && (0.125..=0.2).contains(&CARD));
        assert!((0.2..=0.3).contains(&PANEL));
        assert!(LAUNCH < 0.3, "the launch mark is under 300 ms");
        // The first-project moment is capped at half a second (R4.16); its ease is unchanged.
        assert_eq!(MATERIALIZE, 0.5);
        // Tooltips: a short wait, then instant along a row.
        assert!((0.3..=0.7).contains(&HELP_DELAY) && HELP_SKIP > 0.0);
        // Nothing but the two delight moments and a completion runs past 300 ms.
        for d in [PRESS, POPOVER, CARD, PANEL] {
            assert!(d <= 0.3);
        }
        assert_eq!(PRESS_SCALE, 0.97);
        assert_eq!(ENTER_SCALE, 0.95);
        assert!((EXIT_RATIO - 0.8).abs() < 1e-6, "exits about 20% faster");
        // Stagger: 30-80 ms between rows, not uniform, and bounded so input never waits.
        let gaps: Vec<f32> = (1..6).map(|i| stagger(i) - stagger(i - 1)).collect();
        assert!(gaps.iter().all(|g| (0.03..=0.08).contains(g)), "{gaps:?}");
        assert!(gaps.windows(2).any(|w| (w[0] - w[1]).abs() > 0.004), "non-uniform: {gaps:?}");
        assert_eq!(stagger(40), stagger(5));
        // The kit's springs carry the token durations with no bounce.
        let k = super::kit(false);
        assert_eq!(k.motion.overlay, rune::Spring::new(POPOVER, 0.0));
        assert_eq!(k.motion.disclosure, rune::Spring::new(PANEL, 0.0));
        assert!(k.motion.press.is_some());
    }

    #[test]
    fn the_light_theme_keeps_at_least_the_dark_themes_hierarchy() {
        let (light, dark) = (super::hierarchy(&super::kit(false)), super::hierarchy(&super::kit(true)));
        println!("light {light:?}\ndark  {dark:?}");
        let pairs = [
            ("base text on the page", light.text_on_page[0], dark.text_on_page[0]),
            ("muted text on the page", light.text_on_page[1], dark.text_on_page[1]),
            ("faint text on the page", light.text_on_page[2], dark.text_on_page[2]),
            ("base text on a card", light.text_on_card[0], dark.text_on_card[0]),
            ("muted text on a card", light.text_on_card[1], dark.text_on_card[1]),
            ("faint text on a card", light.text_on_card[2], dark.text_on_card[2]),
            ("page to sidebar", light.steps[0], dark.steps[0]),
            ("page to card", light.steps[1], dark.steps[1]),
            ("card to raised", light.steps[2], dark.steps[2]),
            ("card border against the page", light.card_border, dark.card_border),
        ];
        let short: Vec<String> = pairs.iter().filter(|(_, l, d)| l + 1e-4 < *d).map(|(n, l, d)| format!("{n}: light {l:.3} < dark {d:.3}")).collect();
        assert!(short.is_empty(), "{short:#?}");
    }
}
