//! Terminal input (what a keyboard produces as VT bytes) -> console INPUT_RECORDs.

pub const KEY_EVENT: u16 = 1;
pub const MOUSE_EVENT: u16 = 2;
pub const WINDOW_BUFFER_SIZE_EVENT: u16 = 4;
pub const FOCUS_EVENT: u16 = 0x10;

pub const SHIFT: u32 = 0x10;
pub const LEFT_ALT: u32 = 0x02;
pub const LEFT_CTRL: u32 = 0x08;
pub const ENHANCED: u32 = 0x100;

/// A console input record, kept in the exact 20-byte wire layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rec(pub [u8; 20]);

impl Rec {
    pub fn key(down: bool, vk: u16, ch: u16, state: u32) -> Rec {
        let mut b = [0u8; 20];
        b[0..2].copy_from_slice(&KEY_EVENT.to_le_bytes());
        b[4..8].copy_from_slice(&(down as i32).to_le_bytes());
        b[8..10].copy_from_slice(&1u16.to_le_bytes());
        b[10..12].copy_from_slice(&vk.to_le_bytes());
        let sc = scan_code(vk);
        b[12..14].copy_from_slice(&sc.to_le_bytes());
        b[14..16].copy_from_slice(&ch.to_le_bytes());
        b[16..20].copy_from_slice(&state.to_le_bytes());
        Rec(b)
    }
    /// A MOUSE_EVENT_RECORD: position, held buttons, modifier keys, MOUSE_MOVED/WHEELED/... flags.
    pub fn mouse(x: i16, y: i16, buttons: u32, ctrl: u32, flags: u32) -> Rec {
        let mut b = [0u8; 20];
        b[0..2].copy_from_slice(&MOUSE_EVENT.to_le_bytes());
        b[4..6].copy_from_slice(&x.to_le_bytes());
        b[6..8].copy_from_slice(&y.to_le_bytes());
        b[8..12].copy_from_slice(&buttons.to_le_bytes());
        b[12..16].copy_from_slice(&ctrl.to_le_bytes());
        b[16..20].copy_from_slice(&flags.to_le_bytes());
        Rec(b)
    }
    pub fn size(cols: u16, rows: u16) -> Rec {
        let mut b = [0u8; 20];
        b[0..2].copy_from_slice(&WINDOW_BUFFER_SIZE_EVENT.to_le_bytes());
        b[4..6].copy_from_slice(&(cols as i16).to_le_bytes());
        b[6..8].copy_from_slice(&(rows as i16).to_le_bytes());
        Rec(b)
    }
    pub fn focus(gained: bool) -> Rec {
        let mut b = [0u8; 20];
        b[0..2].copy_from_slice(&FOCUS_EVENT.to_le_bytes());
        b[4..8].copy_from_slice(&(gained as i32).to_le_bytes());
        Rec(b)
    }
    pub fn event_type(&self) -> u16 {
        u16::from_le_bytes([self.0[0], self.0[1]])
    }
    pub fn is_key_down(&self) -> bool {
        self.event_type() == KEY_EVENT && i32::from_le_bytes([self.0[4], self.0[5], self.0[6], self.0[7]]) != 0
    }
    pub fn vk(&self) -> u16 {
        u16::from_le_bytes([self.0[10], self.0[11]])
    }
    pub fn ch(&self) -> u16 {
        u16::from_le_bytes([self.0[14], self.0[15]])
    }
    pub fn state(&self) -> u32 {
        u32::from_le_bytes([self.0[16], self.0[17], self.0[18], self.0[19]])
    }
}

fn scan_code(vk: u16) -> u16 {
    use windows::Win32::UI::Input::KeyboardAndMouse::MapVirtualKeyW;
    if vk == 0 {
        return 0;
    }
    unsafe { MapVirtualKeyW(vk as u32, windows::Win32::UI::Input::KeyboardAndMouse::MAPVK_VK_TO_VSC) as u16 }
}

