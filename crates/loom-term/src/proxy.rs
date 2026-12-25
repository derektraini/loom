//! The `EventListener` the IO thread talks to.
//!
//! Wake-ups are coalesced: the callback fires once, then not again until the UI calls
//! [`Proxy::take_wake`] (it does so when it samples the session). A noisy `cargo build` thus
//! costs at most one UI wake per frame.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoopSender, Msg};
use alacritty_terminal::vte::ansi::Rgb;

pub type WakeFn = dyn Fn() + Send + Sync;

/// The colours the shell's programs see when they ask (OSC 4, 10, 11 and 12): the app's palette
/// as plain 8-bit sRGB, so a TUI can tell a dark theme from a light one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    pub cursor: [u8; 3],
    pub ansi: [[u8; 3]; 16],
}

impl Palette {
    /// The colour for an `alacritty_terminal` colour index: 0-15 the ANSI slots, 16-255 the xterm
    /// cube and grey ramp, 256/257/258 foreground, background and cursor (the bright and dim
    /// foregrounds read as the foreground, the dim ANSI colours as their normal slot).
    fn color(&self, index: usize) -> Option<[u8; 3]> {
        match index {
            0..=15 => Some(self.ansi[index]),
            16..=255 => Some(xterm_rgb(index as u8)),
            256 | 267 | 268 => Some(self.fg),
            257 => Some(self.bg),
            258 => Some(self.cursor),
            259..=266 => Some(self.ansi[index - 259]),
            _ => None,
        }
    }
}

/// The fixed xterm colour for a 256-colour index from 16 up: the 6x6x6 cube, then the grey ramp.
pub fn xterm_rgb(i: u8) -> [u8; 3] {
    if i >= 232 {
        let v = 8 + 10 * (i - 232);
        return [v, v, v];
    }
    let n = i.saturating_sub(16);
    let level = |x: u8| if x == 0 { 0 } else { 55 + 40 * x };
    [level(n / 36), level((n / 6) % 6), level(n % 6)]
}

#[derive(Clone)]
pub struct Proxy {
    inner: Arc<Inner>,
}

struct Inner {
    wake: Box<WakeFn>,
    pending: AtomicBool,
    exited: AtomicBool,
    code: Mutex<Option<i32>>,
    clipboard: Mutex<Option<String>>,
    size: Mutex<Option<WindowSize>>,
    palette: Mutex<Option<Palette>>,
    /// Set right after the event loop exists: terminal replies (DA, DSR, …) go back to the PTY.
    loop_tx: OnceLock<EventLoopSender>,
}

