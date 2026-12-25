//! Standalone Loom UI Playground on `rune::Playground<UiState>`.
//!
//! Launches directly into the storybook (`Boot { hub: false }`, `.bar(false)`, `.shortcut(None)`
//! so `Shift+Cmd+D` never collides with Review), hosting Tier 1 component labs (`Story<P>`) and
//! Tier 2 categorized `loom_app::scenes::SCENES` with zero access to `~/Library/Application Support/Loom`
//! or `hub.lock`.

pub mod scenes_catalog;
pub mod side;
pub mod stories;

use loom_app::bridge::{self, Boot};
use loom_app::state::UiState;
use rune::{App, AppSpec, Playground};
use std::path::Path;
use std::sync::OnceLock;

/// Window title: `"Loom Playground — <branch>"` when `.git/HEAD` resolves a branch name, else
/// `"Loom Playground"`. Reads only the checkout's git metadata at startup (never on the UI thread).
pub fn window_title() -> &'static str {
    static TITLE: OnceLock<&'static str> = OnceLock::new();
    TITLE.get_or_init(|| match git_branch_short() {
        Some(branch) if !branch.is_empty() => Box::leak(format!("Loom Playground \u{2014} {branch}").into_boxed_str()),
        _ => "Loom Playground",
    })
}

fn git_branch_short() -> Option<String> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent()?.parent()?;
    let dot_git = repo_root.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else if dot_git.is_file() {
        let content = std::fs::read_to_string(&dot_git).ok()?;
        let raw = content.strip_prefix("gitdir:")?.trim();
        let p = Path::new(raw);
        if p.is_absolute() { p.to_path_buf() } else { repo_root.join(p) }
    } else {
        return None;
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let ref_name = head.trim().strip_prefix("ref: ")?;
    let branch = ref_name.strip_prefix("refs/heads/").unwrap_or(ref_name);
    let short = branch.rsplit('/').next().unwrap_or(branch);
    Some(short.to_owned())
}

/// Zero-hub `AppSpec<UiState>` shared between the standalone binary and headless tests.
pub fn playground_spec() -> AppSpec<UiState> {
    let base = loom_app::spec();
    AppSpec {
        title: window_title(),
        size: (1360.0, 880.0),
        min_size: Some((960.0, 600.0)),
        init: || bridge::initial_state(Boot { home: None, providers: None, hub: false }),
        scenes: scenes_catalog::categorized_scenes(),
        ..base
    }
}

/// Playground configuration: always enabled, opens straight into the storybook (`bar(false)`),
/// no shortcut collision with Review (`shortcut(None)`), Tier 1 component labs first, and Tier 2
/// scene subcategories cleanly folded until selected or filtered.
pub fn playground_config() -> Playground<UiState> {
    let pg = Playground::<UiState>::new()
        .enabled(true)
        .bar(false)
        .shortcut(None)
        .group_order(&["Tokens", "Components", "Motion", "Scenes"])
        .folds(scenes_catalog::default_folded_groups, |_| {})
        .sizes(&[
            ("Compact", (420.0, 640.0)),
            ("Card", (560.0, 680.0)),
            ("Sidebar", (280.0, 720.0)),
            ("Wide", (1040.0, 760.0)),
        ]);
    stories::register(pg)
}

/// Normalize CLI arguments so launching `loom-playground` with no arguments (or a single bare
/// story slug) opens directly into the playground stage, while preserving Rune flags like
/// `--playground`, `--scene`, `--list-stories`, `--list-scenes`, `--plan`, and `--help`.
pub fn normalize_args<I: IntoIterator<Item = String>>(args: I) -> Vec<String> {
    let mut out: Vec<String> = args.into_iter().collect();
    if out.len() == 1 && !out[0].starts_with('-') {
        let story = out.remove(0);
        return vec!["--playground".to_owned(), story];
    }
    let has_entry = out.iter().any(|a| {
        matches!(
            a.as_str(),
            "--playground" | "--scene" | "--list-scenes" | "--list-stories" | "--plan" | "--help" | "-h"
        )
    });
    if !has_entry {
        out.push("--playground".to_owned());
    }
    out
}

/// Build the configured `rune::App<UiState>` for windowed or headless runs.
pub fn build_app(args: Vec<String>) -> App<UiState> {
    App::new(playground_spec())
        .args(normalize_args(args))
        .chrome(loom_app::chrome())
        .standard_menus()
        .playground(playground_config())
}

pub fn run() -> std::process::ExitCode {
    build_app(std::env::args().skip(1).collect()).run();
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_starts_with_loom_playground() {
        assert!(window_title().starts_with("Loom Playground"));
    }

    #[test]
    fn normalize_args_handles_defaults_and_bare_slugs() {
        assert_eq!(normalize_args(Vec::<String>::new()), vec!["--playground"]);
        assert_eq!(normalize_args(["components-log-card".to_owned()]), vec!["--playground", "components-log-card"]);
        assert_eq!(normalize_args(["--list-stories".to_owned()]), vec!["--list-stories"]);
    }

    #[test]
    fn scenes_catalog_categories_and_folds_cover_all_categories() {
        let folded = scenes_catalog::default_folded_groups();
        assert_eq!(folded.len(), scenes_catalog::CATEGORIES.len());
        assert_eq!(scenes_catalog::category_for("long-values"), "Stress & Edge Cases");
        assert_eq!(scenes_catalog::category_for("thread-log-card"), "Thread");
        assert_eq!(scenes_catalog::category_for("review-checks"), "Review");
        assert_eq!(scenes_catalog::category_for("settings-workflow"), "Settings");
    }
}
