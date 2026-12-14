//! Screen buffers.
//!
//! The terminal owns one screen: the *primary* buffer, with its scrollback. A console program
//! can create more screen buffers (`CreateConsoleScreenBuffer`) and switch between them
//! (`SetConsoleActiveScreenBuffer`); full-screen programs use that to leave the screen the way
//! they found it. Each extra buffer is a headless emulator of its own. While one of them is the
//! active buffer the terminal shows it on its alternate screen (the primary screen and its
//! scrollback stay untouched underneath), and everything written to it is mirrored there.
//!
//! The [`Router`] is a [`ConsoleHost`] that sends every call to the buffer the server is
//! currently working on, so the API handlers don't have to know about buffers at all: the server
//! calls [`Router::select`] before it handles a request.

use crate::host::ConsoleHost;
use crate::term_host::{style_sgr, TermHost};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use wt_term::{Attrs, Color, Terminal, Theme};

/// Id of the primary buffer.
pub const PRIMARY: usize = 0;

struct Inner {
    /// The buffer the request being handled addresses.
    sel: usize,
    /// The buffer that is shown.
    active: usize,
    next: usize,
    bufs: HashMap<usize, Arc<TermHost>>,
    /// We switched the terminal to its alternate screen (and must switch it back).
    entered_alt: bool,
}

pub struct Router {
    primary: Arc<dyn ConsoleHost>,
    inner: Mutex<Inner>,
}

impl Router {
    pub fn new(primary: Arc<dyn ConsoleHost>) -> Router {
        Router { primary, inner: Mutex::new(Inner { sel: PRIMARY, active: PRIMARY, next: 1, bufs: HashMap::new(), entered_alt: false }) }
    }

    /// Direct the following calls at buffer `id`.
    pub fn select(&self, id: usize) {
        self.inner.lock().unwrap().sel = id;
    }

    pub fn active(&self) -> usize {
        self.inner.lock().unwrap().active
    }

    pub fn exists(&self, id: usize) -> bool {
        id == PRIMARY || self.inner.lock().unwrap().bufs.contains_key(&id)
    }

    /// A new, empty buffer the size of the window.
    pub fn create(&self) -> usize {
        let (cols, rows) = self.primary.size();
        let term = Arc::new(Mutex::new(Terminal::new(rows as usize, cols as usize, 0, Theme::default())));
        let host = Arc::new(TermHost::new(term, |_| {}, || {}));
        let mut g = self.inner.lock().unwrap();
        let id = g.next;
        g.next += 1;
        g.bufs.insert(id, host);
        id
    }

    /// Make `id` the buffer that is shown.
    pub fn activate(&self, id: usize) {
        let (paint, leave) = {
            let mut g = self.inner.lock().unwrap();
            if g.active == id || (id != PRIMARY && !g.bufs.contains_key(&id)) {
                return;
            }
            g.active = id;
            if id == PRIMARY {
                let leave = std::mem::take(&mut g.entered_alt);
                (None, leave)
            } else {
                let enter = !g.entered_alt && !self.primary.alt_screen_active();
                if enter {
                    g.entered_alt = true;
                }
                let t = g.bufs[&id].term.lock().unwrap();
                (Some((enter, paint(&t))), false)
            }
        };
        if let Some((enter, text)) = paint {
            if enter {
                self.primary.output(b"\x1b[?1049h");
            }
            self.primary.output(text.as_bytes());
        }
        if leave {
            self.primary.output(b"\x1b[?1049l");
        }
    }

    /// Forget a buffer; if it was shown, the primary buffer comes back.
    pub fn free(&self, id: usize) {
        if id == PRIMARY {
            return;
        }
        if self.active() == id {
            self.activate(PRIMARY);
        }
        self.inner.lock().unwrap().bufs.remove(&id);
    }

    /// The window changed size (call after the terminal itself was resized).
    pub fn resize(&self, rows: usize, cols: usize) {
        let hosts: Vec<Arc<TermHost>> = self.inner.lock().unwrap().bufs.values().cloned().collect();
        for h in hosts {
            h.term.lock().unwrap().resize(rows, cols);
        }
    }

