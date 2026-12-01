//! The composers' send modes, and the send control that carries them.
//!
//! Enter steers (or simply sends when nothing is running), Cmd+Enter interrupts and sends,
//! Option+Enter queues. There is no hint paragraph: the send control's label says what Enter
//! does in the composer's current state ("Send", "Queue", "Steer"), and its tooltip says what
//! Enter and the modifiers do. The label depends only on the composer's state, never on whether
//! text is typed, and Enter sends exactly the mode the label names. A state that refuses
//! messages disables the control and keeps the label; its tooltip is the reason.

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
    matches!(provider, "claude" | "pi" | "codex")
}

/// A composer's send control in one state: its label, its tooltip, the mode Enter (and a press)
/// sends, and whether it can send at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendControl {
    pub label: &'static str,
    /// What Enter and the modifiers do now, or the reason nothing can be sent.
    pub tooltip: String,
    /// What Enter and the button send. `Steer` with nothing running is a plain send.
    pub mode: SendMode,
    /// `Some(reason)` when this state refuses messages (paused, archived).
    pub blocked: Option<String>,
}

/// The coordinator composer's send control. Its one-shot turn cannot be steered, so mid-turn
/// Enter queues behind it; `blocked` is why the project refuses messages (paused).
pub fn coordinator_send(busy: bool, blocked: Option<String>) -> SendControl {
    let (label, tooltip, mode) = if busy {
        ("Queue", "Enter queues this behind the coordinator's turn · Cmd+Enter stops the turn and sends".to_owned(), SendMode::Queue)
    } else {
        ("Send", "Enter sends · Shift+Enter adds a line".to_owned(), SendMode::Steer)
    };
    finish(label, tooltip, mode, blocked)
}

/// A thread composer's send control. Mid-turn Enter steers the running turn, or queues for a
/// provider that cannot be steered (and says so); `blocked` is why the thread refuses messages.
pub fn thread_send(working: bool, provider: &str, blocked: Option<String>) -> SendControl {
    let (label, tooltip, mode) = match (working, steers(provider)) {
        (false, _) => ("Send", "Enter sends to this thread · Shift+Enter adds a line".to_owned(), SendMode::Steer),
        (true, true) => ("Steer", "Enter steers the running turn · Cmd+Enter stops it and sends · Option+Enter queues for after".to_owned(), SendMode::Steer),
        (true, false) => ("Queue", format!("Enter queues: {provider} cannot be steered mid-turn · Cmd+Enter stops the turn and sends"), SendMode::Queue),
    };
    finish(label, tooltip, mode, blocked)
}

fn finish(label: &'static str, tooltip: String, mode: SendMode, blocked: Option<String>) -> SendControl {
    match blocked {
        Some(why) => SendControl { label, tooltip: why.clone(), mode, blocked: Some(why) },
        None => SendControl { label, tooltip, mode, blocked: None },
    }
}

/// Why the coordinator composer refuses messages, if it does.
pub fn coordinator_blocked(paused: bool) -> Option<String> {
    paused.then(|| "Paused: resume the project to send".to_owned())
}

/// Why a thread composer refuses messages, if it does.
pub fn thread_blocked(paused: bool, archived: bool) -> Option<String> {
    if archived {
        Some("Archived: reopen this thread to send it messages".to_owned())
    } else {
        paused.then(|| "Paused: resume the project to send".to_owned())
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

    /// What the hub does with a message sent in `mode` while the composer is `running` and its
    /// turn `can_steer` (`SendMode::Steer` falls back to a queue where a turn cannot be steered).
    fn effect(mode: SendMode, running: bool, can_steer: bool) -> &'static str {
        match (mode, running) {
            (_, false) => "Send",
            (SendMode::Queue, true) => "Queue",
            (SendMode::Steer, true) if can_steer => "Steer",
            (SendMode::Steer, true) => "Queue",
            (SendMode::Interrupt, true) => "Interrupt",
        }
    }

    /// Every state of both composers: the label names exactly what Enter does there, the
    /// tooltip starts by saying it in words, and a refusing state keeps the label and gives the
    /// reason instead.
    #[test]
    fn every_state_s_label_is_what_enter_sends() {
        let mut seen = Vec::new();
        for busy in [false, true] {
            for paused in [false, true] {
                let c = coordinator_send(busy, coordinator_blocked(paused));
                // The coordinator's one-shot turn is never steered.
                assert_eq!(c.label, effect(c.mode, busy, false), "coordinator busy={busy}: {c:?}");
                assert_eq!(c.label, coordinator_send(busy, None).label, "the label does not change when refusing");
                check_words(&c, paused);
                seen.push(c.label);
            }
        }
        for working in [false, true] {
            for provider in ["claude", "pi", "codex", "other"] {
                for (paused, archived) in [(false, false), (true, false), (false, true)] {
                    let c = thread_send(working, provider, thread_blocked(paused, archived));
                    assert_eq!(c.label, effect(c.mode, working, steers(provider)), "thread working={working} {provider}: {c:?}");
                    assert_eq!(c.label, thread_send(working, provider, None).label);
                    check_words(&c, paused || archived);
                    seen.push(c.label);
                }
            }
        }
        for l in ["Send", "Queue", "Steer"] {
            assert!(seen.contains(&l), "{l} is a label some state has");
        }
    }

    fn check_words(c: &SendControl, refused: bool) {
        if refused {
            assert!(c.blocked.is_some() && c.tooltip == *c.blocked.as_ref().unwrap(), "{c:?}");
            assert!(c.tooltip.starts_with("Paused") || c.tooltip.starts_with("Archived"), "{c:?}");
        } else {
            assert!(c.blocked.is_none());
            let verb = match c.label {
                "Send" => "Enter sends",
                "Queue" => "Enter queues",
                _ => "Enter steers",
            };
            assert!(c.tooltip.starts_with(verb), "{c:?}");
        }
    }

    #[test]
    fn the_tooltips_say_what_enter_and_the_modifiers_do() {
        assert_eq!(coordinator_send(false, None).tooltip, "Enter sends · Shift+Enter adds a line");
        assert_eq!(coordinator_send(true, None).tooltip, "Enter queues this behind the coordinator's turn · Cmd+Enter stops the turn and sends");
        assert_eq!(thread_send(false, "claude", None).tooltip, "Enter sends to this thread · Shift+Enter adds a line");
        assert_eq!(thread_send(true, "claude", None).tooltip, "Enter steers the running turn · Cmd+Enter stops it and sends · Option+Enter queues for after");
        assert_eq!(thread_send(true, "pi", None).label, "Steer", "pi's RPC steers mid-run too");
        // A provider that cannot steer: the fallback is named, not hidden.
        let q = thread_send(true, "other", None);
        assert_eq!((q.label, q.mode), ("Queue", SendMode::Queue));
        assert!(q.tooltip.starts_with("Enter queues: other cannot be steered mid-turn") && q.tooltip.contains("Cmd+Enter stops"), "{q:?}");
        // Refusing states: the reason, the label kept.
        let p = thread_send(true, "claude", thread_blocked(true, false));
        assert_eq!((p.label, p.tooltip.as_str()), ("Steer", "Paused: resume the project to send"));
        assert_eq!(thread_send(false, "claude", thread_blocked(false, true)).tooltip, "Archived: reopen this thread to send it messages");
        assert_eq!(coordinator_send(true, coordinator_blocked(true)).label, "Queue");
    }
}
