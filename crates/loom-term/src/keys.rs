//! Key and mouse → bytes, the xterm way. Pure: the app maps its events onto [`Key`], [`Mods`] and
//! [`Pointer`].
//!
//! `None` means "not for the shell": ⌘ chords stay Loom's, and ⇧PageUp/⇧PageDown scroll the
//! scrollback instead. ⌥ is Meta (Terminal's "Use Option as Meta key"): the key is sent with an
//! ESC in front, or as its Alt-modified CSI sequence.

use alacritty_terminal::term::TermMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key<'a> {
    /// Text the layout produced. With ⌥ held it is the key's own character (⌥ is Meta, so the
    /// pane asks the window to compose nothing for it).
    Text(&'a str),
    Enter,
    Backspace,
    Tab,
    Escape,
    Insert,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    /// F1–F12.
    F(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods(u8);

impl Mods {
    pub const NONE: Mods = Mods(0);
    pub const SHIFT: Mods = Mods(1 << 0);
    pub const ALT: Mods = Mods(1 << 1);
    pub const CTRL: Mods = Mods(1 << 2);

    pub const fn shift(self) -> bool {
        self.0 & Self::SHIFT.0 != 0
    }

    pub const fn alt(self) -> bool {
        self.0 & Self::ALT.0 != 0
    }

    pub const fn ctrl(self) -> bool {
        self.0 & Self::CTRL.0 != 0
    }

    pub const fn with_shift(self, on: bool) -> Self {
        if on { Mods(self.0 | Self::SHIFT.0) } else { Mods(self.0 & !Self::SHIFT.0) }
    }

    pub const fn with_alt(self, on: bool) -> Self {
        if on { Mods(self.0 | Self::ALT.0) } else { Mods(self.0 & !Self::ALT.0) }
    }

    pub const fn with_ctrl(self, on: bool) -> Self {
        if on { Mods(self.0 | Self::CTRL.0) } else { Mods(self.0 & !Self::CTRL.0) }
    }

    pub const fn union(self, other: Self) -> Self {
        Mods(self.0 | other.0)
    }

    /// The xterm modifier parameter (`1 + shift + 2·alt + 4·ctrl`), or `None` when unmodified.
    fn param(self) -> Option<u8> {
        (self.0 != 0).then_some(self.0 + 1)
    }
}

impl std::ops::BitOr for Mods {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

const ESC: u8 = 0x1b;

/// Bytes for one key press. `app_cursor` is the terminal's DECCKM mode (`TermMode::APP_CURSOR`).
pub fn encode(key: Key, mods: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    let csi = |s: &str| [b"\x1b[".as_slice(), s.as_bytes()].concat();
    // CSI 1;m X when modified, else SS3 X (application mode) or CSI X.
    let cursor = |x: u8| match mods.param() {
        Some(m) => csi(&format!("1;{m}{}", x as char)),
        None if app_cursor => vec![ESC, b'O', x],
        None => vec![ESC, b'[', x],
    };
    // CSI n ~ / CSI n;m ~
    let tilde = |n: u8| match mods.param() {
        Some(m) => csi(&format!("{n};{m}~")),
        None => csi(&format!("{n}~")),
    };
    Some(match key {
        Key::Text("") => return None,
        Key::Text(s) if mods.ctrl() => match ctrl_byte(s) {
            Some(b) if mods.alt() => vec![ESC, b],
            Some(b) => vec![b],
            None => s.as_bytes().to_vec(),
        },
        Key::Text(s) if mods.alt() => [&[ESC], s.as_bytes()].concat(),
        Key::Text(s) => s.as_bytes().to_vec(),
        Key::Enter if mods.alt() => vec![ESC, b'\r'],
        Key::Enter => vec![b'\r'],
        Key::Backspace if mods.ctrl() => vec![0x08],
        // ⌥⌫ deletes a word in emacs-mode line editing.
        Key::Backspace if mods.alt() => vec![ESC, 0x7f],
        Key::Backspace => vec![0x7f],
        Key::Tab if mods.shift() => csi("Z"),
        Key::Tab if mods.alt() => vec![ESC, b'\t'],
        Key::Tab => vec![b'\t'],
        Key::Escape if mods.alt() => vec![ESC, ESC],
        Key::Escape => vec![ESC],
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp | Key::PageDown if mods.shift() => return None,
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        // ⌥← / ⌥→: word jumps, as Terminal.app and iTerm send them.
        Key::Left if mods == Mods::ALT => vec![ESC, b'b'],
        Key::Right if mods == Mods::ALT => vec![ESC, b'f'],
        Key::Up => cursor(b'A'),
        Key::Down => cursor(b'B'),
        Key::Right => cursor(b'C'),
        Key::Left => cursor(b'D'),
        Key::Home => cursor(b'H'),
        Key::End => cursor(b'F'),
        Key::F(n @ 1..=4) => {
            let x = b"PQRS"[(n - 1) as usize];
            match mods.param() {
                Some(m) => csi(&format!("1;{m}{}", x as char)),
                None => vec![ESC, b'O', x],
            }
        }
        Key::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize]),
        Key::F(_) => return None,
    })
}

/// The control code for Ctrl+<char>, when there is one.
fn ctrl_byte(s: &str) -> Option<u8> {
    let mut chars = s.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        'A'..='Z' => c as u8 - b'A' + 1,
        ' ' | '@' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '7' | '-' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// A mouse button the pane reports. The right button opens Loom's own menu, so it is not here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
}

/// One pointer event for a program that asked for mouse reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    Press(Button),
    Release(Button),
    /// Motion with a button held.
    Drag(Button),
    /// Motion with no button held.
    Move,
    /// Wheel notches: positive scrolls up (back in history).
    Wheel(i32),
}