pub const VK_BACK: u16 = 0x08;
pub const VK_TAB: u16 = 0x09;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_SPACE: u16 = 0x20;
pub const VK_PRIOR: u16 = 0x21;
pub const VK_NEXT: u16 = 0x22;
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_INSERT: u16 = 0x2D;
pub const VK_DELETE: u16 = 0x2E;
pub const VK_F1: u16 = 0x70;

/// Incremental VT-input decoder. Partial sequences are kept between calls.
#[derive(Default)]
pub struct VtInput {
    pending: Vec<u8>,
    /// Mouse buttons currently held, as dwButtonState bits (SGR reports presses and releases only).
    buttons: u32,
}

fn mods_from_param(p: u32) -> u32 {
    // xterm: 1 + (shift 1, alt 2, ctrl 4)
    let m = p.saturating_sub(1);
    let mut s = 0;
    if m & 1 != 0 {
        s |= SHIFT;
    }
    if m & 2 != 0 {
        s |= LEFT_ALT;
    }
    if m & 4 != 0 {
        s |= LEFT_CTRL;
    }
    s
}

fn push_key(out: &mut Vec<Rec>, vk: u16, ch: u16, state: u32) {
    out.push(Rec::key(true, vk, ch, state));
    out.push(Rec::key(false, vk, ch, state));
}

fn push_char(out: &mut Vec<Rec>, c: char, extra: u32) {
    let mut buf = [0u16; 2];
    for &u in c.encode_utf16(&mut buf).iter() {
        // Terminals send DEL for Backspace and BS for Ctrl+Backspace. conhost turns them into a
        // Backspace key (character 0x08) and a Ctrl+Backspace key (character 0x7F).
        let (vk, ch, state) = match u {
            0x7F => (VK_BACK, 0x08, 0),
            0x08 => (VK_BACK, 0x7F, LEFT_CTRL),
            _ => {
                let (vk, state) = vk_for_char(u);
                (vk, u, state)
            }
        };
        push_key(out, vk, ch, state | extra);
    }
}

fn vk_for_char(u: u16) -> (u16, u32) {
    match u {
        0x30..=0x39 => (u, 0),
        0x41..=0x5A => (u, SHIFT),
        0x61..=0x7A => (u - 0x20, 0),
        0x20 => (VK_SPACE, 0),
        0x0D => (VK_RETURN, 0),
        0x09 => (VK_TAB, 0),
        0x1B => (VK_ESCAPE, 0),
        0x08 | 0x7F => (VK_BACK, 0),
        0x01..=0x1A => (u + 0x40, LEFT_CTRL),
        0x2C | 0x3C => (0xBC, if u == 0x3C { SHIFT } else { 0 }),
        0x2E | 0x3E => (0xBE, if u == 0x3E { SHIFT } else { 0 }),
        0x2F | 0x3F => (0xBF, if u == 0x3F { SHIFT } else { 0 }),
        0x2D | 0x5F => (0xBD, if u == 0x5F { SHIFT } else { 0 }),
        0x3D | 0x2B => (0xBB, if u == 0x2B { SHIFT } else { 0 }),
        0x3B | 0x3A => (0xBA, if u == 0x3A { SHIFT } else { 0 }),
        0x27 | 0x22 => (0xDE, if u == 0x22 { SHIFT } else { 0 }),
        0x5B | 0x7B => (0xDB, if u == 0x7B { SHIFT } else { 0 }),
        0x5D | 0x7D => (0xDD, if u == 0x7D { SHIFT } else { 0 }),
        0x5C | 0x7C => (0xDC, if u == 0x7C { SHIFT } else { 0 }),
        0x60 | 0x7E => (0xC0, if u == 0x7E { SHIFT } else { 0 }),
        0x21 => (0x31, SHIFT),
        0x40 => (0x32, SHIFT),
        0x23 => (0x33, SHIFT),
        0x24 => (0x34, SHIFT),
        0x25 => (0x35, SHIFT),
        0x5E => (0x36, SHIFT),
        0x26 => (0x37, SHIFT),
        0x2A => (0x38, SHIFT),
        0x28 => (0x39, SHIFT),
        0x29 => (0x30, SHIFT),
        _ => (0, 0),
    }
}

