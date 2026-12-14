//! A ready-made [`ConsoleHost`] over a `wt_term::Terminal`, plus the colour/attribute
//! conversions between the emulator's cells and the legacy console's 16-colour attributes.

use crate::colortab::{COMPRESSED_RGB_TO_INDEX16, INDEX256_TO_INDEX16};
use crate::host::ConsoleHost;
use std::sync::{Arc, Mutex};
use wt_term::{Attrs, Cell, Color, Style, Terminal};

pub const LVB_LEADING_BYTE: u16 = 0x0100;
pub const LVB_TRAILING_BYTE: u16 = 0x0200;
pub const LVB_REVERSE_VIDEO: u16 = 0x4000;
pub const LVB_UNDERSCORE: u16 = 0x8000;

/// Console colour index (0..15, BGR bit order) for a cell colour, the way conhost reports it
/// through ReadConsoleOutputAttribute.
pub fn legacy_color(c: Color, default: u16) -> u16 {
    match c {
        Color::Default => default,
        Color::Indexed(i) => INDEX256_TO_INDEX16[i as usize] as u16,
        Color::Rgb(r, g, b) => {
            let compressed = (r & 0b1110_0000) as usize + ((g >> 3) & 0b0001_1100) as usize + ((b >> 6) & 0b0000_0011) as usize;
            COMPRESSED_RGB_TO_INDEX16[compressed] as u16
        }
    }
}

/// The 16-bit legacy attribute of a cell style (default colours map to 7 on 0).
pub fn legacy_attr(s: &Style) -> u16 {
    let mut a = legacy_color(s.fg, 7) | (legacy_color(s.bg, 0) << 4);
    if s.attrs.has(Attrs::INVERSE) {
        a |= LVB_REVERSE_VIDEO;
    }
    if s.attrs.has(Attrs::ANY_UNDERLINE) {
        a |= LVB_UNDERSCORE;
    }
    // Bold brightens only palette colours (and the default), never RGB / 256-colour cube entries.
    let brightenable = match s.fg {
        Color::Default => true,
        Color::Indexed(i) => i < 16,
        Color::Rgb(..) => false,
    };
    if s.attrs.has(Attrs::BOLD) && brightenable {
        a |= 0x0008;
    }
    a
}

/// Full SGR sequence (starting from a reset) that reproduces a cell style.
pub fn style_sgr(s: &Style) -> String {
    let mut o = String::from("\x1b[0");
    let a = s.attrs;
    if a.has(Attrs::BOLD) {
        o.push_str(";1");
    }
    if a.has(Attrs::DIM) {
        o.push_str(";2");
    }
    if a.has(Attrs::ITALIC) {
        o.push_str(";3");
    }
    if a.has(Attrs::UNDERLINE) {
        o.push_str(";4");
    } else if a.has(Attrs::DOUBLE_UL) {
        o.push_str(";21");
    } else if a.has(Attrs::CURLY_UL) {
        o.push_str(";4:3");
    } else if a.has(Attrs::DOTTED_UL) {
        o.push_str(";4:4");
    } else if a.has(Attrs::DASHED_UL) {
        o.push_str(";4:5");
    }
    if a.has(Attrs::BLINK) {
        o.push_str(";5");
    }
    if a.has(Attrs::INVERSE) {
        o.push_str(";7");
    }
    if a.has(Attrs::HIDDEN) {
        o.push_str(";8");
    }
    if a.has(Attrs::STRIKE) {
        o.push_str(";9");
    }
    if a.has(Attrs::OVERLINE) {
        o.push_str(";53");
    }
    let push_color = |o: &mut String, c: Color, base: u8, ext: u8| match c {
        Color::Default => {}
        Color::Indexed(i) if i < 8 => o.push_str(&format!(";{}", base + i)),
        Color::Indexed(i) if i < 16 => o.push_str(&format!(";{}", base + 60 + (i - 8))),
        Color::Indexed(i) => o.push_str(&format!(";{ext};5;{i}")),
        Color::Rgb(r, g, b) => o.push_str(&format!(";{ext};2;{r};{g};{b}")),
    };
    push_color(&mut o, s.fg, 30, 38);
    push_color(&mut o, s.bg, 40, 48);
    o.push('m');
    o
}

/// (character unit, attribute) as the console API reports a cell.
pub fn cell_to_console(c: &Cell) -> (u16, u16) {
    let mut attr = legacy_attr(&c.style);
    let mut buf = [0u16; 2];
    let unit = if c.style.attrs.has(Attrs::SPACER) {
        attr |= LVB_TRAILING_BYTE;
        b' ' as u16
    } else {
        if c.style.attrs.has(Attrs::WIDE) {
            attr |= LVB_LEADING_BYTE;
        }
        let ch = if c.ch == '\0' { ' ' } else { c.ch };
        ch.encode_utf16(&mut buf)[0]
    };
    (unit, attr)
}