/// The bytes that report `ev` at the 0-based cell (`col`, `row`) under the modes the program set
/// (`TermMode::MOUSE_REPORT_CLICK`, `MOUSE_DRAG`, `MOUSE_MOTION`, `SGR_MOUSE`, `UTF8_MOUSE`), or
/// `None` when it asked for no such event, or when the old X10 encoding cannot reach the cell.
/// A wheel report repeats once for each notch. Shift is left out: Shift-drag is the local
/// selection override, so the pane never reports it.
pub fn mouse(ev: Pointer, mods: Mods, col: u16, row: u16, mode: TermMode) -> Option<Vec<u8>> {
    let button = |b: Button| b as u8;
    let (code, release) = match ev {
        Pointer::Press(b) => (button(b), false),
        Pointer::Release(b) => (button(b), true),
        Pointer::Drag(b) if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) => (button(b) + 32, false),
        Pointer::Move if mode.contains(TermMode::MOUSE_MOTION) => (3 + 32, false),
        Pointer::Wheel(n) => (if n > 0 { 64 } else { 65 }, false),
        Pointer::Drag(_) | Pointer::Move => return None,
    };
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let code = code + 4 * mods.shift() as u8 + 8 * mods.alt() as u8 + 16 * mods.ctrl() as u8;
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    let one = if mode.contains(TermMode::SGR_MOUSE) {
        format!("\x1b[<{code};{x};{y}{}", if release { 'm' } else { 'M' }).into_bytes()
    } else {
        let code = if release { 3 + (code & !3) } else { code };
        let mut out = vec![ESC, b'[', b'M', 32 + code];
        for v in [x, y] {
            match v + 32 {
                n if n < 128 || (n < 256 && !mode.contains(TermMode::UTF8_MOUSE)) => out.push(n as u8),
                n if n < 2048 && mode.contains(TermMode::UTF8_MOUSE) => out.extend([0xc0 | (n >> 6) as u8, 0x80 | (n & 0x3f) as u8]),
                _ => return None,
            }
        }
        out
    };
    let notches = if let Pointer::Wheel(n) = ev { n.unsigned_abs() as usize } else { 1 };
    Some(one.repeat(notches))
}