    /// (selected, active, the selected buffer when it is not the primary one)
    fn route(&self) -> (usize, usize, Option<Arc<TermHost>>) {
        let g = self.inner.lock().unwrap();
        let buf = if g.sel == PRIMARY { None } else { g.bufs.get(&g.sel).cloned() };
        // A buffer that is gone behaves like the primary one.
        let sel = if g.sel != PRIMARY && buf.is_none() { PRIMARY } else { g.sel };
        (sel, g.active, buf)
    }
}

/// VT text that repaints a whole screen: contents, colours, cursor.
fn paint(t: &Terminal) -> String {
    let mut o = String::from("\x1b[?25l\x1b[0m\x1b[2J");
    let g = t.grid();
    let mut pen = None;
    for y in 0..t.rows.min(g.rows) {
        let row = g.row(y);
        let used = row
            .cells
            .iter()
            .rposition(|c| {
                (c.ch != ' ' && c.ch != '\0')
                    || c.style.bg != Color::Default
                    || c.style.attrs.has(Attrs::INVERSE)
                    || c.style.attrs.has(Attrs::ANY_UNDERLINE)
            })
            .map_or(0, |i| i + 1);
        if used == 0 {
            continue;
        }
        o.push_str(&format!("\x1b[{};1H", y + 1));
        for c in &row.cells[..used] {
            if c.style.attrs.has(Attrs::SPACER) {
                continue;
            }
            if pen != Some(c.style) {
                o.push_str(&style_sgr(&c.style));
                pen = Some(c.style);
            }
            o.push(if c.ch == '\0' { ' ' } else { c.ch });
        }
    }
    // The cursor, including a pending wrap at the right edge (written by printing the last cell).
    if t.pending_wrap && t.cx + 1 == t.cols {
        let c = g.row(t.cy).cells[t.cx];
        o.push_str(&format!("\x1b[{};{}H", t.cy + 1, t.cx + 1));
        o.push_str(&style_sgr(&c.style));
        o.push(if c.ch == '\0' { ' ' } else { c.ch });
    } else {
        o.push_str(&format!("\x1b[{};{}H", t.cy + 1, t.cx + 1));
    }
    o.push_str(&style_sgr(&t.pen));
    if t.modes.cursor_visible {
        o.push_str("\x1b[?25h");
    }
    o
}

impl ConsoleHost for Router {
    fn take_replies(&self) -> Vec<u8> {
        self.primary.take_replies()
    }
    fn output(&self, bytes: &[u8]) {
        let (sel, active, buf) = self.route();
        match buf {
            None if active == PRIMARY => self.primary.output(bytes),
            None => self.primary.output_primary(bytes),
            Some(b) => {
                b.output(bytes);
                if active == sel {
                    self.primary.output(bytes);
                }
            }
        }
    }

    fn size(&self) -> (u16, u16) {
        match self.route() {
            (_, _, Some(b)) => b.size(),
            _ => self.primary.size(),
        }
    }

    fn cursor(&self) -> (u16, u16) {
        match self.route() {
            (_, _, Some(b)) => b.cursor(),
            (_, active, None) if active == PRIMARY => self.primary.cursor(),
            _ => self.primary.cursor_primary(),
        }
    }

    fn cursor_pending_wrap(&self) -> bool {
        match self.route() {
            (_, _, Some(b)) => b.cursor_pending_wrap(),
            (_, active, None) if active == PRIMARY => self.primary.cursor_pending_wrap(),
            _ => self.primary.cursor_pending_wrap_primary(),
        }
    }

    fn read_cell(&self, x: u16, y: u16) -> (u16, u16) {
        match self.route() {
            (_, _, Some(b)) => b.read_cell(x, y),
            (_, active, None) if active == PRIMARY => self.primary.read_cell(x, y),
            _ => self.primary.read_cell_primary(x, y),
        }
    }

