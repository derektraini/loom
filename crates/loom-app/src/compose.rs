//! The composers' three send modes and the hint line that makes them discoverable.
//!
//! Enter steers (or simply sends when nothing is running), Cmd+Enter interrupts and sends,
//! Option+Enter queues. The hint under each composer states what Enter will do *right now*, and
//! says so plainly where a mode is not available (the coordinator's one-shot turn cannot be
//! steered; a provider without steering gets a queue instead). No silent differences.

use loom_core::hub::SendMode;
use rune::{Key, KeyEvent};

/// The send mode a key asks for, beyond plain Enter (which the field's `on_submit` handles).
pub fn send_mode(ev: &KeyEvent) -> Option<SendMode> {
    if !matches!(ev.key, Key::Enter) || ev.mods.shift {
        return None;
    }
    if ev.mods.cmd {
        Some(SendMode::Interrupt)
    } else if ev.mods.alt {
        Some(SendMode::Queue)
    } else {
        None
    }
}

/// Providers whose running turn accepts a steering message.
pub fn steers(provider: &str) -> bool {
    matches!(provider, "claude" | "pi")
}

/// The hint under the coordinator composer.
pub fn coordinator_hint(busy: bool, paused: bool) -> String {
    if paused {
        "Paused: resume the project to send".to_owned()
    } else if busy {
        "Enter queues this behind the coordinator's turn (it cannot be steered mid-turn) · Cmd+Enter stops the turn and sends · Option+Enter queues too".to_owned()
    } else {
        "Enter sends · Cmd+Enter and Option+Enter send too while nothing is running · Shift+Enter adds a line".to_owned()
    }
}

/// The hint under a thread's composer.
pub fn thread_hint(working: bool, provider: &str, paused: bool) -> String {
    if paused {
        "Paused: resume the project to send".to_owned()
    } else if working && steers(provider) {
        "Enter steers the running turn · Cmd+Enter stops it and sends · Option+Enter queues for when it ends".to_owned()
    } else if working {
        format!("Enter queues: {provider} cannot be steered mid-turn · Cmd+Enter stops the turn and sends · Option+Enter queues too")
    } else {
        "Enter sends straight to this thread · Cmd+Enter and Option+Enter send too while nothing is running · Shift+Enter adds a line".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn key(cmd: bool, alt: bool, shift: bool) -> KeyEvent {
        KeyEvent { key: Key::Enter, mods: Mods { cmd, alt, shift, ..Mods::default() } }
    }

    #[test]
    fn the_modifier_picks_the_mode() {
        assert_eq!(send_mode(&key(false, false, false)), None, "plain Enter is the field's submit");
        assert_eq!(send_mode(&key(true, false, false)), Some(SendMode::Interrupt));
        assert_eq!(send_mode(&key(false, true, false)), Some(SendMode::Queue));
        assert_eq!(send_mode(&key(false, false, true)), None, "Shift+Enter is a new line");
        assert_eq!(send_mode(&KeyEvent { key: Key::Text("x".into()), mods: Mods { cmd: true, ..Mods::default() } }), None);
    }

    #[test]
    fn the_hint_says_what_enter_does_right_now() {
        assert!(thread_hint(false, "claude", false).starts_with("Enter sends"));
        assert!(thread_hint(true, "claude", false).starts_with("Enter steers the running turn"));
        assert!(thread_hint(true, "pi", false).starts_with("Enter steers"), "pi's RPC steers mid-run too");
        // A provider that cannot steer: the fallback is named, not hidden.
        let h = thread_hint(true, "other", false);
        assert!(h.starts_with("Enter queues: other cannot be steered mid-turn"), "{h}");
        assert!(coordinator_hint(false, false).starts_with("Enter sends"));
        assert!(coordinator_hint(true, false).contains("cannot be steered mid-turn"));
        for h in [thread_hint(true, "claude", false), coordinator_hint(true, false)] {
            assert!(h.contains("Cmd+Enter stops") && h.contains("Option+Enter queues"), "{h}");
        }
        assert!(thread_hint(true, "claude", true).starts_with("Paused") && coordinator_hint(true, true).starts_with("Paused"));
    }
}
