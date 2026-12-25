//! Tier 1 lab: `Tokens/Palette & Typography` — live OKLCH neutral planes, indigo ladder,
//! five state inks, value inks, WCAG contrast readouts, and typography hierarchy.

use crate::side;
use crate::stories::stage_frame;
use loom_app::theme;
use loom_app::trunc;
use loom_core::model::DisplayState;
use rune::{Color, Cx, El, Story, col, el, row, text};
use rune_kit::{ButtonVariant, Kit};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewScope {
    All,
    Colors,
    Typography,
}

pub struct TokensLab {
    scope: ViewScope,
    show_contrast: bool,
    show_tokens: bool,
    measure: f32,
}

impl Default for TokensLab {
    fn default() -> Self {
        Self { scope: ViewScope::All, show_contrast: true, show_tokens: true, measure: theme::COLUMN }
    }
}

pub fn story() -> Story<TokensLab> {
    Story::new("Tokens/Palette & Typography", TokensLab::default, view)
        .side(side_panel)
        .variant("All tokens", |_| {})
        .variant("Planes & Contrast", |s| {
            s.scope = ViewScope::Colors;
            s.show_contrast = true;
        })
        .variant("Type Ramp", |s| {
            s.scope = ViewScope::Typography;
            s.measure = 640.0;
        })
        .variant("Compact Measure (420 pt)", |s| s.measure = 420.0)
}

fn view(s: &TokensLab, cx: &mut Cx<TokensLab>) -> El {
    let k = theme::kit(cx.system_dark());
    let mut blocks = col().key("tokens-lab").w_full().gap(16.0);

    if matches!(s.scope, ViewScope::All | ViewScope::Colors) {
        blocks = blocks
            .child(planes_card(s, &k))
            .child(indigo_and_states_card(s, &k))
            .child(value_inks_card(s, &k));
    }
    if matches!(s.scope, ViewScope::All | ViewScope::Typography) {
        blocks = blocks.child(typography_card(s, &k));
    }
    stage_frame(&k, s.measure, blocks)
}

fn side_panel(s: &TokensLab, cx: &mut Cx<TokensLab>) -> El {
    let k = theme::kit(cx.system_dark());
    let idx = match s.scope {
        ViewScope::All => 0,
        ViewScope::Colors => 1,
        ViewScope::Typography => 2,
    };
    let scope = side::segments(&k, "tokens-scope", "Scope", &["All", "Colors", "Type"], Some(idx), |s: &mut TokensLab, i, _| {
        s.scope = match i {
            1 => ViewScope::Colors,
            2 => ViewScope::Typography,
            _ => ViewScope::All,
        };
    });
    let contrast = side::switch_row(&k, "tokens-contrast", "Show WCAG contrast", s.show_contrast, |s: &mut TokensLab| {
        s.show_contrast = !s.show_contrast;
    });
    let tokens = side::switch_row(&k, "tokens-details", "Show token names", s.show_tokens, |s: &mut TokensLab| {
        s.show_tokens = !s.show_tokens;
    });
    let measure = side::slider_row(
        &k,
        side::SliderSpec {
            key: "tokens-measure",
            label: "Reading measure",
            value: s.measure,
            range: 340.0..=theme::COLUMN,
            step: 20.0,
            readout: format!("{:.0} pt", s.measure),
        },
        |s: &mut TokensLab, v, _| s.measure = v,
    );
    let reset = side::action_btn(&k, "tokens-reset", "Reset defaults", ButtonVariant::Outline, |s: &mut TokensLab, _| {
        *s = TokensLab::default();
    });
    let copy = side::copy_btn(&k, "tokens-copy", "Copy token summary", |s: &TokensLab| {
        format!(
            "const MEASURE: f32 = {:.1};\nconst SHOW_CONTRAST: bool = {};\n",
            s.measure, s.show_contrast
        )
    });
    col()
        .w_full()
        .gap(10.0)
        .child(side::section(&k, "Tokens inspector", [scope, contrast, tokens, measure]))
        .child(side::section(&k, "Actions", [copy, reset]))
}

fn swatch(s: &TokensLab, k: &Kit, name: &str, token: &str, fill: Color, border: Option<Color>, ratio_against: Option<Color>) -> El {
    let chip = el()
        .size(24.0, 24.0)
        .radius(theme::concentric_radius(k.radius.lg, 6.0, 6.0))
        .fill(fill)
        .border(1.0, border.unwrap_or(k.c.border_weak));
    let mut meta = col().grow(1.0).shrink().min_w(0.0).gap(1.0).child(trunc::end(text(name.to_owned()).font(k.ty.small_medium).color(k.c.text_base), name));
    if s.show_tokens {
        meta = meta.child(trunc::end(theme::tech(k, token), token));
    }
    let mut r = row().w_full().py(2.0).gap(10.0).center_y().child(chip).child(meta);
    if s.show_contrast && let Some(bg) = ratio_against {
        let ratio = theme::contrast(fill, bg);
        r = r.child(theme::tech(k, format!("{ratio:.1}:1")).nowrap());
    }
    r
}

