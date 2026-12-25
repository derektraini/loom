//! The composers' send modes, and the send control that carries them.
//!
//! Enter queues while a turn is running (or simply sends when nothing is running),
//! Cmd+Shift+Enter steers a working thread, Cmd+Enter interrupts and sends, and Option+Enter
//! queues. There is no hint paragraph: the send control's label says what Enter does in the
//! composer's current state ("Send", "Queue"), and its tooltip says what Enter and the modifiers
//! do. The label depends only on the composer's state, never on whether text is typed, and Enter
//! sends exactly the mode the label names. A state that refuses messages disables the control and
//! keeps the label; its tooltip is the reason.

use crate::theme;
use crate::trunc;
use loom_core::hub::SendMode;
use rune::{El, Key, KeyEvent, row, text};
use rune_kit::{Button, ButtonVariant, Kit};
use std::path::PathBuf;

/// Vertical gap between a composer and an anchored popup above it (`/` slash skills, `@` mentions).
pub const GAP: f32 = 6.0;

/// Which composer an action or popup belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Coordinator,
    Thread,
}

impl Target {
    pub fn anchor(self) -> &'static str {
        match self {
            Target::Coordinator => "composer",
            Target::Thread => "thread-composer",
        }
    }
    pub fn input(self) -> &'static str {
        match self {
            Target::Coordinator => "composer-input",
            Target::Thread => "thread-composer-input",
        }
    }
}

/// Thresholds past which a plain-text paste collapses into a removable chip above the composer
/// instead of flooding the input field. Full text expands verbatim on send.
pub const PASTE_CHIP_LINES: usize = 15;
pub const PASTE_CHIP_CHARS: usize = 1_200;

/// One large pasted text block held as a quiet chip above a composer until sent or removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasteChunk {
    pub id: u64,
    pub text: String,
    pub lines: usize,
    pub preview: String,
}

impl PasteChunk {
    pub fn new(id: u64, raw: &str) -> Self {
        let text = raw.replace("\r\n", "\n").replace('\r', "\n");
        let lines = text.lines().count().max(1);
        let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        let preview: String = first.chars().take(160).collect();
        Self { id, text, lines, preview }
    }

    /// `"Pasted · 42 lines"` / `"Pasted · 1 line"`.
    pub fn label(&self) -> String {
        format!("Pasted · {} {}", self.lines, if self.lines == 1 { "line" } else { "lines" })
    }
}

/// A stashed composer draft (Ctrl+S), holding text, staged images, and paste chips.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DraftStash {
    pub text: String,
    pub images: Vec<PathBuf>,
    pub pastes: Vec<PasteChunk>,
}

/// Whether `text` is large enough to collapse into a paste chip instead of dumping into the input.
pub fn is_long_paste(text: &str) -> bool {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    normalized.lines().count() > PASTE_CHIP_LINES || normalized.chars().count() > PASTE_CHIP_CHARS
}

/// Whether `ev` is the draft-stash toggle (`Ctrl+S`).
pub fn is_stash_key(ev: &KeyEvent) -> bool {
    ev.mods.ctrl && !ev.mods.cmd && !ev.mods.alt && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case("s") || t == "\u{13}")
}

/// Expand any held paste chips into the outgoing message body.
pub fn with_pastes(draft: &str, pastes: &[PasteChunk]) -> String {
    if pastes.is_empty() {
        return draft.to_owned();
    }
    let joined: String = pastes.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n\n");
    if draft.trim().is_empty() {
        joined
    } else {
        format!("{}\n\n{joined}", draft.trim_end())
    }
}