    fn read_cell_styled(&self, x: u16, y: u16) -> (u16, u16, String) {
        match self.route() {
            (_, _, Some(b)) => b.read_cell_styled(x, y),
            (_, active, None) if active == PRIMARY => self.primary.read_cell_styled(x, y),
            _ => self.primary.read_cell_styled_primary(x, y),
        }
    }

    fn cursor_primary(&self) -> (u16, u16) {
        self.primary.cursor_primary()
    }

    fn read_cell_primary(&self, x: u16, y: u16) -> (u16, u16) {
        self.primary.read_cell_primary(x, y)
    }

    fn color_table(&self) -> [u32; 16] {
        self.primary.color_table()
    }

    fn set_title(&self, title: &str) {
        self.primary.set_title(title)
    }

    fn all_clients_gone(&self) {
        self.primary.all_clients_gone()
    }

    fn alt_screen_active(&self) -> bool {
        self.primary.alt_screen_active()
    }

    fn mouse_input_wanted(&self, on: bool) {
        self.primary.mouse_input_wanted(on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig() -> (Arc<Mutex<Terminal>>, Arc<TermHost>, Router) {
        let term = Arc::new(Mutex::new(Terminal::new(6, 30, 100, Theme::default())));
        let host = Arc::new(TermHost::new(term.clone(), |_| {}, || {}));
        let router = Router::new(host.clone());
        (term, host, router)
    }

    fn row(t: &Arc<Mutex<Terminal>>, y: usize) -> String {
        let t = t.lock().unwrap();
        t.grid().row(y).cells.iter().map(|c| if c.ch == '\0' { ' ' } else { c.ch }).collect::<String>().trim_end().to_string()
    }

    #[test]
    fn a_second_buffer_has_its_own_cells_and_is_shown_on_the_alternate_screen() {
        let (term, _host, r) = rig();
        r.output(b"primary text");
        let b = r.create();
        r.select(b);
        r.output(b"\x1b[2;3Hhidden at first");
        // not shown yet, and the primary buffer is not touched
        assert_eq!(row(&term, 0), "primary text");
        assert_eq!(r.read_cell(2, 1).0, b'h' as u16);
        r.select(PRIMARY);
        assert_eq!(r.read_cell(0, 0).0, b'p' as u16, "the primary buffer is a separate screen");

        r.activate(b);
        assert!(term.lock().unwrap().in_alt);
        assert_eq!(row(&term, 1), "  hidden at first");
        // more output to the active buffer is mirrored
        r.select(b);
        r.output(b"\x1b[3;1Hlive");
        assert_eq!(row(&term, 2), "live");
        // output to the primary buffer while the other one is shown goes to the primary screen
        r.select(PRIMARY);
        r.output(b"\r\nmore primary");
        assert_eq!(row(&term, 2), "live", "what is shown does not change");

        r.activate(PRIMARY);
        assert!(!term.lock().unwrap().in_alt);
        assert_eq!(row(&term, 0), "primary text");
        assert_eq!(row(&term, 1), "more primary");
    }

    #[test]
    fn switching_between_extra_buffers_repaints_and_colours_survive() {
        let (term, _host, r) = rig();
        let a = r.create();
        let b = r.create();
        r.select(a);
        r.output(b"\x1b[31;44mred on blue\x1b[0m");
        r.select(b);
        r.output(b"second");
        r.activate(a);
        assert_eq!(row(&term, 0), "red on blue");
        {
            let t = term.lock().unwrap();
            let c = t.grid().row(0).cells[0];
            assert_eq!(c.style.fg, Color::Indexed(1));
            assert_eq!(c.style.bg, Color::Indexed(4));
        }
        r.activate(b);
        assert_eq!(row(&term, 0), "second");
        r.free(b);
        assert!(!term.lock().unwrap().in_alt, "freeing the shown buffer brings the primary one back");
        assert_eq!(r.active(), PRIMARY);
    }

    #[test]
    fn resizing_follows_the_window() {
        let (term, _host, r) = rig();
        let b = r.create();
        r.select(b);
        assert_eq!(r.size(), (30, 6));
        term.lock().unwrap().resize(8, 40);
        r.resize(8, 40);
        assert_eq!(r.size(), (40, 8));
    }
}
