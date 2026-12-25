//! Tier 2 scene catalog: wraps `loom_app::scenes::SCENES` into `Scenes/<Category>/<name>`
//! paths for `rune::Playground` without modifying any existing key in `loom_app::scenes::SCENES`
//! (preserving `scripts/verify.py` and `--scene <name>` 100%).

use loom_app::scenes::SCENES;
use loom_app::state::UiState;
use std::sync::OnceLock;

pub type SceneEntry = (&'static str, fn(&mut UiState));

/// Tier 2 category names under the top-level `"Scenes"` group.
pub const CATEGORIES: &[&str] = &[
    "Conversation",
    "Thread",
    "Review",
    "Board & Queue",
    "Composer & Popovers",
    "Sidebar & Overview",
    "Settings",
    "Stress & Edge Cases",
];

/// Map a flat scene name from `loom_app::scenes::SCENES` to its Tier 2 category.
pub fn category_for(name: &str) -> &'static str {
    // Stress & edge-case scenes take precedence over generic prefix matching.
    if matches!(
        name,
        "long-values"
            | "long-values-dialog"
            | "strip-crowded"
            | "queue-worst"
            | "thread-steps-long"
            | "long-transcript-scrolled"
            | "code-wrap"
            | "sidebar-many"
            | "sidebar-filter-empty"
            | "write-error-inline"
            | "board-ready-long"
            | "cli-missing"
            | "empty-pi-missing"
            | "empty-pi-auth"
    ) {
        return "Stress & Edge Cases";
    }
    if name.starts_with("settings-") || name.starts_with("loom-settings") {
        return "Settings";
    }
    if name.starts_with("review") || name == "delete-check-undo" {
        return "Review";
    }
    if name.starts_with("board-") || name.starts_with("queue") || name.starts_with("strip-") || name.starts_with("rail-") || name == "ready-chain" || name == "outcome-lines" {
        return "Board & Queue";
    }
    if name.starts_with("composer-") || name.starts_with("autopilot-") || name == "mention-menu" {
        return "Composer & Popovers";
    }
    if name.starts_with("sidebar-") || name.starts_with("overview-") || name.starts_with("image-viewer") || matches!(name, "context" | "new-project" | "palette-open" | "toast") {
        return "Sidebar & Overview";
    }
    if name.starts_with("thread-") || name.starts_with("permission") || name.starts_with("pi-") || name.starts_with("handoff-") || name.starts_with("import-") || name.starts_with("checkpoints-") || matches!(name, "decision" | "terminal-open" | "path-links-thread" | "stall-card" | "transient-retry" | "image-thread") {
        return "Thread";
    }
    "Conversation"
}

/// Categorized copy of `loom_app::scenes::SCENES` (`"Scenes/<Category>/<name>"`), built once.
/// Because Rune splits paths on the last `/`, each entry keeps its exact original `name` for
/// `--playground <name>` deep-linking while grouping cleanly in the sidebar tree.
pub fn categorized_scenes() -> &'static [SceneEntry] {
    static CATALOG: OnceLock<&'static [SceneEntry]> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut entries: Vec<SceneEntry> = Vec::with_capacity(SCENES.len());
        for &(name, func) in SCENES {
            let cat = category_for(name);
            let path: &'static str = Box::leak(format!("Scenes/{cat}/{name}").into_boxed_str());
            entries.push((path, func));
        }
        Box::leak(entries.into_boxed_slice())
    })
}

/// Groups folded on initial playground launch so Tier 1 labs and the 8 Tier 2 category headers
/// sit cleanly in the sidebar without scrolling past 190+ rows immediately.
pub fn default_folded_groups() -> Vec<String> {
    CATEGORIES.iter().map(|cat| format!("Scenes/{cat}")).collect()
}
