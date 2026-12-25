//! Layer stack for overlays, popups, and sub-screens.
//!
//! One source of truth for which layer is currently on top, whether a blocking modal pauses page
//! shortcuts beneath it, and which layer Escape dismisses.

use crate::state::{Screen, UiState};
use rune::Tx;

/// Open overlays, popups, and sub-screens, ordered from highest (front-most) to lowest priority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Confirm,
    Viewer,
    NewProject,
    CustomizeProject,
    ForkThread,
    CheckoutPr,
    Palette,
    WhatsNew,
    Constellation,
    Overview,
    Menu,
    Checkpoints,
    PromptSnapshot,
    CiteChip,
    Cite,
    Slash,
    Mention,
    CommentDraft,
    NitEdit,
    Settings,
    LoomSettings,
    SubScreen,
}

/// The front-most open layer, if any.
pub fn top_layer(s: &UiState) -> Option<Layer> {
    if s.confirm.is_some() {
        Some(Layer::Confirm)
    } else if s.viewer.is_some() {
        Some(Layer::Viewer)
    } else if s.new_project.open {
        Some(Layer::NewProject)
    } else if s.customize_project.is_some() {
        Some(Layer::CustomizeProject)
    } else if s.fork_dialog.open {
        Some(Layer::ForkThread)
    } else if s.checkout_pr_dialog.open {
        Some(Layer::CheckoutPr)
    } else if s.palette_open {
        Some(Layer::Palette)
    } else if s.whats_new.open {
        Some(Layer::WhatsNew)
    } else if s.constellation_open() {
        Some(Layer::Constellation)
    } else if s.overview_open {
        Some(Layer::Overview)
    } else if s.open_menu.is_some() || s.project_menu.is_some() || s.terminal.context.is_some() || s.terminal.prose_menu.is_some() {
        Some(Layer::Menu)
    } else if s.checkpoints_open().is_some() {
        // Under a menu: a Revert menu opened inside the sheet closes first.
        Some(Layer::Checkpoints)
    } else if s.prompt_snapshot_open().is_some() {
        Some(Layer::PromptSnapshot)
    } else if s.screen == Screen::Main && s.cite_chip.is_some() {
        Some(Layer::CiteChip)
    } else if s.screen == Screen::Main && s.cite.is_some() {
        Some(Layer::Cite)
    } else if crate::view::slash::visible(s).is_some() {
        Some(Layer::Slash)
    } else if crate::view::mention::visible(s).is_some() {
        Some(Layer::Mention)
    } else if s.screen == Screen::Review && s.comment_draft.is_some() {
        Some(Layer::CommentDraft)
    } else if s.screen == Screen::Review && s.nit_edit.is_some() {
        Some(Layer::NitEdit)
    } else if s.screen == Screen::Settings {
        Some(Layer::Settings)
    } else if s.screen == Screen::LoomSettings {
        Some(Layer::LoomSettings)
    } else if s.screen != Screen::Main {
        Some(Layer::SubScreen)
    } else {
        None
    }
}

/// Whether any blocking modal dialog or sheet is open over the page.
pub fn has_blocking_modal(s: &UiState) -> bool {
    s.confirm.is_some()
        || s.viewer.is_some()
        || s.new_project.open
        || s.customize_project.is_some()
        || s.fork_dialog.open
        || s.checkout_pr_dialog.open
        || s.palette_open
        || s.constellation_open()
        || s.overview_open
        || s.whats_new.open
        || s.checkpoints_open().is_some()
        || s.prompt_snapshot_open().is_some()
}

/// Whether any modal, sheet, dialog, menu, popover, or floating queue overlay is open over the workspace.
pub fn has_overlay(s: &UiState) -> bool {
    has_blocking_modal(s)
        || s.open_menu.is_some() || s.project_menu.is_some() || s.terminal.context.is_some() || s.terminal.prose_menu.is_some()
        || (s.screen == Screen::Main && s.cite.is_some())
        || crate::view::slash::visible(s).is_some() || crate::view::mention::visible(s).is_some()
        || s.queue.overlay
}

/// Non-modal popovers/menus that can overlap the sidebar and therefore omit sidebar `.help()`
/// tooltips while open. `thread-details:` and `thread-steps:` are non-modal too, but stay clamped
/// inside `main-pane` and never cover the sidebar.
pub fn has_non_modal_sidebar_overlay(s: &UiState) -> bool {
    let sidebar_menu = s.open_menu.as_deref().is_some_and(|k| !k.starts_with("thread-details:") && !k.starts_with("thread-steps:"));
    sidebar_menu || s.project_menu.is_some() || s.terminal.context.is_some() || s.terminal.prose_menu.is_some()
        || (s.screen == Screen::Main && s.cite.is_some()) || crate::view::slash::visible(s).is_some() || crate::view::mention::visible(s).is_some() || s.queue.overlay
}