fn csi_key(final_byte: u8, p: &[u32]) -> Option<(u16, u32)> {
    let m = if p.len() >= 2 { mods_from_param(p[1]) } else { 0 };
    let n = p.first().copied().unwrap_or(0);
    let vk = match final_byte {
        b'A' => VK_UP,
        b'B' => VK_DOWN,
        b'C' => VK_RIGHT,
        b'D' => VK_LEFT,
        b'H' => VK_HOME,
        b'F' => VK_END,
        b'Z' => return Some((VK_TAB, SHIFT)),
        b'P' => VK_F1,
        b'Q' => VK_F1 + 1,
        b'R' => VK_F1 + 2,
        b'S' => VK_F1 + 3,
        b'~' => match n {
            1 | 7 => VK_HOME,
            2 => VK_INSERT,
            3 => VK_DELETE,
            4 | 8 => VK_END,
            5 => VK_PRIOR,
            6 => VK_NEXT,
            11..=15 => VK_F1 + (n as u16 - 11),
            17..=21 => VK_F1 + 5 + (n as u16 - 17),
            23 | 24 => VK_F1 + 10 + (n as u16 - 23),
            _ => return None,
        },
        _ => return None,
    };
    let enhanced = matches!(vk, VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_INSERT | VK_DELETE | VK_PRIOR | VK_NEXT);
    Some((vk, m | if enhanced { ENHANCED } else { 0 }))
}

impl VtInput {
    pub fn new() -> Self {
        Self::default()
    }

    /// Translate one SGR mouse report (`CSI < b ; x ; y M|m`) the way conhost does (measured on
    /// the OS): 1-based cell -> 0-based, held buttons accumulate, motion = MOUSE_MOVED (1), wheel =
    /// MOUSE_WHEELED (4) / MOUSE_HWHEELED (8) with +-128 in the high word of the button state.
    fn mouse_record(&mut self, code: u32, x: u32, y: u32, press: bool) -> Rec {
        let mut ctrl = 0;
        if code & 4 != 0 {
            ctrl |= SHIFT;
        }
        if code & 8 != 0 {
            ctrl |= LEFT_ALT;
        }
        if code & 16 != 0 {
            ctrl |= LEFT_CTRL;
        }
        let (px, py) = (x.saturating_sub(1).min(i16::MAX as u32) as i16, y.saturating_sub(1).min(i16::MAX as u32) as i16);
        let mut flags = 0;
        let mut wheel = 0u32;
        if code & 64 != 0 {
            // 64 up, 65 down, 66 left, 67 right
            let delta: i32 = if code & 1 == 0 { 128 } else { -128 };
            if code & 2 != 0 {
                flags = 8;
                wheel = ((-delta) as i16 as u16 as u32) << 16; // right = +, left = -
            } else {
                flags = 4;
                wheel = (delta as i16 as u16 as u32) << 16;
            }
        } else {
            let bit = match code & 3 {
                0 => 0x1, // FROM_LEFT_1ST_BUTTON_PRESSED
                1 => 0x4, // FROM_LEFT_2ND_BUTTON_PRESSED (middle)
                2 => 0x2, // RIGHTMOST_BUTTON_PRESSED
                _ => 0,   // 3 = no button (motion)
            };
            if code & 32 != 0 {
                flags = 1; // MOUSE_MOVED
            } else if press {
                self.buttons |= bit;
            } else if code & 3 == 3 {
                self.buttons = 0; // legacy "release, button unknown"
            } else {
                self.buttons &= !bit;
            }
        }
        Rec::mouse(px, py, self.buttons | wheel, ctrl, flags)
    }

