//! Tier 1 isolated component labs (`rune::Story<P>`) using real `loom_app` views, tokens,
//! and custom `rune-kit` side panels.

pub mod activity_rail;
pub mod controls;
pub mod emphasis;
pub mod genui_regression;
pub mod log_card;
pub mod motion;
pub mod openui;
pub mod safeguards;
pub mod tokens;

use loom_app::bridge;
use loom_app::state::UiState;
use loom_app::theme;
use loom_app::view::{confirm_dialog, toasts_overlay};
use loom_core::model::Project;
use rune::{El, Playground, ScrollSpec, col};
use rune_kit::Kit;

/// Register all Tier 1 component labs on `pg`.
pub fn register(pg: Playground<UiState>) -> Playground<UiState> {
    pg.story(tokens::story())
        .story(controls::story())
        .story(emphasis::story())
        .story(log_card::story())
        .story(activity_rail::story())
        .story(openui::story())
        .story(genui_regression::story())
        .story(safeguards::story())
        .story(motion::story())
}

/// Fixture state with the `demo` project ("Checkout redesign") open.
pub fn demo_state() -> UiState {
    let mut s = bridge::initial_state(bridge::Boot { home: None, providers: None, hub: false });
    s.current = Some("demo".to_owned());
    s.projects.push(Project {
        id: "p-demo".to_owned(),
        slug: "demo".to_owned(),
        name: "Checkout redesign".to_owned(),
        ..Project::default()
    });
    s
}

/// Scrollable stage container matching Loom's 24 pt gutters and 20 pt scroll-edge fade.
pub fn stage_frame(k: &Kit, max_w: f32, content: El) -> El {
    stage_with_layer(k, max_w, content, Vec::new())
}

/// Same as [`stage_frame`], wired for `UiState` overlays (`confirm_dialog` and `toasts_overlay`).
pub fn ui_stage_frame(s: &UiState, k: &Kit, max_w: f32, content: El, mut layer: Vec<El>) -> El {
    confirm_dialog(s, k, &mut layer);
    toasts_overlay(s, k, &mut layer);
    stage_with_layer(k, max_w, content, layer)
}

fn stage_with_layer(k: &Kit, max_w: f32, content: El, layer: Vec<El>) -> El {
    let scroller = col()
        .key("lab-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(theme::SCROLL_FADE)
        .child(
            col()
                .w_full()
                .items_center()
                .px(theme::GUTTER)
                .py(theme::LIST_PAD)
                .child(content.w_full().max_w(max_w)),
        );
    let body = col()
        .key("lab-stage-root")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(k.c.bg_base)
        .child(k.scroll_bar(scroller));
    rune_kit::root(body, layer)
}