type Callback = Box<dyn Fn() + Send + Sync>;

type Respond = Box<dyn Fn(&[u8]) + Send + Sync>;
enum Replies {
    Direct(Respond),
    Server(Mutex<Vec<u8>>),
}

/// Connects the console server to a terminal emulator.
pub struct TermHost {
    pub term: Arc<Mutex<Terminal>>,
    replies: Replies,
    wake: Callback,
    on_gone: Callback,
}

impl TermHost {
    /// `respond` receives the emulator's own replies (DA, DSR, ...) and must route them to the
    /// console input; `wake` is called after output so the UI can repaint.
    pub fn new(
        term: Arc<Mutex<Terminal>>,
        respond: impl Fn(&[u8]) + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> TermHost {
        TermHost { term, replies: Replies::Direct(Box::new(respond)), wake: Box::new(wake), on_gone: Box::new(|| {}) }
    }

    /// A server owns the input lock during output. Calling a PTY writer from
    /// that request would recursively lock the same server and block both threads.
    pub fn for_server(term: Arc<Mutex<Terminal>>, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self { term, replies: Replies::Server(Mutex::default()), wake: Box::new(wake), on_gone: Box::new(|| {}) }
    }

    fn respond(&self, resp: Vec<u8>) {
        if resp.is_empty() {
            return;
        }
        match &self.replies {
            Replies::Direct(f) => f(&resp),
            Replies::Server(queue) => {
                let mut pending = queue.lock().unwrap();
                if pending.is_empty() {
                    *pending = resp
                } else {
                    pending.extend(resp)
                }
            }
        }
    }

    pub fn on_all_clients_gone(mut self, f: impl Fn() + Send + Sync + 'static) -> TermHost {
        self.on_gone = Box::new(f);
        self
    }
}

impl ConsoleHost for TermHost {
    fn take_replies(&self) -> Vec<u8> {
        match &self.replies {
            Replies::Direct(_) => Vec::new(),
            Replies::Server(q) => std::mem::take(&mut *q.lock().unwrap()),
        }
    }
    fn output(&self, bytes: &[u8]) {
        let resp = {
            let mut t = self.term.lock().unwrap();
            t.advance(bytes);
            t.take_responses()
        };
        self.respond(resp);
        (self.wake)();
    }

    fn size(&self) -> (u16, u16) {
        let t = self.term.lock().unwrap();
        (t.cols as u16, t.rows as u16)
    }

    fn cursor(&self) -> (u16, u16) {
        let t = self.term.lock().unwrap();
        (t.cx as u16, t.cy as u16)
    }

    fn cursor_pending_wrap(&self) -> bool {
        self.term.lock().unwrap().pending_wrap
    }

    fn read_cell(&self, x: u16, y: u16) -> (u16, u16) {
        let t = self.term.lock().unwrap();
        let g = t.grid();
        if (y as usize) >= g.rows {
            return (32, 7);
        }
        match g.row(y as usize).cells.get(x as usize) {
            Some(c) => cell_to_console(c),
            None => (32, 7),
        }
    }

    fn read_cell_styled(&self, x: u16, y: u16) -> (u16, u16, String) {
        let t = self.term.lock().unwrap();
        let g = t.grid();
        match (y as usize) < g.rows && (x as usize) < g.cols {
            true => {
                let c = &g.row(y as usize).cells[x as usize];
                let (ch, attr) = cell_to_console(c);
                (ch, attr, style_sgr(&c.style))
            }
            false => (32, 7, String::from("\x1b[0m")),
        }
    }

    fn read_cell_styled_primary(&self, x: u16, y: u16) -> (u16, u16, String) {
        let t = self.term.lock().unwrap();
        match (y as usize) < t.main.rows && (x as usize) < t.main.cols {
            true => {
                let c = &t.main.row(y as usize).cells[x as usize];
                let (ch, attr) = cell_to_console(c);
                (ch, attr, style_sgr(&c.style))
            }
            false => (32, 7, String::from("\x1b[0m")),
        }
    }

    fn cursor_pending_wrap_primary(&self) -> bool {
        self.term.lock().unwrap().primary_pending_wrap()
    }

    fn output_primary(&self, bytes: &[u8]) {
        let resp = {
            let mut t = self.term.lock().unwrap();
            t.advance_primary(bytes);
            t.take_responses()
        };
        self.respond(resp);
        (self.wake)();
    }