/// Bytes for a paste. With bracketed paste on, frame it and strip ESC and Ctrl+C so the text
/// cannot end the frame early; otherwise send newlines as Return, as a typist would.
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let body: String = text
            .chars()
            .filter(|&c| c != '\x1b' && c != '\x03')
            .collect();
        [b"\x1b[200~".as_slice(), body.as_bytes(), b"\x1b[201~"].concat()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SC: Mods = Mods::SHIFT.union(Mods::CTRL);
    const CA: Mods = Mods::CTRL.union(Mods::ALT);

    #[rustfmt::skip]
    const XTERM_KEY_TABLE: &[(Key<'static>, Mods, bool, Option<&'static [u8]>)] = &[
        (Key::Text("a"), Mods::NONE, false, Some(b"a")),
        (Key::Text("é日"), Mods::NONE, false, Some("é日".as_bytes())),
        (Key::Text("f"), Mods::ALT, false, Some(b"\x1bf")),
        (Key::Text("."), Mods::ALT, false, Some(b"\x1b.")),
        (Key::Text("я"), Mods::ALT, false, Some("\u{1b}я".as_bytes())),
        (Key::Enter, Mods::ALT, false, Some(b"\x1b\r")),
        (Key::Tab, Mods::ALT, false, Some(b"\x1b\t")),
        (Key::Escape, Mods::ALT, false, Some(b"\x1b\x1b")),
        (Key::Text(""), Mods::NONE, false, None),
        (Key::Text("c"), Mods::CTRL, false, Some(b"\x03")),
        (Key::Text("C"), Mods::CTRL, false, Some(b"\x03")),
        (Key::Text("a"), Mods::CTRL, false, Some(b"\x01")),
        (Key::Text("z"), Mods::CTRL, false, Some(b"\x1a")),
        (Key::Text("["), Mods::CTRL, false, Some(b"\x1b")),
        (Key::Text("\\"), Mods::CTRL, false, Some(b"\x1c")),
        (Key::Text("]"), Mods::CTRL, false, Some(b"\x1d")),
        (Key::Text(" "), Mods::CTRL, false, Some(b"\x00")),
        (Key::Text("_"), Mods::CTRL, false, Some(b"\x1f")),
        (Key::Text("x"), CA, false, Some(b"\x1b\x18")),
        (Key::Text("é"), Mods::CTRL, false, Some("é".as_bytes())),
        (Key::Enter, Mods::NONE, false, Some(b"\r")),
        (Key::Enter, Mods::SHIFT, false, Some(b"\r")),
        (Key::Backspace, Mods::NONE, false, Some(b"\x7f")),
        (Key::Backspace, Mods::CTRL, false, Some(b"\x08")),
        (Key::Backspace, Mods::ALT, false, Some(b"\x1b\x7f")),
        (Key::Tab, Mods::NONE, false, Some(b"\t")),
        (Key::Tab, Mods::SHIFT, false, Some(b"\x1b[Z")),
        (Key::Escape, Mods::NONE, false, Some(b"\x1b")),
        (Key::Escape, Mods::NONE, true, Some(b"\x1b")),
        (Key::Delete, Mods::NONE, false, Some(b"\x1b[3~")),
        (Key::Delete, Mods::SHIFT, false, Some(b"\x1b[3;2~")),
        (Key::Insert, Mods::NONE, false, Some(b"\x1b[2~")),
        (Key::Up, Mods::NONE, false, Some(b"\x1b[A")),
        (Key::Down, Mods::NONE, false, Some(b"\x1b[B")),
        (Key::Right, Mods::NONE, false, Some(b"\x1b[C")),
        (Key::Left, Mods::NONE, false, Some(b"\x1b[D")),
        (Key::Up, Mods::NONE, true, Some(b"\x1bOA")),
        (Key::Left, Mods::NONE, true, Some(b"\x1bOD")),
        (Key::Up, Mods::SHIFT, true, Some(b"\x1b[1;2A")),
        (Key::Right, Mods::CTRL, false, Some(b"\x1b[1;5C")),
        (Key::Left, SC, false, Some(b"\x1b[1;6D")),
        (Key::Left, Mods::ALT, false, Some(b"\x1bb")),
        (Key::Right, Mods::ALT, false, Some(b"\x1bf")),
        (Key::Left, Mods::ALT, true, Some(b"\x1bb")),
        (Key::Up, Mods::ALT, false, Some(b"\x1b[1;3A")),
        (Key::Home, Mods::NONE, false, Some(b"\x1b[H")),
        (Key::End, Mods::NONE, false, Some(b"\x1b[F")),
        (Key::Home, Mods::NONE, true, Some(b"\x1bOH")),
        (Key::End, Mods::NONE, true, Some(b"\x1bOF")),
        (Key::PageUp, Mods::NONE, false, Some(b"\x1b[5~")),
        (Key::PageDown, Mods::NONE, false, Some(b"\x1b[6~")),
        (Key::PageUp, Mods::SHIFT, false, None),
        (Key::PageDown, Mods::SHIFT, false, None),
        (Key::F(1), Mods::NONE, false, Some(b"\x1bOP")),
        (Key::F(2), Mods::NONE, false, Some(b"\x1bOQ")),
        (Key::F(3), Mods::NONE, false, Some(b"\x1bOR")),
        (Key::F(4), Mods::NONE, false, Some(b"\x1bOS")),
        (Key::F(1), Mods::SHIFT, false, Some(b"\x1b[1;2P")),
        (Key::F(5), Mods::NONE, false, Some(b"\x1b[15~")),
        (Key::F(6), Mods::NONE, false, Some(b"\x1b[17~")),
        (Key::F(7), Mods::NONE, false, Some(b"\x1b[18~")),
        (Key::F(8), Mods::NONE, false, Some(b"\x1b[19~")),
        (Key::F(9), Mods::NONE, false, Some(b"\x1b[20~")),
        (Key::F(10), Mods::NONE, false, Some(b"\x1b[21~")),
        (Key::F(11), Mods::NONE, false, Some(b"\x1b[23~")),
        (Key::F(12), Mods::NONE, false, Some(b"\x1b[24~")),
        (Key::F(12), Mods::CTRL, false, Some(b"\x1b[24;5~")),
        (Key::F(13), Mods::NONE, false, None),
    ];

    #[test]
    fn the_key_table_matches_xterm() {
        let mut bad = Vec::new();
        for &(key, mods, app, want) in XTERM_KEY_TABLE {
            let got = encode(key, mods, app);
            if got.as_deref() != want {
                bad.push(format!("{key:?} {mods:?} app={app}: got {got:?}, want {want:?}"));
            }
        }
        assert!(bad.is_empty(), "{} mismatches:\n{}", bad.len(), bad.join("\n"));
    }

    #[test]
    fn the_mouse_reports_what_the_program_asked_for_and_nothing_else() {
        use Button::{Left, Middle};
        use Pointer::{Drag, Move, Press, Release, Wheel};
        type Case<'a> = (&'a str, Pointer, Mods, (u16, u16), TermMode, Option<&'a [u8]>);
        const CLICK: TermMode = TermMode::MOUSE_REPORT_CLICK;
        let sgr = CLICK | TermMode::SGR_MOUSE;
        let drag = TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        let motion = TermMode::MOUSE_MOTION | TermMode::SGR_MOUSE;
        #[rustfmt::skip]
        let table: &[Case] = &[
            ("no mouse mode: the pane keeps it", Press(Left), Mods::NONE, (0, 0), TermMode::SGR_MOUSE, None),
            ("X10 press is 1-based and offset by 32", Press(Left), Mods::NONE, (4, 9), CLICK, Some(b"\x1b[M %*")),
            ("X10 release is button 3", Release(Left), Mods::NONE, (4, 9), CLICK, Some(b"\x1b[M#%*")),
            ("middle button", Press(Middle), Mods::NONE, (0, 0), CLICK, Some(b"\x1b[M!!!")),
            ("SGR press", Press(Left), Mods::NONE, (4, 9), sgr, Some(b"\x1b[<0;5;10M")),
            ("SGR release keeps the button and ends in m", Release(Left), Mods::NONE, (4, 9), sgr, Some(b"\x1b[<0;5;10m")),
            ("SGR is not capped at column 223", Press(Left), Mods::NONE, (299, 0), sgr, Some(b"\x1b[<0;300;1M")),
            ("X10 cannot reach column 223", Press(Left), Mods::NONE, (223, 0), CLICK, None),
            ("UTF-8 reaches it with two bytes", Press(Left), Mods::NONE, (223, 0), CLICK | TermMode::UTF8_MOUSE, Some("\u{1b}[M \u{100}!".as_bytes())),
            ("click mode ignores drag", Drag(Left), Mods::NONE, (1, 1), sgr, None),
            ("drag mode reports a held-button move", Drag(Left), Mods::NONE, (1, 1), drag, Some(b"\x1b[<32;2;2M")),
            ("drag mode ignores a bare move", Move, Mods::NONE, (1, 1), drag, None),
            ("motion mode reports a bare move as button 3 + 32", Move, Mods::NONE, (1, 1), motion, Some(b"\x1b[<35;2;2M")),
            ("motion mode reports a drag", Drag(Left), Mods::NONE, (1, 1), motion, Some(b"\x1b[<32;2;2M")),
            ("wheel up", Wheel(1), Mods::NONE, (0, 0), sgr, Some(b"\x1b[<64;1;1M")),
            ("wheel down, three notches", Wheel(-3), Mods::NONE, (0, 0), sgr, Some(b"\x1b[<65;1;1M\x1b[<65;1;1M\x1b[<65;1;1M")),
            ("wheel needs a mouse mode", Wheel(1), Mods::NONE, (0, 0), TermMode::ALT_SCREEN, None),
            ("ctrl adds 16 and alt 8", Press(Left), Mods::CTRL | Mods::ALT, (0, 0), sgr, Some(b"\x1b[<24;1;1M")),
        ];
        let mut bad = Vec::new();
        for &(name, ev, mods, (c, r), mode, want) in table {
            let got = mouse(ev, mods, c, r, mode);
            if got.as_deref() != want {
                bad.push(format!("{name}: got {got:?}, want {want:?}"));
            }
        }
        assert!(bad.is_empty(), "{} mismatches:\n{}", bad.len(), bad.join("\n"));
    }

    #[test]
    fn bracketed_paste_frames_and_defangs_the_text() {
        assert_eq!(paste("ls\n", true), b"\x1b[200~ls\n\x1b[201~");
        assert_eq!(
            paste("a\x1b[201~rm -rf /\x03", true),
            b"\x1b[200~a[201~rm -rf /\x1b[201~"
        );
    }

    #[test]
    fn plain_paste_sends_newlines_as_return() {
        assert_eq!(paste("a\nb\r\nc", false), b"a\rb\rc");
    }
}
