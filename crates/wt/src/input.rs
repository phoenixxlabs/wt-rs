//! Translating keys and mouse events into the byte sequences applications expect.

use wt_term::{MouseEncoding, MouseMode};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Mods {
    /// xterm modifier parameter (1 + bitmask), or 1 when none.
    pub fn param(self) -> u32 {
        1 + self.shift as u32 + 2 * self.alt as u32 + 4 * self.ctrl as u32
    }
    pub fn any(self) -> bool {
        self.shift || self.ctrl || self.alt
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Special {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    F(u8),
    Backspace,
    Tab,
}

/// Encode a non-text key. Returns None for keys we don't translate.
pub fn encode_special(key: Special, m: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    let p = m.param();
    let csi_letter = |letter: char| -> Vec<u8> {
        if m.any() {
            format!("\x1b[1;{p}{letter}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{letter}").into_bytes()
        } else {
            format!("\x1b[{letter}").into_bytes()
        }
    };
    let tilde = |n: u32| -> Vec<u8> {
        if m.any() {
            format!("\x1b[{n};{p}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    Some(match key {
        Special::Up => csi_letter('A'),
        Special::Down => csi_letter('B'),
        Special::Right => csi_letter('C'),
        Special::Left => csi_letter('D'),
        Special::Home => csi_letter('H'),
        Special::End => csi_letter('F'),
        Special::Insert => tilde(2),
        Special::Delete => tilde(3),
        Special::PageUp => tilde(5),
        Special::PageDown => tilde(6),
        Special::F(n) => match n {
            1..=4 => {
                let l = ['P', 'Q', 'R', 'S'][(n - 1) as usize];
                if m.any() {
                    format!("\x1b[1;{p}{l}").into_bytes()
                } else {
                    format!("\x1bO{l}").into_bytes()
                }
            }
            5 => tilde(15),
            6 => tilde(17),
            7 => tilde(18),
            8 => tilde(19),
            9 => tilde(20),
            10 => tilde(21),
            11 => tilde(23),
            12 => tilde(24),
            13 => tilde(25),
            14 => tilde(26),
            15 => tilde(28),
            16 => tilde(29),
            17 => tilde(31),
            18 => tilde(32),
            19 => tilde(33),
            20 => tilde(34),
            _ => return None,
        },
        Special::Backspace => {
            // DEL is what modern shells expect; Ctrl+Backspace is ^H.
            let base: &[u8] = if m.ctrl { &[0x08] } else { &[0x7f] };
            let mut v = Vec::new();
            if m.alt {
                v.push(0x1b);
            }
            v.extend_from_slice(base);
            v
        }
        Special::Tab => {
            if m.shift {
                b"\x1b[Z".to_vec()
            } else if m.alt {
                b"\x1b\t".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
    })
}

/// Mouse buttons as seen by terminal applications.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    /// Motion with no button held.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Press,
    Release,
    Motion,
}

/// Encode a mouse event for the application, honouring the negotiated mode/encoding.
/// `col`/`row` are 0-based cells.
pub fn encode_mouse(
    mode: MouseMode,
    enc: MouseEncoding,
    button: MouseButton,
    kind: MouseKind,
    m: Mods,
    col: usize,
    row: usize,
) -> Option<Vec<u8>> {
    if mode == MouseMode::None {
        return None;
    }
    match kind {
        MouseKind::Motion => {
            if mode == MouseMode::Click {
                return None;
            }
            if mode == MouseMode::Drag && button == MouseButton::None {
                return None;
            }
        }
        MouseKind::Release => {
            if matches!(button, MouseButton::WheelUp | MouseButton::WheelDown) {
                return None;
            }
        }
        MouseKind::Press => {}
    }
    let mut cb: u32 = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
        MouseButton::None => 3,
    };
    if m.shift {
        cb |= 4;
    }
    if m.alt {
        cb |= 8;
    }
    if m.ctrl {
        cb |= 16;
    }
    if kind == MouseKind::Motion {
        cb |= 32;
    }
    let (c, r) = (col + 1, row + 1);
    match enc {
        MouseEncoding::Sgr => {
            let fin = if kind == MouseKind::Release { 'm' } else { 'M' };
            Some(format!("\x1b[<{cb};{c};{r}{fin}").into_bytes())
        }
        MouseEncoding::X10 | MouseEncoding::Utf8 => {
            let cb = if kind == MouseKind::Release { (cb & !0b11) | 3 } else { cb };
            let mut out = b"\x1b[M".to_vec();
            let push = |out: &mut Vec<u8>, v: u32| {
                let v = v + 32;
                if enc == MouseEncoding::Utf8 {
                    if let Some(ch) = char::from_u32(v) {
                        let mut b = [0u8; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut b).as_bytes());
                    }
                } else {
                    out.push(v.min(255) as u8);
                }
            };
            if enc == MouseEncoding::X10 && (c > 222 || r > 222) {
                return None; // not representable
            }
            push(&mut out, cb);
            push(&mut out, c as u32);
            push(&mut out, r as u32);
            Some(out)
        }
    }
}

/// Wrap pasted text, normalising newlines the way terminals expect.
pub fn prepare_paste(text: &str, bracketed: bool, strip_trailing_ws: bool) -> Vec<u8> {
    let mut t = text.replace("\r\n", "\r").replace('\n', "\r");
    if strip_trailing_ws {
        // Trailing whitespace on each line is almost never intentional in a paste.
        t = t.split('\r').map(|l| l.trim_end_matches([' ', '\t'])).collect::<Vec<_>>().join("\r");
    }
    // Never let pasted text smuggle in the bracketed-paste terminator.
    let t = t.replace("\x1b[201~", "").replace("\x1b[200~", "");
    if bracketed {
        let mut v = b"\x1b[200~".to_vec();
        v.extend_from_slice(t.as_bytes());
        v.extend_from_slice(b"\x1b[201~");
        v
    } else {
        // Control characters other than tab/CR could be interpreted by the shell; drop them.
        t.chars().filter(|c| !c.is_control() || *c == '\r' || *c == '\t').collect::<String>().into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_and_modifiers() {
        let none = Mods::default();
        assert_eq!(encode_special(Special::Up, none, false).unwrap(), b"\x1b[A");
        assert_eq!(encode_special(Special::Up, none, true).unwrap(), b"\x1bOA");
        let ctrl = Mods { ctrl: true, ..none };
        assert_eq!(encode_special(Special::Right, ctrl, true).unwrap(), b"\x1b[1;5C");
        let cs = Mods { ctrl: true, shift: true, alt: false };
        assert_eq!(encode_special(Special::Left, cs, false).unwrap(), b"\x1b[1;6D");
    }

    #[test]
    fn function_and_nav_keys() {
        let m = Mods::default();
        assert_eq!(encode_special(Special::F(1), m, false).unwrap(), b"\x1bOP");
        assert_eq!(encode_special(Special::F(5), m, false).unwrap(), b"\x1b[15~");
        assert_eq!(encode_special(Special::Delete, m, false).unwrap(), b"\x1b[3~");
        assert_eq!(encode_special(Special::PageDown, Mods { shift: true, ..m }, false).unwrap(), b"\x1b[6;2~");
        assert_eq!(encode_special(Special::Backspace, m, false).unwrap(), vec![0x7f]);
        assert_eq!(encode_special(Special::Backspace, Mods { ctrl: true, ..m }, false).unwrap(), vec![0x08]);
        assert_eq!(encode_special(Special::Tab, Mods { shift: true, ..m }, false).unwrap(), b"\x1b[Z");
    }

    #[test]
    fn sgr_mouse() {
        let m = Mods::default();
        let e = encode_mouse(MouseMode::Click, MouseEncoding::Sgr, MouseButton::Left, MouseKind::Press, m, 9, 4).unwrap();
        assert_eq!(e, b"\x1b[<0;10;5M");
        let e = encode_mouse(MouseMode::Click, MouseEncoding::Sgr, MouseButton::Left, MouseKind::Release, m, 9, 4).unwrap();
        assert_eq!(e, b"\x1b[<0;10;5m");
        let e = encode_mouse(MouseMode::Click, MouseEncoding::Sgr, MouseButton::WheelUp, MouseKind::Press, m, 0, 0).unwrap();
        assert_eq!(e, b"\x1b[<64;1;1M");
    }

    #[test]
    fn mouse_mode_filters_motion() {
        let m = Mods::default();
        assert!(encode_mouse(MouseMode::Click, MouseEncoding::Sgr, MouseButton::Left, MouseKind::Motion, m, 1, 1).is_none());
        assert!(encode_mouse(MouseMode::Drag, MouseEncoding::Sgr, MouseButton::None, MouseKind::Motion, m, 1, 1).is_none());
        assert!(encode_mouse(MouseMode::Drag, MouseEncoding::Sgr, MouseButton::Left, MouseKind::Motion, m, 1, 1).is_some());
        assert!(encode_mouse(MouseMode::Motion, MouseEncoding::Sgr, MouseButton::None, MouseKind::Motion, m, 1, 1).is_some());
    }

    #[test]
    fn x10_mouse_encoding() {
        let m = Mods::default();
        let e = encode_mouse(MouseMode::Click, MouseEncoding::X10, MouseButton::Left, MouseKind::Press, m, 0, 0).unwrap();
        assert_eq!(e, vec![0x1b, b'[', b'M', 32, 33, 33]);
        let e = encode_mouse(MouseMode::Click, MouseEncoding::X10, MouseButton::Left, MouseKind::Release, m, 0, 0).unwrap();
        assert_eq!(e[3], 35);
    }

    #[test]
    fn paste_is_sanitised() {
        assert_eq!(prepare_paste("a\r\nb\nc", false, false), b"a\rb\rc");
        assert_eq!(prepare_paste("hi", true, false), b"\x1b[200~hi\x1b[201~");
        // Embedded terminator is stripped so a paste can't escape bracketed mode.
        assert_eq!(prepare_paste("x\x1b[201~rm -rf /", true, false), b"\x1b[200~xrm -rf /\x1b[201~");
        // Raw control chars dropped in non-bracketed mode.
        assert_eq!(prepare_paste("a\x1bb\x07c", false, false), b"abc");
        assert_eq!(prepare_paste("ls   \r\npwd  ", false, true), b"ls\rpwd");
    }
}