    fn alt_screen_active(&self) -> bool {
        self.term.lock().unwrap().in_alt
    }

    fn mouse_input_wanted(&self, on: bool) {
        self.output(if on { b"\x1b[?1000h\x1b[?1003h\x1b[?1006h" } else { b"\x1b[?1000l\x1b[?1003l\x1b[?1006l" });
    }

    fn cursor_primary(&self) -> (u16, u16) {
        let t = self.term.lock().unwrap();
        let (x, y) = t.primary_cursor();
        (x as u16, y as u16)
    }

    fn read_cell_primary(&self, x: u16, y: u16) -> (u16, u16) {
        let t = self.term.lock().unwrap();
        if (y as usize) >= t.main.rows {
            return (32, 7);
        }
        match t.main.row(y as usize).cells.get(x as usize) {
            Some(c) => cell_to_console(c),
            None => (32, 7),
        }
    }

    fn color_table(&self) -> [u32; 16] {
        let t = self.term.lock().unwrap();
        let mut out = [0u32; 16];
        for (w, slot) in out.iter_mut().enumerate() {
            // console index (B=1,G=2,R=4) -> ANSI index (R=1,G=2,B=4)
            let a = ((w & 1) << 2) | (w & 2) | ((w & 4) >> 2) | (w & 8);
            let c = t.palette.indexed(a as u8);
            *slot = c.0 as u32 | (c.1 as u32) << 8 | (c.2 as u32) << 16;
        }
        out
    }

    fn all_clients_gone(&self) {
        (self.on_gone)();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(fg: Color, bg: Color, attrs: u16) -> Style {
        Style { fg, bg, ul: Color::Default, attrs: Attrs(attrs) }
    }

    #[test]
    fn matches_what_real_conhost_reports() {
        // Values measured on the OS ConPTY (conhost) with the same VT input.
        assert_eq!(legacy_attr(&style(Color::Indexed(2), Color::Default, Attrs::BOLD)), 0x0A, "bold green");
        assert_eq!(legacy_attr(&style(Color::Default, Color::Default, Attrs::INVERSE)), 0x4007, "reverse");
        assert_eq!(legacy_attr(&style(Color::Default, Color::Default, Attrs::UNDERLINE)), 0x8007, "underline");
        assert_eq!(legacy_attr(&style(Color::Rgb(255, 0, 0), Color::Rgb(0, 0, 255), 0)), 0x9C, "truecolor");
        assert_eq!(legacy_attr(&style(Color::Indexed(196), Color::Default, 0)), 0x0C, "256 colour");
        assert_eq!(legacy_attr(&style(Color::Indexed(1), Color::Default, 0)), 0x04, "ansi red = console red");
        assert_eq!(legacy_attr(&style(Color::Indexed(11), Color::Indexed(12), 0)), 0x9E, "bright yellow on bright blue");
    }

    #[test]
    fn mouse_input_mode_switches_the_terminals_mouse_reporting() {
        use wt_term::{MouseEncoding, MouseMode};
        let term = Arc::new(Mutex::new(Terminal::new(2, 20, 0, wt_term::Theme::default())));
        let host = TermHost::new(term.clone(), |_| {}, || {});
        assert_eq!(term.lock().unwrap().modes.mouse, MouseMode::None);
        host.mouse_input_wanted(true);
        {
            let t = term.lock().unwrap();
            assert_ne!(t.modes.mouse, MouseMode::None, "reporting is on while a client wants the mouse");
            assert_eq!(t.modes.mouse_enc, MouseEncoding::Sgr);
        }
        host.mouse_input_wanted(false);
        assert_eq!(term.lock().unwrap().modes.mouse, MouseMode::None);
    }

    #[test]
    fn style_sgr_roundtrips_through_the_emulator() {
        let mut t = Terminal::new(2, 20, 0, wt_term::Theme::default());
        let s = style(Color::Rgb(1, 2, 3), Color::Indexed(200), Attrs::BOLD | Attrs::ITALIC | Attrs::STRIKE);
        let mut bytes = style_sgr(&s).into_bytes();
        bytes.push(b'x');
        t.advance(&bytes);
        let c = t.grid().row(0).cells[0];
        assert_eq!(c.style.fg, s.fg);
        assert_eq!(c.style.bg, s.bg);
        assert!(c.style.attrs.has(Attrs::BOLD) && c.style.attrs.has(Attrs::ITALIC) && c.style.attrs.has(Attrs::STRIKE));
    }
}