    /// Decode bytes; incomplete trailing UTF-8 / escape sequences are held for the next call
    /// (a lone trailing ESC is delivered as the Escape key).
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Rec> {
        self.pending.extend_from_slice(bytes);
        let mut out = Vec::new();
        let b = std::mem::take(&mut self.pending);
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if c == 0x1B {
                if i + 1 >= b.len() {
                    push_key(&mut out, VK_ESCAPE, 0x1B, 0);
                    i += 1;
                    continue;
                }
                match b[i + 1] {
                    b'[' => {
                        // CSI params final
                        let mut j = i + 2;
                        let mut params: Vec<u32> = vec![0];
                        let mut have = false;
                        let sgr = b.get(i + 2) == Some(&b'<');
                        while j < b.len() && (b[j].is_ascii_digit() || b[j] == b';' || b[j] == b'?' || b[j] == b'<') {
                            if b[j].is_ascii_digit() {
                                let l = params.len() - 1;
                                params[l] = params[l].saturating_mul(10).saturating_add((b[j] - b'0') as u32);
                                have = true;
                            } else if b[j] == b';' {
                                params.push(0);
                            }
                            j += 1;
                        }
                        if j >= b.len() {
                            self.pending = b[i..].to_vec();
                            return out;
                        }
                        let f = b[j];
                        if !have {
                            params.clear();
                        }
                        if sgr && (f == b'M' || f == b'm') && params.len() >= 3 {
                            out.push(self.mouse_record(params[0], params[1], params[2], f == b'M'));
                        } else if let Some((vk, st)) = csi_key(f, &params) {
                            push_key(&mut out, vk, 0, st);
                        } else if f == b'I' {
                            out.push(Rec::focus(true));
                        } else if f == b'O' {
                            out.push(Rec::focus(false));
                        }
                        i = j + 1;
                    }
                    b'O' => {
                        if i + 2 >= b.len() {
                            self.pending = b[i..].to_vec();
                            return out;
                        }
                        if let Some((vk, st)) = csi_key(b[i + 2], &[]) {
                            push_key(&mut out, vk, 0, st);
                        }
                        i += 3;
                    }
                    _ => {
                        // Alt + key
                        let rest = &b[i + 1..];
                        let (ch, n) = decode_utf8(rest);
                        match ch {
                            Some(c) => push_char(&mut out, c, LEFT_ALT),
                            None if n == 0 => {
                                self.pending = b[i..].to_vec();
                                return out;
                            }
                            None => {}
                        }
                        i += 1 + n.max(1);
                    }
                }
                continue;
            }
            let (ch, n) = decode_utf8(&b[i..]);
            match ch {
                Some(c) => {
                    push_char(&mut out, c, 0);
                    i += n;
                }
                None if n == 0 => {
                    self.pending = b[i..].to_vec();
                    return out;
                }
                None => i += n,
            }
        }
        out
    }
}