fn planes_card(s: &TokensLab, k: &Kit) -> El {
    let planes: [(&str, &str, Color, Option<Color>); 6] = [
        ("Frame / Sidebar", "k.c.bg_deep", k.c.bg_deep, Some(k.c.border_weak)),
        ("Queue Rail", "theme::rail(k)", theme::rail(k), Some(k.c.border_weak)),
        ("Page", "k.c.bg_base", k.c.bg_base, Some(k.c.border_weak)),
        ("Card", "k.c.layer_01", k.c.layer_01, Some(k.c.border_weak)),
        ("Raised", "k.c.layer_02", k.c.layer_02, Some(k.c.border_base)),
        ("Lifted", "k.c.layer_03", k.c.layer_03, Some(k.c.border_base)),
    ];
    let mut list = col().w_full().gap(2.0);
    for (name, token, color, border) in planes {
        list = list.child(swatch(s, k, name, token, color, border, Some(k.c.text_base)));
    }
    theme::lifted_card(k)
        .key("tokens-planes")
        .padding(14.0)
        .gap(8.0)
        .child(theme::heading(k, "Neutral planes (OKLab hierarchy)"))
        .child(text("Planes step cleanly apart in both themes without heavy outer cages.").font(k.ty.caption()).color(k.c.text_muted).wrap())
        .child(list)
}

fn indigo_and_states_card(s: &TokensLab, k: &Kit) -> El {
    let states = [
        ("Working / Merging", DisplayState::Working),
        ("Waiting on you", DisplayState::WaitingOnYou),
        ("Failed", DisplayState::Failed),
        ("Ready for review", DisplayState::ReadyForReview),
        ("Queued / Done", DisplayState::Queued),
    ];
    let mut rows = col().w_full().gap(6.0);
    for (label, st) in states {
        let ink = theme::state_color(k, st);
        let tile = theme::state_tile(k, &theme::HUB, ink);
        let pill = theme::pill(k, st.label(), ink);
        let ratio = s.show_contrast.then(|| theme::tech(k, format!("{:.1}:1", theme::contrast(ink, k.c.layer_01))).nowrap());
        rows = rows.child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(tile)
                .child(text(label).font(k.ty.small_medium).color(k.c.text_base).grow(1.0).shrink().min_w(0.0))
                .child(pill)
                .children(ratio),
        );
    }
    let ladder = row()
        .w_full()
        .gap(6.0)
        .flex_wrap()
        .child(theme::pill(k, "Contrast", k.c.bg_contrast))
        .child(theme::pill(k, "Submit", theme::primary_fill(k.dark)))
        .child(theme::pill(k, "Accent", k.c.text_accent));
    theme::lifted_card(k)
        .key("tokens-states")
        .padding(14.0)
        .gap(10.0)
        .child(theme::heading(k, "Five state inks & Loom Indigo"))
        .child(ladder)
        .child(rows)
}

fn value_inks_card(s: &TokensLab, k: &Kit) -> El {
    let v = theme::value_inks(k);
    let well_bg = theme::log_well(k);
    let pairs = [
        ("Value String", "v.string", v.string),
        ("Value Number", "v.number", v.number),
        ("Value Path", "v.path", v.path),
        ("Value Info", "v.info", v.info),
    ];
    let well = col()
        .w_full()
        .padding(10.0)
        .gap(4.0)
        .radius(theme::concentric_radius(k.radius.lg, 6.0, 6.0))
        .fill(well_bg)
        .border(1.0, k.c.border_weak)
        .children(pairs.into_iter().map(|(label, tok_name, ink)| {
            let ratio = s.show_contrast.then(|| theme::tech(k, format!("{:.1}:1 on well", theme::contrast(ink, well_bg))).nowrap());
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text(label).font(theme::mono(k.ty.text_xsmall)).color(ink))
                .children(s.show_tokens.then(|| theme::faint(k, tok_name).nowrap()))
                .child(el().grow(1.0))
                .children(ratio)
        }));
    theme::lifted_card(k)
        .key("tokens-values")
        .padding(14.0)
        .gap(8.0)
        .child(theme::heading(k, "Value inks on recessed well"))
        .child(well)
}

fn typography_card(s: &TokensLab, k: &Kit) -> El {
    let place_style = theme::serif_style(k, 20.0, 24.0, -0.35);
    let tech_text = "branch=loom/playground · +142 −18 · 1,284 ms";
    theme::lifted_card(k)
        .key("tokens-type")
        .padding(14.0)
        .gap(10.0)
        .child(theme::heading(k, "Typography ramp"))
        .child(theme::hero_heading(k, "Fresh Home Hero · Geist Serif 28/34"))
        .child(text("Named Place · Geist Serif 20/24").font(place_style).color(k.c.text_base))
        .child(text("Title / Heading · Allo Medium 14/21 (ROND 50)").font(k.ty.body_medium).color(k.c.text_base))
        .child(text("Body prose · Allo Regular 14/21 (ROND 50, ss02, clig 0) — Work is woven out of sight while the surface stays still and readable.").font(k.ty.body).color(k.c.text_base).wrap().w_full())
        .child(text("UI & Label · Allo 13/20 (ROND 50, tnum)").font(k.ty.ui).color(k.c.text_muted))
        .child(text("Caption & Small Wrap · Allo 11/16 (ROND 0 Sharp, tnum)").font(k.ty.caption()).color(k.c.text_muted).wrap().w_full())
        .child(text(tech_text).font(theme::mono(k.ty.text_xsmall)).color(k.c.text_faint).wrap().w_full())
        .children(s.show_tokens.then(|| theme::faint(k, format!("FAMILIES = {:?} · SERIF = {:?}", theme::FAMILIES, theme::SERIF_FAMILY))))
}