/// The send mode a key asks for, beyond plain Enter (which the field's `on_submit` handles).
/// `Cmd+Shift+Enter` steers only in a thread composer; the Coordinator's one-shot turn cannot be
/// steered, so Shift+Enter chords stay newlines there.
pub fn send_mode(ev: &KeyEvent, target: Target) -> Option<SendMode> {
    if !matches!(ev.key, Key::Enter) {
        return None;
    }
    if target == Target::Thread && ev.mods.cmd && ev.mods.shift && !ev.mods.alt && !ev.mods.ctrl {
        Some(SendMode::Steer)
    } else if ev.mods.shift {
        None
    } else if ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl {
        Some(SendMode::Interrupt)
    } else if ev.mods.alt && !ev.mods.cmd && !ev.mods.ctrl {
        Some(SendMode::Queue)
    } else {
        None
    }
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
    /// `Some(reason)` when this state refuses messages (paused).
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

/// The coordinator composer's send control while drafting a `/btw` side question.
/// Always shows `"Ask aside"` (never `"Queue"`, even while the Coordinator is busy), and disables
/// with `"Type a question after /btw"` when only bare `/btw` is typed.
pub fn coordinator_btw_send(has_question: bool, blocked: Option<String>) -> SendControl {
    let tooltip = if has_question {
        "Enter asks a read-only side question in parallel · not saved to conversation".to_owned()
    } else {
        "Type a question after /btw".to_owned()
    };
    finish("Ask aside", tooltip, SendMode::Steer, blocked)
}

/// A composer's send control while drafting a leading `/better` prompt-improvement command.
pub fn improve_send(blocked: Option<String>) -> SendControl {
    finish(
        "Improve",
        "Enter improves this prompt with read-only repo context · lands in composer before sending (⇧⌘P)".to_owned(),
        SendMode::Steer,
        blocked,
    )
}

/// A thread composer's send control. Mid-turn Enter queues behind the running turn so follow-ups
/// stay safe and reversible; Cmd+Shift+Enter steers the active turn immediately. `blocked` is why
/// the thread refuses messages.
pub fn thread_send(working: bool, blocked: Option<String>) -> SendControl {
    let (label, tooltip, mode) = if working {
        ("Queue", "Enter queues for after this turn · Cmd+Shift+Enter steers now · Cmd+Enter stops and sends".to_owned(), SendMode::Queue)
    } else {
        ("Send", "Enter sends to this thread · Shift+Enter adds a line".to_owned(), SendMode::Steer)
    };
    finish(label, tooltip, mode, blocked)
}

fn finish(label: &'static str, tooltip: String, mode: SendMode, blocked: Option<String>) -> SendControl {
    match blocked {
        Some(why) => SendControl { label, tooltip: why.clone(), mode, blocked: Some(why) },
        None => SendControl { label, tooltip, mode, blocked: None },
    }
}

/// Why a composer (the coordinator's or a thread's) refuses messages, if it does.
pub fn blocked(paused: bool) -> Option<String> {
    paused.then(|| "Paused: resume the project to send".to_owned())
}

/// Files pasted or dropped on a composer. Images are staged in the project's `attachments/`
/// folder and shown as tiles above the text; any other file is named by path in the text (the
/// hub copies it when the message is sent).
pub fn take_files(s: &mut crate::state::UiState, target: Target, files: &[std::path::PathBuf]) {
    let mut rest = Vec::new();
    for f in files {
        let staged = match (crate::images::is_image(f), s.project_dir()) {
            (true, Some(dir)) => crate::images::stage(&dir, f),
            _ => {
                rest.push(f.clone());
                continue;
            }
        };
        match staged {
            Ok(p) => {
                let list = s.draft_images_mut(target);
                if !list.contains(&p) {
                    list.push(p);
                }
            }
            Err(why) => s.toast(format!("{} was not attached: {why}", crate::images::name(f))),
        }
    }
    if !rest.is_empty() {
        let text = attachment_lines(&rest, &s.draft(target).text);
        s.draft_mut(target).paste(&text);
    }
}

/// A paste into a composer: files, an image, or text that is only image paths (as CleanShot
/// copies a screenshot's path) become attachments. False for a plain text paste, which the
/// field handles itself.
pub fn take_paste(s: &mut crate::state::UiState, target: Target, content: &rune::ClipboardContent) -> bool {
    if !content.files().is_empty() {
        take_files(s, target, content.files());
        return true;
    }
    if let Some(image) = content.image() {
        let Some(dir) = s.project_dir() else { return false };
        match crate::images::stage_png(&dir, image.png()) {
            Ok(p) => s.draft_images_mut(target).push(p),
            Err(why) => s.toast(why),
        }
        return true;
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    if let Some(paths) = crate::images::pasted_image_paths(content.text(), home.as_deref()) {
        take_files(s, target, &paths);
        return true;
    }
    let raw = content.text();
    if is_long_paste(raw) {
        s.push_paste(target, raw);
        return true;
    }
    false
}

/// Removable chips for large pasted text blocks above a composer, styled quietly like note chips.
pub fn paste_chips(s: &crate::state::UiState, k: &Kit, target: Target) -> Option<El> {
    let key = match target { Target::Coordinator => "conv-pastes", Target::Thread => "thread-pastes" };
    paste_chips_with_prefix(s, k, target, key, "paste-chip")
}

pub fn paste_chips_with_prefix(s: &crate::state::UiState, k: &Kit, target: Target, list_key: &str, prefix: &str) -> Option<El> {
    let pastes = s.draft_pastes(target);
    if pastes.is_empty() { return None; }
    let mut wrap = row().key(list_key.to_owned()).w_full().px(crate::theme::CARD_PAD).pt(6.0).gap(6.0).flex_wrap().role("list").label("Pasted text");
    for p in pastes {
        let id = p.id;
        let label = p.label();
        let tip = if p.preview.is_empty() { label.clone() } else { format!("{label}\n{}", p.preview) };
        let remove = theme::icon_button(k, &rune_kit::glyphs::CLOSE, "Remove pasted text").on_press(move |s: &mut crate::state::UiState| s.remove_paste(target, id)).build().key(format!("{prefix}:{id}:remove"));
        let chip = row().key(format!("{prefix}:{id}")).gap(4.0).pl(8.0).pr(2.0).py(2.0).center_y().radius(k.radius.md).fill(k.c.layer_02).border(1.0, k.c.border_weak).help(tip)
            .child(trunc::end(text(label.clone()).font(k.ty.text_xsmall).color(k.c.text_base), label).max_w(180.0)).child(remove);
        wrap = wrap.child(chip);
    }
    Some(wrap)
}

/// Quiet restore control in a composer's action row when a draft is stashed and the composer is empty.
pub fn stash_restore_button(s: &crate::state::UiState, k: &Kit, target: Target) -> Option<El> {
    if !s.has_stash(target) || !s.composer_is_empty(target) {
        return None;
    }
    let key = match target {
        Target::Coordinator => "conv-stash-restore",
        Target::Thread => "thread-stash-restore",
    };
    Some(
        Button::new("Restore draft")
            .variant(ButtonVariant::Ghost)
            .control_size(theme::rhythm(s.density()).composer_btn_size)
            .help("Restore your stashed draft (⌃S)")
            .on_press(move |s: &mut crate::state::UiState| {
                s.toggle_draft_stash(target);
            })
            .build(k)
            .press_scale(theme::motion::PRESS_SCALE)
            .key(key),
    )
}

/// Dropped or pasted paths as composer text: each on its own line. They start on a new line
/// unless `draft` is empty or already ends with one.
pub fn attachment_lines(paths: &[std::path::PathBuf], draft: &str) -> String {
    let mut s = if draft.is_empty() || draft.ends_with('\n') { String::new() } else { String::from("\n") };
    for p in paths {
        s.push_str(&p.display().to_string());
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn key(mods: Mods) -> KeyEvent {
        KeyEvent { key: Key::Enter, mods }
    }

    #[test]
    fn attachment_lines_start_a_new_line_only_when_the_draft_needs_one() {
        let paths = [std::path::PathBuf::from("/a/b.png")];
        assert_eq!(attachment_lines(&paths, ""), "/a/b.png\n");
        assert_eq!(attachment_lines(&paths, "hello\n"), "/a/b.png\n");
        assert_eq!(attachment_lines(&paths, "hello"), "\n/a/b.png\n");
    }

    #[test]
    fn the_modifier_picks_the_mode() {
        for target in [Target::Thread, Target::Coordinator] {
            assert_eq!(send_mode(&key(Mods::default()), target), None, "plain Enter is the field's submit");
            assert_eq!(send_mode(&key(Mods { cmd: true, ..Mods::default() }), target), Some(SendMode::Interrupt));
            assert_eq!(send_mode(&key(Mods { alt: true, ..Mods::default() }), target), Some(SendMode::Queue));
            assert_eq!(send_mode(&key(Mods { shift: true, ..Mods::default() }), target), None, "Shift+Enter is a new line");
            assert_eq!(send_mode(&key(Mods { cmd: true, alt: true, ..Mods::default() }), target), None, "unrelated modifier chords do not send");
            assert_eq!(send_mode(&key(Mods { ctrl: true, ..Mods::default() }), target), None, "Ctrl+Enter does not send");
            assert_eq!(send_mode(&KeyEvent { key: Key::Text("x".into()), mods: Mods { cmd: true, ..Mods::default() } }, target), None);
        }
        assert_eq!(send_mode(&key(Mods { cmd: true, shift: true, ..Mods::default() }), Target::Thread), Some(SendMode::Steer));
        assert_eq!(send_mode(&key(Mods { cmd: true, shift: true, ..Mods::default() }), Target::Coordinator), None, "Coordinator turns cannot be steered");
    }

    /// The turn a composer sends into.
    #[derive(Clone, Copy)]
    enum Turn {
        None,
        Steerable,
        OneShot,
    }

    /// What the hub does with a message sent in `mode` into `turn` (`SendMode::Steer` falls back
    /// to a queue where a turn cannot be steered).
    fn effect(mode: SendMode, turn: Turn) -> &'static str {
        match (mode, turn) {
            (_, Turn::None) | (SendMode::Now, _) => "Send",
            (SendMode::Queue, _) => "Queue",
            (SendMode::Steer, Turn::Steerable) => "Steer",
            (SendMode::Steer, Turn::OneShot) => "Queue",
            (SendMode::Interrupt, _) => "Interrupt",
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
                let c = coordinator_send(busy, blocked(paused));
                // The coordinator's one-shot turn is never steered.
                assert_eq!(c.label, effect(c.mode, if busy { Turn::OneShot } else { Turn::None }), "coordinator busy={busy}: {c:?}");
                assert_eq!(c.label, coordinator_send(busy, None).label, "the label does not change when refusing");
                check_words(&c, paused);
                seen.push(c.label);
            }
        }
        for working in [false, true] {
            for paused in [false, true] {
                let c = thread_send(working, blocked(paused));
                // While working, Enter queues by default; Cmd+Shift+Enter steers.
                assert_eq!(c.label, effect(c.mode, if working { Turn::Steerable } else { Turn::None }), "thread working={working}: {c:?}");
                assert_eq!(c.label, thread_send(working, None).label);
                check_words(&c, paused);
                seen.push(c.label);
            }
        }
        for l in ["Send", "Queue"] {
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
        assert_eq!(thread_send(false, None).tooltip, "Enter sends to this thread · Shift+Enter adds a line");
        assert_eq!(thread_send(true, None).tooltip, "Enter queues for after this turn · Cmd+Shift+Enter steers now · Cmd+Enter stops and sends");
        assert_eq!(thread_send(true, None).label, "Queue", "mid-turn Enter queues safely; Cmd+Shift+Enter steers");
        // Refusing states: the reason, the label kept.
        let p = thread_send(true, blocked(true));
        assert_eq!((p.label, p.tooltip.as_str()), ("Queue", "Paused: resume the project to send"));
        assert_eq!(coordinator_send(true, blocked(true)).label, "Queue");
        // /btw side question: always "Ask aside", bare /btw gives the hint tooltip, paused keeps reason.
        let bare = coordinator_btw_send(false, None);
        assert_eq!((bare.label, bare.tooltip.as_str()), ("Ask aside", "Type a question after /btw"));
        let ready = coordinator_btw_send(true, None);
        assert_eq!(ready.label, "Ask aside");
        assert!(ready.tooltip.contains("read-only side question"));
        let paused_btw = coordinator_btw_send(true, blocked(true));
        assert_eq!((paused_btw.label, paused_btw.tooltip.as_str()), ("Ask aside", "Paused: resume the project to send"));
    }

    #[test]
    fn long_paste_detection_and_expansion_preserve_verbatim_text() {
        assert!(!is_long_paste("short paste\nsecond line"));
        let sixteen_lines = (1..=16).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        assert!(is_long_paste(&sixteen_lines));
        assert!(is_long_paste(&"a".repeat(PASTE_CHIP_CHARS + 1)));

        let chunk = PasteChunk::new(1, &sixteen_lines);
        assert_eq!(chunk.lines, 16);
        assert_eq!(chunk.label(), "Pasted · 16 lines");
        assert_eq!(with_pastes("", std::slice::from_ref(&chunk)), sixteen_lines);
        assert_eq!(with_pastes("Please check this:", &[chunk]), format!("Please check this:\n\n{sixteen_lines}"));
    }

    #[test]
    fn ctrl_s_triggers_draft_stash() {
        assert!(is_stash_key(&KeyEvent { key: Key::Text("s".into()), mods: Mods { ctrl: true, ..Mods::default() } }));
        assert!(is_stash_key(&KeyEvent { key: Key::Text("\u{13}".into()), mods: Mods { ctrl: true, ..Mods::default() } }));
        assert!(!is_stash_key(&KeyEvent { key: Key::Text("s".into()), mods: Mods { cmd: true, ..Mods::default() } }));
        assert!(!is_stash_key(&KeyEvent { key: Key::Text("s".into()), mods: Mods::default() }));
    }
}
