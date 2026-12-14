//! A VT500-series escape sequence parser (Paul Williams' state machine),
//! extended with UTF-8 decoding, colon sub-parameters and OSC/DCS/APC strings.

pub const MAX_PARAMS: usize = 32;
const MAX_OSC: usize = 1 << 20;
/// Sixel pictures are carried in DCS strings and can be large.
const MAX_DCS: usize = 32 << 20;

/// CSI parameters. Each *group* is separated by `;`, values inside a group by `:`.
#[derive(Default, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Params {
    values: Vec<u32>,
    starts: Vec<usize>, // start index of each group in `values`
}

impl Params {
    fn clear(&mut self) {
        self.values.clear();
        self.starts.clear();
    }
    pub fn len(&self) -> usize {
        self.starts.len()
    }
    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }
    pub fn group(&self, i: usize) -> &[u32] {
        let s = self.starts[i];
        let e = if i + 1 < self.starts.len() { self.starts[i + 1] } else { self.values.len() };
        &self.values[s..e]
    }
    /// First value of group `i`, or `default` when absent / zero-length.
    pub fn get(&self, i: usize, default: u32) -> u32 {
        if i < self.len() {
            match self.group(i).first() {
                Some(&v) => v,
                None => default,
            }
        } else {
            default
        }
    }
    /// Like `get` but zero also maps to the default (the usual CSI semantics).
    pub fn get_nz(&self, i: usize, default: u32) -> u32 {
        match self.get(i, default) {
            0 => default,
            v => v,
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = &[u32]> + '_ {
        (0..self.len()).map(move |i| self.group(i))
    }
}