/// Returns (char, bytes consumed). (None, 0) = need more bytes; (None, n>0) = invalid, skip n.
fn decode_utf8(b: &[u8]) -> (Option<char>, usize) {
    if b.is_empty() {
        return (None, 0);
    }
    let len = match b[0] {
        0x00..=0x7F => 1,
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return (None, 1),
    };
    if b.len() < len {
        return (None, 0);
    }
    match std::str::from_utf8(&b[..len]) {
        Ok(s) => (s.chars().next(), len),
        Err(_) => (None, 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_makes_down_up_pairs() {
        let mut p = VtInput::new();
        let r = p.feed(b"ab");
        assert_eq!(r.len(), 4);
        assert!(r[0].is_key_down() && !r[1].is_key_down());
        assert_eq!(r[0].ch(), b'a' as u16);
        assert_eq!(r[0].vk(), b'A' as u16);
    }

    #[test]
    fn arrows_and_modifiers() {
        let mut p = VtInput::new();
        let r = p.feed(b"\x1b[A\x1b[1;5C");
        assert_eq!(r[0].vk(), VK_UP);
        assert_eq!(r[2].vk(), VK_RIGHT);
        assert!(r[2].state() & LEFT_CTRL != 0);
    }

    #[test]
    fn split_sequences_and_lone_escape() {
        let mut p = VtInput::new();
        assert!(p.feed(b"\x1b[").is_empty());
        let r = p.feed(b"3~");
        assert_eq!(r[0].vk(), VK_DELETE);
        let r = p.feed(b"\x1b");
        assert_eq!(r[0].vk(), VK_ESCAPE);
    }

    #[test]
    fn utf8_split_across_calls() {
        let mut p = VtInput::new();
        assert!(p.feed(&[0xC3]).is_empty());
        let r = p.feed(&[0xA9]);
        assert_eq!(r[0].ch(), 0xE9);
    }

    #[test]
    fn control_chars() {
        let mut p = VtInput::new();
        let r = p.feed(&[0x03, 0x0D, 0x7F]);
        assert_eq!(r[0].ch(), 3);
        assert!(r[0].state() & LEFT_CTRL != 0);
        assert_eq!(r[2].vk(), VK_RETURN);
        assert_eq!(r[4].vk(), VK_BACK);
        assert_eq!(r[4].ch(), 8, "DEL is the Backspace key");
        assert_eq!(r[4].state() & LEFT_CTRL, 0);
        let r = p.feed(&[0x08]);
        assert_eq!((r[0].vk(), r[0].ch()), (VK_BACK, 0x7F), "BS is Ctrl+Backspace");
        assert!(r[0].state() & LEFT_CTRL != 0);
    }

    fn mouse(r: &Rec) -> (i16, i16, u32, u32, u32) {
        assert_eq!(r.event_type(), MOUSE_EVENT);
        let g = |a: usize, n: usize| -> u32 { r.0[a..a + n].iter().rev().fold(0u32, |v, b| (v << 8) | *b as u32) };
        (g(4, 2) as i16, g(6, 2) as i16, g(8, 4), g(12, 4), g(16, 4))
    }

    /// Expected values are what the OS conhost reported for the same sequences.
    #[test]
    fn sgr_mouse_becomes_mouse_events_like_conhost() {
        let mut p = VtInput::new();
        let esc = "\x1b";
        let feed = |p: &mut VtInput, s: &str| -> Vec<Rec> { p.feed(format!("{esc}{s}").as_bytes()) };
        assert_eq!(mouse(&feed(&mut p, "[<0;5;3M")[0]), (4, 2, 0x1, 0, 0), "left press, 1-based to 0-based");
        assert_eq!(mouse(&feed(&mut p, "[<0;5;3m")[0]), (4, 2, 0, 0, 0), "release clears the button");
        assert_eq!(mouse(&feed(&mut p, "[<35;6;3M")[0]), (5, 2, 0, 0, 0x1), "motion = MOUSE_MOVED");
        assert_eq!(mouse(&feed(&mut p, "[<64;6;3M")[0]), (5, 2, 0x0080_0000, 0, 0x4), "wheel up");
        assert_eq!(mouse(&feed(&mut p, "[<65;6;3M")[0]), (5, 2, 0xFF80_0000, 0, 0x4), "wheel down");
        assert_eq!(mouse(&feed(&mut p, "[<18;7;4M")[0]), (6, 3, 0x2, 0x8, 0), "right press with ctrl");
        assert_eq!(mouse(&feed(&mut p, "[<2;7;4m")[0]), (6, 3, 0, 0, 0));
        // buttons held together accumulate, and motion keeps reporting them (a drag)
        feed(&mut p, "[<0;1;1M");
        feed(&mut p, "[<1;1;1M");
        assert_eq!(mouse(&feed(&mut p, "[<32;2;1M")[0]).2, 0x1 | 0x4, "drag with left + middle");
        // alt and shift modifiers
        assert_eq!(mouse(&feed(&mut p, "[<44;1;1M")[0]).3, LEFT_ALT | SHIFT, "motion + shift + alt");
    }

    #[test]
    fn a_split_mouse_report_is_held_until_complete() {
        let mut p = VtInput::new();
        assert!(p.feed(b"\x1b[<0;12").is_empty());
        let r = p.feed(b";7M");
        assert_eq!(r.len(), 1);
        assert_eq!(mouse(&r[0]), (11, 6, 0x1, 0, 0));
    }
}