impl Proxy {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            inner: Arc::new(Inner {
                wake: Box::new(wake),
                pending: AtomicBool::new(false),
                exited: AtomicBool::new(false),
                code: Mutex::new(None),
                clipboard: Mutex::new(None),
                size: Mutex::new(None),
                palette: Mutex::new(None),
                loop_tx: OnceLock::new(),
            }),
        }
    }

    pub(crate) fn attach(&self, tx: EventLoopSender, size: WindowSize) {
        let _ = self.inner.loop_tx.set(tx);
        *self.inner.size.lock().unwrap_or_else(|e| e.into_inner()) = Some(size);
    }

    pub(crate) fn set_size(&self, size: WindowSize) {
        *self.inner.size.lock().unwrap_or_else(|e| e.into_inner()) = Some(size);
    }

    /// Fire the callback unless a wake is already pending.
    fn wake(&self) {
        if !self.inner.pending.swap(true, Ordering::AcqRel) {
            (self.inner.wake)();
        }
    }

    /// Clear the pending flag; returns whether a wake was pending. The next output wakes again.
    pub fn take_wake(&self) -> bool {
        self.inner.pending.swap(false, Ordering::AcqRel)
    }

    pub fn exited(&self) -> bool {
        self.inner.exited.load(Ordering::Acquire)
    }

    /// The shell's exit code, when it exited normally (`None` if killed by a signal).
    pub fn exit_code(&self) -> Option<i32> {
        *self.inner.code.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The last OSC 52 copy request, taken once.
    pub fn take_clipboard(&self) -> Option<String> {
        self.inner.clipboard.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Set the colours answered to OSC 4/10/11/12 queries (until it is set, they get no answer).
    pub fn set_palette(&self, palette: Palette) {
        *self.inner.palette.lock().unwrap_or_else(|e| e.into_inner()) = Some(palette);
    }

    /// The reply to a colour query, once a palette is known.
    fn color_answer(&self, index: usize, format: &dyn Fn(Rgb) -> String) -> Option<String> {
        let [r, g, b] = self.inner.palette.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.color(index)?;
        Some(format(Rgb { r, g, b }))
    }

    fn reply(&self, text: String) {
        if let Some(tx) = self.inner.loop_tx.get() {
            let _ = tx.send(Msg::Input(text.into_bytes().into()));
        }
    }
}

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        match event {
            Event::Wakeup => self.wake(),
            Event::PtyWrite(text) => self.reply(text),
            Event::TextAreaSizeRequest(format) => {
                if let Some(size) = *self.inner.size.lock().unwrap_or_else(|e| e.into_inner()) {
                    self.reply(format(size));
                }
            }
            Event::ClipboardStore(_, text) => {
                *self.inner.clipboard.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
                self.wake();
            }
            Event::ChildExit(code) => *self.inner.code.lock().unwrap_or_else(|e| e.into_inner()) = Some(code),
            Event::Exit => {
                self.inner.exited.store(true, Ordering::Release);
                self.wake();
            }
            Event::ColorRequest(index, format) => {
                if let Some(text) = self.color_answer(index, &*format) {
                    self.reply(text);
                }
            }
            // ClipboardLoad (OSC 52 paste) stays off. Title and bell are not shown.
            Event::Title(_)
            | Event::ResetTitle
            | Event::Bell
            | Event::ClipboardLoad(..)
            | Event::MouseCursorDirty
            | Event::CursorBlinkingChange => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn wakeups_coalesce_until_taken() {
        let n = Arc::new(AtomicUsize::new(0));
        let m = n.clone();
        let p = Proxy::new(move || {
            m.fetch_add(1, Ordering::SeqCst);
        });
        for _ in 0..100 {
            p.send_event(Event::Wakeup);
        }
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert!(p.take_wake());
        assert!(!p.take_wake());
        p.send_event(Event::Wakeup);
        assert_eq!(n.load(Ordering::SeqCst), 2);
    }

    /// Collects what the screen model asks of its host.
    #[derive(Clone, Default)]
    struct Recorder(Arc<Mutex<Vec<Event>>>);

    impl EventListener for Recorder {
        fn send_event(&self, event: Event) {
            self.0.lock().unwrap().push(event);
        }
    }

    #[test]
    fn colour_queries_are_answered_from_the_palette() {
        use alacritty_terminal::grid::Dimensions;
        use alacritty_terminal::term::{Config, Term};
        use alacritty_terminal::vte::ansi::Processor;
        struct Size;
        impl Dimensions for Size {
            fn total_lines(&self) -> usize {
                4
            }
            fn screen_lines(&self) -> usize {
                4
            }
            fn columns(&self) -> usize {
                20
            }
        }
        let rec = Recorder::default();
        let mut term = Term::new(Config::default(), &Size, rec.clone());
        // OSC 10 (foreground), 11 (background), 4;1 (red) and 4;196 (a cube colour), BEL-terminated.
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, b"\x1b]10;?\x07\x1b]11;?\x07\x1b]4;1;?\x07\x1b]4;196;?\x07");
        let proxy = Proxy::new(|| {});
        type Format = Arc<dyn Fn(Rgb) -> String + Send + Sync>;
        let asks: Vec<(usize, Format)> = rec
            .0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| {
                if let Event::ColorRequest(i, f) = e {
                    Some((*i, f.clone()))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(asks.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [256, 257, 1, 196]);
        // No palette yet: no answer, so a program waits for its own timeout rather than a guess.
        assert!(asks.iter().all(|(i, f)| proxy.color_answer(*i, &**f).is_none()));
        let mut ansi = [[0u8; 3]; 16];
        ansi[1] = [0xff, 0x8e, 0x92];
        proxy.set_palette(Palette { fg: [0xef, 0xf0, 0xf2], bg: [0x18, 0x1a, 0x1c], cursor: [0x5a, 0x5f, 0xe0], ansi });
        let said: Vec<String> = asks.iter().filter_map(|(i, f)| proxy.color_answer(*i, &**f)).collect();
        assert_eq!(
            said,
            [
                "\x1b]10;rgb:efef/f0f0/f2f2\x07",
                "\x1b]11;rgb:1818/1a1a/1c1c\x07",
                "\x1b]4;1;rgb:ffff/8e8e/9292\x07",
                "\x1b]4;196;rgb:ffff/0000/0000\x07",
            ]
        );
    }

    #[test]
    fn the_xterm_cube_and_grey_ramp_match_the_standard() {
        assert_eq!(xterm_rgb(16), [0, 0, 0]);
        assert_eq!(xterm_rgb(21), [0, 0, 255]);
        assert_eq!(xterm_rgb(196), [255, 0, 0]);
        assert_eq!(xterm_rgb(231), [255, 255, 255]);
        assert_eq!(xterm_rgb(232), [8, 8, 8]);
        assert_eq!(xterm_rgb(255), [238, 238, 238]);
    }

    #[test]
    fn the_exit_is_recorded() {
        let p = Proxy::new(|| {});
        p.send_event(Event::ChildExit(3));
        p.send_event(Event::Exit);
        assert!(p.exited());
        assert_eq!(p.exit_code(), Some(3));
    }
}