pub trait Perform {
    fn print(&mut self, c: char);
    fn execute(&mut self, byte: u8);
    /// `private` is the leading `< = > ?` marker (0 if none).
    fn csi(&mut self, params: &Params, intermediates: &[u8], private: u8, action: char);
    fn esc(&mut self, intermediates: &[u8], byte: u8);
    /// `params` are the `;` separated pieces of the OSC string.
    fn osc(&mut self, params: &[&[u8]], bell_terminated: bool);
    fn dcs(&mut self, _params: &Params, _intermediates: &[u8], _action: char, _data: &[u8]) {}
    fn apc(&mut self, _data: &[u8]) {}
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
enum State {
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    DcsPassthrough,
    DcsIgnore,
    OscString,
    SosPmApc, // SOS / PM ignored
    Apc,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum StringKind {
    None,
    Osc,
    Dcs,
    Apc,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Parser {
    state: State,
    string_kind: StringKind,
    pending_group: bool,
    params: Params,
    cur: u32,
    cur_has: bool,
    group_open: bool,
    intermediates: Vec<u8>,
    private: u8,
    osc: Vec<u8>,
    dcs_data: Vec<u8>,
    dcs_action: char,
    utf8: [u8; 4],
    utf8_len: usize,
    utf8_need: usize,
    esc_in_string: bool,
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Parser {
    pub fn new() -> Self {
        Parser {
            state: State::Ground,
            string_kind: StringKind::None,
            pending_group: false,
            params: Params::default(),
            cur: 0,
            cur_has: false,
            group_open: false,
            intermediates: Vec::with_capacity(4),
            private: 0,
            osc: Vec::new(),
            dcs_data: Vec::new(),
            dcs_action: '\0',
            utf8: [0; 4],
            utf8_len: 0,
            utf8_need: 0,
            esc_in_string: false,
        }
    }

    pub fn advance<P: Perform>(&mut self, p: &mut P, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() {
            // Fast path: a run of printable ASCII in ground state.
            if self.state == State::Ground && self.utf8_need == 0 {
                let start = i;
                while i < bytes.len() && (0x20..0x7f).contains(&bytes[i]) {
                    p.print(bytes[i] as char);
                    i += 1;
                }
                if i > start {
                    continue;
                }
            }
            self.byte(p, bytes[i]);
            i += 1;
        }
    }

    fn clear(&mut self) {
        self.params.clear();
        self.cur = 0;
        self.cur_has = false;
        self.group_open = false;
        self.pending_group = false;
        self.intermediates.clear();
        self.private = 0;
    }

    fn finish_params(&mut self) {
        // Called when the final byte arrives: flush the pending number.
        if self.cur_has || self.group_open || self.pending_group {
            self.close_value(false);
        }
        self.pending_group = false;
    }

    // Close the current numeric token. `semicolon` starts a new group afterwards.
    fn close_value(&mut self, _semicolon: bool) {
        if !self.group_open {
            if self.params.starts.len() < MAX_PARAMS {
                self.params.starts.push(self.params.values.len());
            }
            self.group_open = true;
        }
        if self.cur_has && self.params.values.len() < MAX_PARAMS * 4 {
            self.params.values.push(self.cur);
        }
        self.cur = 0;
        self.cur_has = false;
        self.pending_group = false;
    }

    fn byte<P: Perform>(&mut self, p: &mut P, b: u8) {
        // UTF-8 continuation handling happens only in ground state / strings.
        if self.utf8_need > 0 {
            if (0x80..0xC0).contains(&b) {
                self.utf8[self.utf8_len] = b;
                self.utf8_len += 1;
                if self.utf8_len == self.utf8_need {
                    let s = &self.utf8[..self.utf8_len];
                    let ch = std::str::from_utf8(s).ok().and_then(|s| s.chars().next()).unwrap_or('\u{FFFD}');
                    self.utf8_need = 0;
                    self.utf8_len = 0;
                    self.emit_char(p, ch);
                }
                return;
            }
            // Broken sequence.
            self.utf8_need = 0;
            self.utf8_len = 0;
            self.emit_char(p, '\u{FFFD}');
        }

        // "Anywhere" transitions.
        match b {
            0x18 | 0x1A => {
                self.state = State::Ground;
                p.execute(b);
                return;
            }
            0x1B => {
                match self.state {
                    State::OscString | State::DcsPassthrough | State::SosPmApc | State::Apc | State::DcsIgnore => {
                        // Possibly the ST terminator (ESC \).
                        self.esc_in_string = true;
                        self.state = State::Escape;
                        return;
                    }
                    _ => {}
                }
                self.esc_in_string = false;
                self.clear();
                self.state = State::Escape;
                return;
            }
            _ => {}
        }

        match self.state {
            State::Ground => match b {
                0x00..=0x1F | 0x7F => {
                    if b != 0x7F {
                        p.execute(b)
                    }
                }
                0x20..=0x7E => p.print(b as char),
                0xC2..=0xDF => self.start_utf8(b, 2),
                0xE0..=0xEF => self.start_utf8(b, 3),
                0xF0..=0xF4 => self.start_utf8(b, 4),
                0x80..=0x9F => self.c1(p, b),
                _ => p.print('\u{FFFD}'),
            },
            State::Escape => {
                if self.esc_in_string {
                    self.esc_in_string = false;
                    if b == b'\\' {
                        self.dispatch_string_end(p, false);
                        self.state = State::Ground;
                        return;
                    }
                    // Not ST: abandon the string, process as a normal escape.
                    self.osc.clear();
                    self.dcs_data.clear();
                    self.string_kind = StringKind::None;
                    self.clear();
                }
                match b {
                    0x00..=0x1F => p.execute(b),
                    0x20..=0x2F => {
                        self.intermediates.push(b);
                        self.state = State::EscapeIntermediate;
                    }
                    b'[' => {
                        self.clear();
                        self.state = State::CsiEntry;
                    }
                    b']' => {
                        self.osc.clear();
                        self.string_kind = StringKind::Osc;
                        self.state = State::OscString;
                    }
                    b'P' => {
                        self.clear();
                        self.dcs_data.clear();
                        self.string_kind = StringKind::Dcs;
                        self.state = State::DcsEntry;
                    }
                    b'X' | b'^' => {
                        self.osc.clear();
                        self.string_kind = StringKind::None;
                        self.state = State::SosPmApc;
                    }
                    b'_' => {
                        self.osc.clear();
                        self.string_kind = StringKind::Apc;
                        self.state = State::Apc;
                    }
                    0x7F => {}
                    _ => {
                        p.esc(&self.intermediates, b);
                        self.state = State::Ground;
                    }
                }
            }
            State::EscapeIntermediate => match b {
                0x00..=0x1F => p.execute(b),
                0x20..=0x2F => self.intermediates.push(b),
                0x7F => {}
                _ => {
                    p.esc(&self.intermediates, b);
                    self.state = State::Ground;
                }
            },
            State::CsiEntry | State::CsiParam => match b {
                0x00..=0x1F => p.execute(b),
                b'0'..=b'9' => {
                    self.cur = self.cur.saturating_mul(10).saturating_add((b - b'0') as u32).min(1 << 24);
                    self.cur_has = true;
                    self.state = State::CsiParam;
                }
                b';' => {
                    self.close_value(true);
                    self.group_open = false; // next token starts a new group
                    self.pending_group = true;
                    self.state = State::CsiParam;
                }
                b':' => {
                    self.close_value(false);
                    // stay in same group: next value appended
                    self.state = State::CsiParam;
                }
                0x3C..=0x3F => {
                    if self.state == State::CsiEntry {
                        self.private = b;
                        self.state = State::CsiParam;
                    } else {
                        self.state = State::CsiIgnore;
                    }
                }
                0x20..=0x2F => {
                    self.finish_params();
                    self.intermediates.push(b);
                    self.state = State::CsiIntermediate;
                }
                0x40..=0x7E => {
                    self.finish_params();
                    p.csi(&self.params, &self.intermediates, self.private, b as char);
                    self.state = State::Ground;
                }
                _ => {}
            },
            State::CsiIntermediate => match b {
                0x00..=0x1F => p.execute(b),
                0x20..=0x2F => self.intermediates.push(b),
                0x40..=0x7E => {
                    p.csi(&self.params, &self.intermediates, self.private, b as char);
                    self.state = State::Ground;
                }
                0x30..=0x3F => self.state = State::CsiIgnore,
                _ => {}
            },
            State::CsiIgnore => match b {
                0x00..=0x1F => p.execute(b),
                0x40..=0x7E => self.state = State::Ground,
                _ => {}
            },
            State::DcsEntry | State::DcsParam => match b {
                b'0'..=b'9' => {
                    self.cur = self.cur.saturating_mul(10).saturating_add((b - b'0') as u32).min(1 << 24);
                    self.cur_has = true;
                    self.state = State::DcsParam;
                }
                b';' => {
                    self.close_value(true);
                    self.group_open = false;
                    self.pending_group = true;
                    self.state = State::DcsParam;
                }
                b':' => {
                    self.close_value(false);
                    self.state = State::DcsParam;
                }
                0x3C..=0x3F => {
                    self.private = b;
                    self.state = State::DcsParam;
                }
                0x20..=0x2F => {
                    self.finish_params();
                    self.intermediates.push(b);
                    self.state = State::DcsIntermediate;
                }
                0x40..=0x7E => {
                    self.finish_params();
                    self.dcs_action = b as char;
                    self.dcs_data.clear();
                    self.state = State::DcsPassthrough;
                }
                _ => {}
            },
            State::DcsIntermediate => match b {
                0x20..=0x2F => self.intermediates.push(b),
                0x40..=0x7E => {
                    self.dcs_action = b as char;
                    self.dcs_data.clear();
                    self.state = State::DcsPassthrough;
                }
                0x30..=0x3F => self.state = State::DcsIgnore,
                _ => {}
            },
            State::DcsPassthrough => {
                if self.dcs_data.len() < MAX_DCS {
                    self.dcs_data.push(b);
                }
            }
            State::DcsIgnore => {}
            State::OscString => match b {
                0x07 => {
                    self.dispatch_string_end(p, true);
                    self.state = State::Ground;
                }
                0x00..=0x1F => {}
                _ => {
                    if self.osc.len() < MAX_OSC {
                        self.osc.push(b);
                    }
                }
            },
            State::SosPmApc | State::Apc => match b {
                0x07 => {
                    self.dispatch_string_end(p, true);
                    self.state = State::Ground;
                }
                _ => {
                    // kitty graphics ride in APC strings and can be large
                    if self.osc.len() < MAX_DCS {
                        self.osc.push(b);
                    }
                }
            },
        }
    }

    fn dispatch_string_end<P: Perform>(&mut self, p: &mut P, bell: bool) {
        // Determine which string we were in by the buffers/last state.
        // We record the string kind in `dcs_action` sentinel when entering Escape.
        match self.string_kind {
            StringKind::Osc => {
                let data = std::mem::take(&mut self.osc);
                let parts: Vec<&[u8]> = data.splitn(2, |&c| c == b';').collect();
                // OSC: first param numeric, rest is the payload (kept whole for the app to split as needed).
                p.osc(&parts, bell);
                self.osc = data;
                self.osc.clear();
            }
            StringKind::Dcs => {
                let data = std::mem::take(&mut self.dcs_data);
                p.dcs(&self.params, &self.intermediates, self.dcs_action, &data);
                self.dcs_data = data;
                self.dcs_data.clear();
            }
            StringKind::Apc => {
                let data = std::mem::take(&mut self.osc);
                p.apc(&data);
                self.osc = data;
                self.osc.clear();
            }
            StringKind::None => {}
        }
        self.string_kind = StringKind::None;
    }

    fn start_utf8(&mut self, b: u8, need: usize) {
        self.utf8[0] = b;
        self.utf8_len = 1;
        self.utf8_need = need;
    }

    fn emit_char<P: Perform>(&mut self, p: &mut P, ch: char) {
        match self.state {
            State::OscString | State::SosPmApc | State::Apc => {
                let mut buf = [0u8; 4];
                self.osc.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            }
            State::DcsPassthrough => {
                let mut buf = [0u8; 4];
                self.dcs_data.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            }
            _ => p.print(ch),
        }
    }

    fn c1<P: Perform>(&mut self, p: &mut P, b: u8) {
        // 8-bit C1 controls are rare and ambiguous with UTF-8; map the common ones.
        match b {
            0x84 => p.esc(&[], b'D'),
            0x85 => p.esc(&[], b'E'),
            0x88 => p.esc(&[], b'H'),
            0x8D => p.esc(&[], b'M'),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Rec {
        out: Vec<String>,
    }
    impl Perform for Rec {
        fn print(&mut self, c: char) {
            self.out.push(format!("p:{c}"));
        }
        fn execute(&mut self, b: u8) {
            self.out.push(format!("x:{b:02x}"));
        }
        fn csi(&mut self, p: &Params, i: &[u8], private: u8, a: char) {
            let g: Vec<Vec<u32>> = p.iter().map(|g| g.to_vec()).collect();
            self.out.push(format!("csi:{:?}:{:?}:{}:{a}", g, i, private as char));
        }
        fn esc(&mut self, i: &[u8], b: u8) {
            self.out.push(format!("esc:{:?}:{}", i, b as char));
        }
        fn osc(&mut self, p: &[&[u8]], bell: bool) {
            let v: Vec<String> = p.iter().map(|s| String::from_utf8_lossy(s).into_owned()).collect();
            self.out.push(format!("osc:{:?}:{bell}", v));
        }
        fn dcs(&mut self, _p: &Params, _i: &[u8], a: char, d: &[u8]) {
            self.out.push(format!("dcs:{a}:{}", String::from_utf8_lossy(d)));
        }
    }

    fn run(bytes: &[u8]) -> Vec<String> {
        let mut p = Parser::new();
        let mut r = Rec::default();
        p.advance(&mut r, bytes);
        r.out
    }

    #[test]
    fn utf8_continuation_0x9c_does_not_end_an_osc_string() {
        // U+2733 (the Claude spinner glyph) is E2 9C B3; 0x9C must not be read as an 8-bit ST.
        let out = run("\x1b]0;\u{2733} Claude\x07".as_bytes());
        assert_eq!(out, ["osc:[\"0\", \"\u{2733} Claude\"]:true"]);
    }

    #[test]
    fn plain_and_controls() {
        assert_eq!(run(b"a\r\n"), ["p:a", "x:0d", "x:0a"]);
    }

    #[test]
    fn csi_basic() {
        assert_eq!(run(b"\x1b[1;31m"), ["csi:[[1], [31]]:[]:\0:m"]);
        assert_eq!(run(b"\x1b[m"), ["csi:[]:[]:\0:m"]);
        assert_eq!(run(b"\x1b[?1049h"), ["csi:[[1049]]:[]:?:h"]);
        assert_eq!(run(b"\x1b[;5H"), ["csi:[[], [5]]:[]:\0:H"]);
        assert_eq!(run(b"\x1b[5;H"), ["csi:[[5], []]:[]:\0:H"]);
    }

    #[test]
    fn csi_colon_subparams() {
        assert_eq!(run(b"\x1b[38:2::10:20:30m"), ["csi:[[38, 2, 10, 20, 30]]:[]:\0:m"]);
        assert_eq!(run(b"\x1b[4:3m"), ["csi:[[4, 3]]:[]:\0:m"]);
    }

    #[test]
    fn csi_intermediate() {
        assert_eq!(run(b"\x1b[2 q"), ["csi:[[2]]:[32]:\0:q"]);
    }

    #[test]
    fn osc_bel_and_st() {
        assert_eq!(run(b"\x1b]0;hello\x07"), ["osc:[\"0\", \"hello\"]:true"]);
        assert_eq!(run(b"\x1b]2;a;b\x1b\\"), ["osc:[\"2\", \"a;b\"]:false"]);
    }

    #[test]
    fn dcs_roundtrip() {
        assert_eq!(run(b"\x1bP$qm\x1b\\"), ["dcs:q:m"]);
    }

    #[test]
    fn utf8_split_across_calls() {
        let mut p = Parser::new();
        let mut r = Rec::default();
        let s = "é世".as_bytes();
        p.advance(&mut r, &s[..1]);
        p.advance(&mut r, &s[1..3]);
        p.advance(&mut r, &s[3..]);
        assert_eq!(r.out, ["p:é", "p:世"]);
    }

    #[test]
    fn esc_cancels_csi() {
        assert_eq!(run(b"\x1b[1\x1bM"), ["esc:[]:M"]);
    }
}