/// Dismiss only the front-most layer. Returns `true` when something was dismissed.
pub fn dismiss_top(s: &mut UiState, tx: &mut Tx) -> bool {
    let Some(layer) = top_layer(s) else { return false };
    match layer {
        Layer::Confirm => {
            if matches!(s.confirm, Some(crate::state::Confirm::HubLocked { .. })) {
                return false;
            }
            s.confirm = None;
        }
        Layer::Viewer => crate::view::viewer::close(s),
        Layer::NewProject => s.new_project.open = false,
        Layer::CustomizeProject => s.customize_project = None,
        Layer::ForkThread => s.fork_dialog.open = false,
        Layer::CheckoutPr => s.checkout_pr_dialog.open = false,
        Layer::Palette => s.close_palette(),
        Layer::Constellation => {
            if s.constellation_escape() {
                tx.focus(crate::state::CONSTELLATION_TRIGGER, false);
            }
        }
        Layer::Overview => s.overview_open = false,
        Layer::WhatsNew => s.close_whats_new(),
        Layer::Menu => {
            let target = s.open_menu.as_deref().and_then(|k| if k.starts_with("thread-steps:") { Some("thread-steps") } else if k.starts_with("thread-details:") { Some("thread-details") } else { None });
            (s.open_menu, s.project_menu, s.terminal.context, s.terminal.prose_menu) = (None, None, None, None);
            if let Some(key) = target { tx.focus(key, true); }
        }
        Layer::Checkpoints => s.checkpoints = None,
        Layer::PromptSnapshot => s.prompt_snapshot_sheet = None,
        Layer::CiteChip => s.hide_cite_chip(),
        Layer::Cite => s.cancel_cite(),
        Layer::Slash => s.slash.close(),
        Layer::Mention => s.mention.close(),
        Layer::CommentDraft => s.cancel_comment(),
        Layer::NitEdit => s.cancel_nit_edit(),
        Layer::Settings => s.leave_settings(),
        Layer::LoomSettings => s.leave_loom_settings(),
        Layer::SubScreen => {
            tx.instant();
            s.screen = Screen::Main;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Confirm;

    fn fresh() -> UiState {
        UiState::blank()
    }

    #[test]
    fn confirm_outranks_all_other_layers() {
        let mut s = fresh();
        s.overview_open = true;
        s.palette_open = true;
        assert_eq!(top_layer(&s), Some(Layer::Palette));
        assert!(has_blocking_modal(&s));

        s.confirm = Some(Confirm::Delete { slug: "a".into(), name: "A".into(), worktrees: 0, remove_worktrees: false });
        assert_eq!(top_layer(&s), Some(Layer::Confirm));
        assert!(has_blocking_modal(&s));
        assert!(dismiss_top(&mut s, &mut rune::Tx::default()));
        assert!(s.confirm.is_none() && s.palette_open, "Escape closes the dialog and nothing under it");
    }

    #[test]
    fn inline_popups_do_not_block_page_shortcuts() {
        let mut s = fresh();
        s.open_menu = Some("m".into());
        assert_eq!(top_layer(&s), Some(Layer::Menu));
        assert!(!has_blocking_modal(&s));
    }

    #[test]
    fn the_checkpoints_sheet_blocks_and_a_menu_in_it_closes_first() {
        let mut s = fresh();
        s.open_thread = Some("t-1".into());
        s.checkpoints = Some("t-1".into());
        s.open_menu = Some("checkpoint-menu:2".into());
        assert!(has_blocking_modal(&s));
        assert_eq!(top_layer(&s), Some(Layer::Menu), "the Revert menu is in front of the sheet");
        s.open_menu = None;
        assert_eq!(top_layer(&s), Some(Layer::Checkpoints));
        // A sheet left for a thread that is not the open one is not on screen.
        s.open_thread = Some("t-2".into());
        assert_eq!(top_layer(&s), None);
        assert!(!has_blocking_modal(&s));
    }

    #[test]
    fn subscreen_is_lowest_layer_and_not_blocking() {
        let mut s = fresh();
        s.screen = Screen::Settings;
        assert_eq!(top_layer(&s), Some(Layer::Settings));
        assert!(!has_blocking_modal(&s));
    }

    #[test]
    fn whats_new_sheet_blocks_and_dismisses_cleanly() {
        let mut s = fresh();
        s.open_whats_new();
        assert_eq!(top_layer(&s), Some(Layer::WhatsNew));
        assert!(has_blocking_modal(&s));
        let mut tx = Tx::default();
        assert!(dismiss_top(&mut s, &mut tx));
        assert!(!s.whats_new.open);
        assert_eq!(top_layer(&s), None);
        assert!(!has_blocking_modal(&s));
        assert_eq!(s.last_seen_whats_new.as_deref(), Some(crate::view::whats_new::CURRENT_RELEASE.key));
    }

    #[test]
    fn hidden_composer_popups_do_not_shadow_settings_or_review() {
        let mut s = fresh();
        s.slash.open = Some((crate::compose::Target::Coordinator, 0));
        s.mention.open = Some((crate::compose::Target::Coordinator, 0));
        s.screen = Screen::Settings;
        assert_eq!(top_layer(&s), Some(Layer::Settings));
        s.screen = Screen::Review;
        assert_eq!(top_layer(&s), Some(Layer::SubScreen));
    }

    #[test]
    fn nit_edit_dismisses_before_leaving_review() {
        let mut s = fresh();
        s.screen = Screen::Review;
        s.nit_edit = Some(crate::state::NitEdit { path: "a.txt".into(), line: 2, expected: "two".into(), edit: rune::TextEdit::new("TWO"), saving: false });
        assert_eq!(top_layer(&s), Some(Layer::NitEdit));
        assert!(!has_blocking_modal(&s));
        let mut tx = Tx::default();
        assert!(dismiss_top(&mut s, &mut tx));
        assert!(s.nit_edit.is_none());
        assert_eq!(s.screen, Screen::Review);
        assert_eq!(top_layer(&s), Some(Layer::SubScreen));
    }
}
