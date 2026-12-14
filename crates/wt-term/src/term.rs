//! The terminal emulator state machine.

use crate::cell::*;
use crate::color::*;
use crate::grid::Grid;
use std::collections::HashMap;
use std::hash::BuildHasher;
use unicode_width::UnicodeWidthChar;
use wt_vt::{Params, Parser, Perform};

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum CursorShape {
    Block,
    Underline,
    Bar,
    /// Outline-only block (configured, never requested by apps).
    EmptyBlock,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum MouseMode {
    #[default]
    None,
    /// 9 / 1000: press+release.
    Click,
    /// 1002: + drag.
    Drag,
    /// 1003: + all motion.
    Motion,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum MouseEncoding {
    #[default]
    X10,
    Sgr,
    Utf8,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Modes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub autowrap: bool,
    pub origin: bool,
    pub insert: bool,
    pub linefeed_newline: bool,
    pub cursor_visible: bool,
    pub cursor_blink: bool,
    pub reverse_video: bool,
    pub bracketed_paste: bool,
    pub focus_events: bool,
    pub mouse: MouseMode,
    pub mouse_enc: MouseEncoding,
    pub alt_scroll: bool,
    pub sync_output: bool,
    pub reverse_wrap: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Modes {
            app_cursor: false,
            app_keypad: false,
            autowrap: true,
            origin: false,
            insert: false,
            linefeed_newline: false,
            cursor_visible: true,
            cursor_blink: true,
            reverse_video: false,
            bracketed_paste: false,
            focus_events: false,
            mouse: MouseMode::None,
            mouse_enc: MouseEncoding::X10,
            alt_scroll: true,
            sync_output: false,
            reverse_wrap: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
enum Charset {
    Ascii,
    DecGraphics,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct SavedCursor {
    x: usize,
    y: usize,
    pen: Style,
    pending_wrap: bool,
    origin: bool,
    g: [Charset; 2],
    gl: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ProgressState {
    #[default]
    None,
    Normal,
    Error,
    Indeterminate,
    Warning,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Hyperlink {
    pub id: String,
    pub uri: String,
}

/// A shell-integration mark (OSC 133).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MarkKind {
    PromptStart,
    CommandStart,
    OutputStart,
    CommandEnd(Option<i32>),
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Mark {
    /// Stable row id (grid.base + index).
    pub row: u64,
    pub kind: MarkKind,
}

/// A picture (sixel) pinned to a row of the buffer.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct PlacedImage {
    pub image: crate::sixel::Image,
    /// Stable id of the row of the picture's top edge (see `view_row_id`).
    pub row_id: u64,
    pub col: usize,
    /// Drawn on the alternate screen (otherwise on the main one).
    pub alt: bool,
    /// kitty image id and placement id (0 for sixel pictures).
    pub kid: u32,
    pub pid: u32,
    /// Size to draw at, in cells; None = the picture's own pixel size.
    pub cells: Option<(usize, usize)>,
    /// Part of the picture to show (x, y, w, h in pixels).
    pub crop: Option<(u32, u32, u32, u32)>,
}

/// Most picture memory one terminal keeps.
const MAX_IMAGE_BYTES: usize = 256 << 20;

/// A kitty animation: frame 1 is the stored image, later frames come from `a=f`.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Anim {
    /// (picture, gap in ms)
    pub frames: Vec<(crate::sixel::Image, u32)>,
    pub running: bool,
    /// 0 = infinite, otherwise the number of passes.
    pub loops: u32,
    #[serde(skip, default = "std::time::Instant::now")]
    pub started: std::time::Instant,
    /// Frame shown while stopped (0-based).
    pub held: usize,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Terminal {
    #[serde(skip)]
    pub relay: Option<OutputRelay>,
    pub anims: HashMap<u32, Anim>,
    pub images: Vec<PlacedImage>,
    kitty_pending: Option<(crate::kitty::Cmd, Vec<u8>)>,
    kitty_store: Vec<(u32, crate::sixel::Image)>,
    kitty_next_id: u32,
    /// Size of a cell in pixels (set by the renderer): sixel pictures cover whole cells.
    pub cell_px: (usize, usize),
    pub main: Grid,
    pub alt: Grid,
    pub in_alt: bool,
    pub rows: usize,
    pub cols: usize,

    pub cx: usize,
    pub cy: usize,
    pub pending_wrap: bool,
    pub pen: Style,
    cur_link: u32,
    saved_main: Option<SavedCursor>,
    saved_alt: Option<SavedCursor>,
    charsets: [Charset; 2],
    gl: usize,
    top: usize,
    bottom: usize,
    tabs: Vec<bool>,
    last_char: Option<char>,
    joiner_pending: bool,
    saved_modes: HashMap<u32, bool>,

    pub modes: Modes,
    pub cursor_shape: CursorShape,
    pub default_cursor: (CursorShape, bool),
    pub title: String,
    pub icon_title: String,
    pub cwd: Option<String>,
    pub palette: Palette,
    pub progress: (ProgressState, u8),
    pub marks: Vec<Mark>,

    pub graphemes: Vec<String>,
    grapheme_index: HashMap<String, u32>,
    pub links: Vec<Hyperlink>,
    // Store each URL only in links. A collision bucket is resolved against the
    // original strings, so two distinct hyperlinks can never alias.
    link_index: HashMap<u64, Vec<u32>>,
    free_links: Vec<u32>,
    free_graphemes: Vec<u32>,
    until_collection: usize,

    /// How many rows the view is scrolled back from the bottom.
    pub display_offset: usize,

    pub responses: Vec<u8>,
    pub bell: bool,
    pub clipboard_set: Option<Vec<u8>>,
    pub notification: Option<(String, String)>,
    pub title_changed: bool,
    /// Bumped on every state change that needs a repaint.
    pub generation: u64,

    parser: Parser,
}

fn dec_special(c: char) -> Option<char> {
    Some(match c {
        '`' => '◆',
        'a' => '▒',
        'b' => '␉',
        'c' => '␌',
        'd' => '␍',
        'e' => '␊',
        'f' => '°',
        'g' => '±',
        'h' => '␤',
        'i' => '␋',
        'j' => '┘',
        'k' => '┐',
        'l' => '┌',
        'm' => '└',
        'n' => '┼',
        'o' => '⎺',
        'p' => '⎻',
        'q' => '─',
        'r' => '⎼',
        's' => '⎽',
        't' => '├',
        'u' => '┤',
        'v' => '┴',
        'w' => '┬',
        'x' => '│',
        'y' => '≤',
        'z' => '≥',
        '{' => 'π',
        '|' => '≠',
        '}' => '£',
        '~' => '·',
        _ => return None,
    })
}

impl Terminal {
    pub fn new(rows: usize, cols: usize, scrollback: usize, theme: Theme) -> Terminal {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let mut t = Terminal {
            main: Grid::new(rows, cols, scrollback),
            alt: Grid::new(0, cols, 0),
            in_alt: false,
            rows,
            cols,
            cx: 0,
            cy: 0,
            pending_wrap: false,
            pen: Style::default(),
            cur_link: 0,
            saved_main: None,
            saved_alt: None,
            charsets: [Charset::Ascii; 2],
            gl: 0,
            top: 0,
            bottom: rows - 1,
            tabs: Vec::new(),
            last_char: None,
            joiner_pending: false,
            saved_modes: HashMap::new(),
            modes: Modes::default(),
            cursor_shape: CursorShape::Block,
            default_cursor: (CursorShape::Block, true),
            title: String::new(),
            icon_title: String::new(),
            cwd: None,
            palette: Palette::new(theme),
            progress: (ProgressState::None, 0),
            marks: Vec::new(),
            graphemes: Vec::new(),
            grapheme_index: HashMap::new(),
            links: Vec::new(),
            link_index: HashMap::new(),
            free_links: Vec::new(),
            free_graphemes: Vec::new(),
            until_collection: 4096,
            display_offset: 0,
            responses: Vec::new(),
            bell: false,
            clipboard_set: None,
            notification: None,
            title_changed: false,
            generation: 1,
            parser: Parser::new(),
            images: Vec::new(),
            kitty_pending: None,
            kitty_store: Vec::new(),
            relay: None,
            anims: HashMap::new(),
            kitty_next_id: 1 << 30,
            cell_px: (10, 20),
        };
        t.reset_tabs();
        t
    }

    // ---------------------------------------------------------------- public API

    /// Carry displayed text into a fresh shell without replaying any control sequences.
    pub fn inherit_history(&mut self, old: &Self) {
        if (self.rows, self.cols) != (old.rows, old.cols) {
            return;
        }
        self.main = old.main.clone();
        self.graphemes.clone_from(&old.graphemes);
        self.grapheme_index.clone_from(&old.grapheme_index);
        self.links.clone_from(&old.links);
        self.link_index.clone_from(&old.link_index);
        self.main.scroll_up(0, self.rows - 1, self.rows, self.blank(), true);
        if old.in_alt {
            for y in 0..old.rows {
                self.main.row_mut(y).clone_from(old.alt.row(y));
            }
            self.main.scroll_up(0, self.rows - 1, self.rows, self.blank(), true);
        }
        self.collect_tables();
    }

    pub fn advance(&mut self, bytes: &[u8]) {
        if let Some(send) = &self.relay {
            send(bytes, false);
        }
        self.feed(bytes)
    }

    fn feed(&mut self, bytes: &[u8]) {
        let mut parser = std::mem::take(&mut self.parser);
        parser.advance(self, bytes);
        self.parser = parser;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Feed output meant for the primary screen while the alternate screen is showing (a console
    /// program writing to its original screen buffer while another one is active). The alternate
    /// screen keeps its contents and cursor and is shown again afterwards.
    pub fn advance_primary(&mut self, bytes: &[u8]) {
        if let Some(send) = &self.relay {
            send(bytes, true);
        }
        if !self.in_alt {
            self.feed(bytes);
            return;
        }
        self.save_cursor(); // the alternate screen's cursor, into `saved_alt`
        let region = (self.top, self.bottom);
        let offset = self.display_offset;
        self.leave_alt(true);
        self.feed(bytes);
        self.save_cursor(); // wherever the primary screen's cursor ended up, into `saved_main`
        if self.alt.rows == 0 {
            self.alt = Grid::new(self.rows, self.cols, 0);
        }
        self.in_alt = true;
        self.display_offset = offset;
        self.restore_cursor();
        self.top = region.0.min(self.rows - 1);
        self.bottom = region.1.min(self.rows - 1);
    }

    /// Pending-wrap flag of the primary screen's cursor.
    pub fn primary_pending_wrap(&self) -> bool {
        if self.in_alt {
            self.saved_main.is_some_and(|s| s.pending_wrap)
        } else {
            self.pending_wrap
        }
    }

    pub fn grid(&self) -> &Grid {
        if self.in_alt {
            &self.alt
        } else {
            &self.main
        }
    }
    fn grid_mut(&mut self) -> &mut Grid {
        if self.in_alt {
            &mut self.alt
        } else {
            &mut self.main
        }
    }

    pub fn scrollback_len(&self) -> usize {
        self.grid().scrollback_len()
    }

    /// Cursor of the primary screen (the saved one while the alternate screen is showing).
    pub fn primary_cursor(&self) -> (usize, usize) {
        if self.in_alt {
            match self.saved_main {
                Some(s) => (s.x, s.y),
                None => (0, 0),
            }
        } else {
            (self.cx, self.cy)
        }
    }

    /// The row displayed at viewport line `y` (accounting for scrollback offset).
    pub fn view_row(&self, y: usize) -> std::borrow::Cow<'_, Row> {
        let g = self.grid();
        let abs = g.screen_top() + y - self.display_offset.min(g.scrollback_len());
        g.line(abs).unwrap()
    }

    /// Stable id of the row shown at viewport line `y`.
    pub fn view_row_id(&self, y: usize) -> u64 {
        let g = self.grid();
        g.base + (g.screen_top() + y - self.display_offset.min(g.scrollback_len())) as u64
    }

    pub fn row_by_id(&self, id: u64) -> Option<std::borrow::Cow<'_, Row>> {
        let g = self.grid();
        if id < g.base {
            return None;
        }
        g.line((id - g.base) as usize)
    }

    /// Half-open range of valid stable row ids.
    pub fn id_range(&self) -> (u64, u64) {
        let g = self.grid();
        (g.base, g.base + (g.scrollback_len() + g.rows) as u64)
    }

    pub fn scroll_view(&mut self, delta: isize) {
        let max = self.scrollback_len();
        let v = (self.display_offset as isize + delta).clamp(0, max as isize);
        self.display_offset = v as usize;
        self.generation = self.generation.wrapping_add(1);
    }
    pub fn scroll_to_bottom(&mut self) {
        if self.display_offset != 0 {
            self.display_offset = 0;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Scroll the view so the row with stable id `id` is visible (near the top third).
    pub fn scroll_to_row_id(&mut self, id: u64) {
        let g = self.grid();
        if id < g.base {
            return;
        }
        let idx = (id - g.base) as usize;
        let top = g.screen_top();
        if idx >= top {
            self.display_offset = 0;
        } else {
            let want = (top - idx) + self.rows / 3;
            self.display_offset = want.min(g.scrollback_len());
        }
        self.generation = self.generation.wrapping_add(1);
    }

    /// Set the configured cursor (what DECSCUSR 0 and resets return to).
    pub fn set_default_cursor(&mut self, shape: CursorShape, blink: bool) {
        self.default_cursor = (shape, blink);
        self.cursor_shape = shape;
        self.modes.cursor_blink = blink;
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.palette.theme = theme;
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn set_max_scrollback(&mut self, n: usize) {
        self.main.max_scrollback = n;
        self.main.trim_scrollback();
    }

    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.responses)
    }

    pub fn grapheme(&self, cell: &Cell) -> Option<&str> {
        if cell.comb == 0 {
            None
        } else {
            self.graphemes.get(cell.comb as usize - 1).map(|s| s.as_str())
        }
    }

    pub fn link_of(&self, cell: &Cell) -> Option<&Hyperlink> {
        if cell.link == 0 {
            None
        } else {
            self.links.get(cell.link as usize - 1)
        }
    }

    /// Resize the terminal, reflowing the primary screen.
    pub fn resize(&mut self, rows: usize, cols: usize) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if rows == self.rows && cols == self.cols {
            return;
        }
        if cols != self.cols {
            self.images.clear(); // reflow moves rows around: pictures would end up in the wrong place
        }
        let mut anchor = (self.display_offset > 0 && !self.in_alt).then(|| self.view_row_id(0));
        let cursor = if self.in_alt {
            self.saved_main.map_or((0, 0, false), |s| (s.x, s.y, s.pending_wrap))
        } else {
            (self.cx, self.cy, self.pending_wrap)
        };
        let (nx, ny, np) = if anchor.is_some() {
            self.main.resize_anchored(rows, cols, cursor, &mut anchor)
        } else {
            self.main.resize_reflow(rows, cols, cursor)
        };
        if self.in_alt {
            if let Some(saved) = &mut self.saved_main {
                saved.x = nx;
                saved.y = ny;
                saved.pending_wrap = np;
            }
        }
        if !self.in_alt {
            self.cx = nx;
            self.cy = ny;
            self.pending_wrap = np;
        }
        if self.alt.rows != 0 {
            self.alt.resize_plain(rows, cols);
        }
        if self.in_alt {
            self.cx = self.cx.min(cols - 1);
            self.cy = self.cy.min(rows - 1);
            self.pending_wrap = false;
        }
        self.rows = rows;
        self.cols = cols;
        self.top = 0;
        self.bottom = rows - 1;
        self.reset_tabs();
        for s in [&mut self.saved_main, &mut self.saved_alt].into_iter().flatten() {
            s.x = s.x.min(cols - 1);
            s.y = s.y.min(rows - 1);
        }
        if let Some(id) = anchor {
            let g = self.grid();
            self.display_offset = (g.base + g.screen_top() as u64).saturating_sub(id) as usize;
        }
        self.display_offset = self.display_offset.min(self.scrollback_len());
        self.generation = self.generation.wrapping_add(1);
    }

    /// Drop pictures whose rows have left the scrollback.
    fn prune_images(&mut self) {
        let base = self.main.base;
        self.images.retain(|i| i.alt || i.row_id >= base);
    }

    /// Drop pictures anchored in screen rows `from..to` of the current screen.
    fn drop_images_in_rows(&mut self, from: usize, to: usize) {
        if self.images.is_empty() {
            return;
        }
        let g = self.grid();
        let top = g.base + g.screen_top() as u64;
        let (lo, hi) = (top + from as u64, top + to as u64);
        let alt = self.in_alt;
        self.images.retain(|i| i.alt != alt || i.row_id < lo || i.row_id >= hi);
    }

    // ---------------------------------------------------------------- kitty graphics

    fn kitty_reply(&mut self, cmd: &crate::kitty::Cmd, id: u32, result: Result<(), String>) {
        let quiet = cmd.quiet;
        if id == 0 && cmd.number == 0 {
            return; // anonymous: the program asked for no answer
        }
        let mut head = format!("i={id}");
        if cmd.number > 0 {
            head.push_str(&format!(",I={}", cmd.number));
        }
        if cmd.placement > 0 {
            head.push_str(&format!(",p={}", cmd.placement));
        }
        match result {
            Ok(()) if quiet == 0 => self.reply(&format!("\x1b_G{head};OK\x1b\\")),
            Err(e) if quiet < 2 => self.reply(&format!("\x1b_G{head};{e}\x1b\\")),
            _ => {}
        }
    }

    fn kitty_command(&mut self, data: &[u8]) {
        use crate::kitty;
        let (cmd, payload) = kitty::parse(data);
        if let Some((first, mut buf)) = self.kitty_pending.take() {
            // later chunks of a transmission carry only `m` (and sometimes `q`)
            if buf.len() + payload.len() > (64 << 20) {
                return;
            }
            buf.extend_from_slice(payload);
            if cmd.more {
                self.kitty_pending = Some((first, buf));
            } else {
                self.kitty_finish(first, buf);
            }
            return;
        }
        match cmd.action {
            't' | 'T' | 'q' | 'f' => {
                if cmd.more {
                    self.kitty_pending = Some((cmd, payload.to_vec()));
                } else {
                    self.kitty_finish(cmd, payload.to_vec());
                }
            }
            'p' => {
                let id = cmd.id;
                match self.kitty_store.iter().find(|(i, _)| *i == id).map(|(_, im)| im.clone()) {
                    Some(img) => {
                        self.kitty_place(img, &cmd);
                        self.kitty_reply(&cmd, id, Ok(()));
                    }
                    None => self.kitty_reply(&cmd, id, Err("ENOENT:no such image".into())),
                }
            }
            'a' => self.kitty_animate(&cmd),
            'd' => self.kitty_delete(&cmd),
            _ => {}
        }
    }

    fn kitty_finish(&mut self, cmd: crate::kitty::Cmd, b64: Vec<u8>) {
        let mut id = cmd.id;
        if id == 0 && cmd.number > 0 {
            self.kitty_next_id += 1;
            id = self.kitty_next_id;
        }
        let Some(mut bytes) = crate::kitty::base64(&b64) else {
            self.kitty_reply(&cmd, id, Err("EINVAL:bad base64".into()));
            return;
        };
        if cmd.medium == 'f' || cmd.medium == 't' {
            match crate::kitty::read_file(&cmd, &bytes) {
                Ok(b) => bytes = b,
                Err(e) => {
                    self.kitty_reply(&cmd, id, Err(e));
                    return;
                }
            }
        } else if cmd.medium == 's' {
            match crate::kitty::read_shm(&cmd, &bytes) {
                Ok(b) => bytes = b,
                Err(e) => {
                    self.kitty_reply(&cmd, id, Err(e));
                    return;
                }
            }
        } else if cmd.medium != 'd' {
            self.kitty_reply(&cmd, id, Err("EINVAL:unknown transmission medium".into()));
            return;
        }
        let img = match crate::kitty::decode(&cmd, bytes) {
            Ok(i) => i,
            Err(e) => {
                self.kitty_reply(&cmd, id, Err(e));
                return;
            }
        };
        if cmd.action == 'f' {
            let r = self.kitty_add_frame(&cmd, img);
            self.kitty_reply(&cmd, id, r);
            return;
        }
        if cmd.action == 'q' {
            self.kitty_reply(&cmd, id, Ok(()));
            return;
        }
        if id != 0 {
            // A new transmission replaces the old animation as well as its base.
            self.anims.remove(&id);
            self.kitty_store.retain(|(i, _)| *i != id);
            self.kitty_store.push((id, img.clone()));
            let mut total: usize = self.kitty_store.iter().map(|(_, i)| i.rgba.len()).sum();
            while total > MAX_IMAGE_BYTES && self.kitty_store.len() > 1 {
                let (evicted, image) = self.kitty_store.remove(0);
                total -= image.rgba.len();
                if !self.images.iter().any(|p| p.kid == evicted) {
                    self.anims.remove(&evicted);
                }
            }
        }
        if cmd.action == 'T' {
            let mut c = cmd.clone();
            c.id = id;
            self.kitty_place(img, &c);
        }
        self.kitty_reply(&cmd, id, Ok(()));
    }

    /// `a=f`: add (or replace, with `r=`) a frame of an existing image, composed onto frame `c=`.
    fn kitty_add_frame(&mut self, cmd: &crate::kitty::Cmd, img: crate::sixel::Image) -> Result<(), String> {
        let id = cmd.id;
        let Some(base) = self.kitty_store.iter().find(|(i, _)| *i == id).map(|(_, im)| im.clone()) else {
            return Err("ENOENT:no such image".into());
        };
        let anim = self.anims.entry(id).or_insert_with(|| Anim {
            frames: vec![(base.clone(), 40)],
            running: false,
            loops: 0,
            started: std::time::Instant::now(),
            held: 0,
        });
        let below = if cmd.base_frame > 0 { anim.frames.get(cmd.base_frame as usize - 1).map(|f| f.0.clone()) } else { None };
        let (w, h) = (base.width, base.height);
        let mut canvas = below.map_or_else(|| vec![0u8; w * h * 4], |b| b.rgba.to_vec());
        let (ox, oy) = (cmd.src_x as usize, cmd.src_y as usize);
        for y in 0..img.height {
            for x in 0..img.width {
                let (dx, dy) = (ox + x, oy + y);
                if dx >= w || dy >= h {
                    continue;
                }
                let s = &img.rgba[(y * img.width + x) * 4..][..4];
                let d = &mut canvas[(dy * w + dx) * 4..][..4];
                if s[3] == 255 || cmd.replace {
                    d.copy_from_slice(s);
                } else if s[3] > 0 {
                    let a = s[3] as u32;
                    for k in 0..3 {
                        d[k] = ((s[k] as u32 * a + d[k] as u32 * (255 - a)) / 255) as u8;
                    }
                    d[3] = (a + d[3] as u32 * (255 - a) / 255).min(255) as u8;
                }
            }
        }
        let frame = crate::sixel::Image { id: crate::kitty::new_id(), width: w, height: h, rgba: std::sync::Arc::new(canvas) };
        let gap = if cmd.gap > 0 { cmd.gap } else { 40 };
        match cmd.frame {
            n if n >= 1 && (n as usize) <= anim.frames.len() => anim.frames[n as usize - 1] = (frame, gap),
            _ => anim.frames.push((frame, gap)),
        }
        self.generation = self.generation.wrapping_add(1);
        Ok(())
    }

    /// `a=a`: start, stop, loop count, gap and current-frame control.
    fn kitty_animate(&mut self, cmd: &crate::kitty::Cmd) {
        let Some(anim) = self.anims.get_mut(&cmd.id) else {
            self.kitty_reply(cmd, cmd.id, Err("ENOENT:no such animation".into()));
            return;
        };
        if cmd.frame >= 1 && cmd.gap > 0 && (cmd.frame as usize) <= anim.frames.len() {
            anim.frames[cmd.frame as usize - 1].1 = cmd.gap;
        }
        match cmd.anim_state {
            1 => {
                anim.held = Self::anim_index(anim, std::time::Instant::now());
                anim.running = false;
            }
            2 | 3 => {
                if !anim.running {
                    anim.started = std::time::Instant::now();
                }
                anim.running = true;
            }
            _ => {}
        }
        if cmd.current > 0 {
            anim.held = (cmd.current as usize - 1).min(anim.frames.len() - 1);
        }
        if cmd.loops > 0 {
            anim.loops = if cmd.loops == 1 { 0 } else { cmd.loops - 1 };
        }
        self.generation = self.generation.wrapping_add(1);
    }

    fn anim_index(a: &Anim, now: std::time::Instant) -> usize {
        if !a.running {
            return a.held.min(a.frames.len() - 1);
        }
        let total: u128 = a.frames.iter().map(|f| f.1.max(1) as u128).sum();
        let mut t = now.saturating_duration_since(a.started).as_millis();
        if a.loops > 0 && t >= total * a.loops as u128 {
            return a.frames.len() - 1; // finished its passes: rest on the last frame
        }
        t %= total.max(1);
        for (i, f) in a.frames.iter().enumerate() {
            if t < f.1.max(1) as u128 {
                return i;
            }
            t -= f.1.max(1) as u128;
        }
        0
    }

    /// The picture to draw for a placement right now (the animation's current frame, if any).
    pub fn frame_image(&self, p: &PlacedImage) -> crate::sixel::Image {
        match self.anims.get(&p.kid) {
            Some(a) if p.kid != 0 && !a.frames.is_empty() => a.frames[Self::anim_index(a, std::time::Instant::now())].0.clone(),
            _ => p.image.clone(),
        }
    }

    /// Is any animation running (so the window must keep repainting)?
    pub fn animating(&self) -> bool {
        self.anims.values().any(|a| a.running && a.frames.len() > 1)
            && self.images.iter().any(|i| i.kid != 0 && self.anims.contains_key(&i.kid))
    }

    /// Put a picture at the cursor with the command's placement options.
    fn kitty_place(&mut self, image: crate::sixel::Image, cmd: &crate::kitty::Cmd) {
        let (cw, ch) = (self.cell_px.0.max(1) as f32, self.cell_px.1.max(1) as f32);
        let crop = if cmd.src_w > 0 || cmd.src_h > 0 || cmd.src_x > 0 || cmd.src_y > 0 {
            let x = cmd.src_x.min(image.width as u32 - 1);
            let y = cmd.src_y.min(image.height as u32 - 1);
            let w = if cmd.src_w > 0 { cmd.src_w } else { image.width as u32 - x }.min(image.width as u32 - x);
            let h = if cmd.src_h > 0 { cmd.src_h } else { image.height as u32 - y }.min(image.height as u32 - y);
            Some((x, y, w.max(1), h.max(1)))
        } else {
            None
        };
        let (sw, sh) = crop.map_or((image.width as f32, image.height as f32), |c| (c.2 as f32, c.3 as f32));
        let cells = match (cmd.cols, cmd.rows) {
            (0, 0) => None,
            (c, 0) => Some((c as usize, ((c as f32 * cw * sh / sw) / ch).ceil().max(1.0) as usize)),
            (0, r) => Some((((r as f32 * ch * sw / sh) / cw).ceil().max(1.0) as usize, r as usize)),
            (c, r) => Some((c as usize, r as usize)),
        };
        let (ncols, nrows) = cells.unwrap_or(((sw / cw).ceil().max(1.0) as usize, (sh / ch).ceil().max(1.0) as usize));
        let g = self.grid();
        let row_id = g.base + (g.screen_top() + self.cy) as u64;
        let col = self.cx.min(self.cols - 1);
        // a placement with the same ids replaces the old one
        if cmd.id != 0 {
            self.images.retain(|i| !(i.kid == cmd.id && i.pid == cmd.placement && i.alt == self.in_alt));
        }
        self.images.push(PlacedImage { image, row_id, col, alt: self.in_alt, kid: cmd.id, pid: cmd.placement, cells, crop });
        let total: usize = self.images.iter().map(|i| i.image.rgba.len()).sum();
        if total > MAX_IMAGE_BYTES && self.images.len() > 1 {
            self.images.remove(0);
        }
        if !cmd.no_move {
            // the cursor ends on the picture's last row, just right of it
            for _ in 1..nrows {
                self.linefeed();
            }
            self.cx = (col + ncols).min(self.cols - 1);
            self.pending_wrap = false;
        }
        self.prune_images();
        self.generation = self.generation.wrapping_add(1);
    }

    fn kitty_delete(&mut self, cmd: &crate::kitty::Cmd) {
        let free = cmd.delete.is_ascii_uppercase();
        let alt = self.in_alt;
        let g = self.grid();
        let top = g.base + g.screen_top() as u64;
        let (cx, cy_id) = (self.cx, top + self.cy as u64);
        let (cw, ch) = (self.cell_px.0.max(1), self.cell_px.1.max(1));
        let rows_of = |i: &PlacedImage| match i.cells {
            Some((_, r)) => r,
            None => i.image.height.div_ceil(ch),
        };
        let cols_of = |i: &PlacedImage| match i.cells {
            Some((c, _)) => c,
            None => i.image.width.div_ceil(cw),
        };
        let kind = cmd.delete.to_ascii_lowercase();
        let id = cmd.id;
        let pid = cmd.placement;
        self.images.retain(|i| {
            if i.alt != alt {
                return true;
            }
            let hit = match kind {
                'a' => i.row_id + rows_of(i) as u64 > top,
                'i' => i.kid == id && (pid == 0 || i.pid == pid),
                'p' => i.kid == id && i.pid == pid,
                'c' => i.row_id <= cy_id && cy_id < i.row_id + rows_of(i) as u64 && i.col <= cx && cx < i.col + cols_of(i),
                _ => false,
            };
            !hit
        });
        if free {
            match kind {
                'a' => self.kitty_store.retain(|(sid, _)| self.images.iter().any(|i| i.kid == *sid)),
                'i' | 'p' => self.kitty_store.retain(|(sid, _)| *sid != id || self.images.iter().any(|i| i.kid == id)),
                _ => {}
            }
            // Uppercase deletes release image data only when no placement still uses it.
            self.anims.retain(|sid, _| self.kitty_store.iter().any(|(i, _)| i == sid) || self.images.iter().any(|p| p.kid == *sid));
        }
        self.generation = self.generation.wrapping_add(1);
    }

    fn place_sixel(&mut self, data: &[u8]) {
        let Some(image) = crate::sixel::decode(data) else { return };
        let (cw, ch) = (self.cell_px.0.max(1), self.cell_px.1.max(1));
        let cell_rows = image.height.div_ceil(ch).max(1);
        let g = self.grid();
        let row_id = g.base + (g.screen_top() + self.cy) as u64;
        let col = self.cx.min(self.cols - 1);
        let _ = cw;
        self.images.push(PlacedImage { image, row_id, col, alt: self.in_alt, kid: 0, pid: 0, cells: None, crop: None });
        let mut total: usize = self.images.iter().map(|i| i.image.rgba.len()).sum();
        while total > MAX_IMAGE_BYTES && self.images.len() > 1 {
            total -= self.images.remove(0).image.rgba.len();
        }
        // like text: the cursor ends up below the picture
        for _ in 0..cell_rows {
            self.linefeed();
        }
        self.cx = 0;
        self.pending_wrap = false;
        self.prune_images();
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn full_reset(&mut self) {
        let theme = self.palette.theme.clone();
        let sb = self.main.max_scrollback;
        let (rows, cols) = (self.rows, self.cols);
        let cell_px = self.cell_px;
        let gen = self.generation;
        let (shape, blink) = self.default_cursor;
        let (title, cwd) = (std::mem::take(&mut self.title), self.cwd.take());
        let relay = self.relay.take();
        *self = Terminal::new(rows, cols, sb, theme);
        self.relay = relay;
        self.cell_px = cell_px;
        self.set_default_cursor(shape, blink);
        self.title = title;
        self.cwd = cwd;
        self.generation = gen.wrapping_add(1);
    }

    // ---------------------------------------------------------------- internals

    fn reset_tabs(&mut self) {
        self.tabs = (0..self.cols).map(|i| i % 8 == 0 && i != 0).collect();
    }

    fn blank(&self) -> Cell {
        Cell::blank(self.pen)
    }

    fn reply(&mut self, s: &str) {
        self.responses.extend_from_slice(s.as_bytes());
    }

    /// Retain both screens, including the saved primary behind a full-screen app.
    /// Reuse vacant slots without renumbering any IDs still held by live rows.
    fn collect_tables(&mut self) {
        if self.links.is_empty() && self.graphemes.is_empty() {
            return;
        }
        let mut links = vec![false; self.links.len() + 1];
        let mut glyphs = vec![false; self.graphemes.len() + 1];
        self.main.mark_ids(&mut links, &mut glyphs);
        self.alt.mark_ids(&mut links, &mut glyphs);
        links[self.cur_link as usize] = true;
        self.link_index.retain(|_, bucket| {
            bucket.retain(|id| links[*id as usize]);
            !bucket.is_empty()
        });
        self.grapheme_index.retain(|_, id| glyphs[*id as usize]);
        fn sweep<T: Default>(values: &mut Vec<T>, used: &[bool], vacant: &mut Vec<u32>) {
            values.truncate(used.iter().rposition(|&live| live).unwrap_or(0));
            vacant.clear();
            for (i, v) in values.iter_mut().enumerate().rev() {
                if !used[i + 1] {
                    *v = T::default();
                    vacant.push((i + 1) as u32);
                }
            }
            if values.capacity() > values.len().saturating_mul(3) {
                values.shrink_to_fit();
            }
        }
        sweep(&mut self.links, &links, &mut self.free_links);
        sweep(&mut self.graphemes, &glyphs, &mut self.free_graphemes);
        if self.link_index.capacity() > self.link_index.len() * 3 {
            self.link_index.shrink_to_fit();
        }
        if self.grapheme_index.capacity() > self.grapheme_index.len() * 3 {
            self.grapheme_index.shrink_to_fit();
        }
        self.until_collection = 4096.max((self.link_index.len() + self.grapheme_index.len()) / 4);
    }

    fn new_table_entry(&mut self) {
        if self.until_collection == 0 {
            self.collect_tables();
        }
        self.until_collection = self.until_collection.saturating_sub(1);
    }

    fn intern_grapheme(&mut self, s: String) -> u32 {
        if let Some(&i) = self.grapheme_index.get(&s) {
            return i;
        }
        self.new_table_entry();
        if self.free_graphemes.is_empty() && self.graphemes.len() > 200_000 {
            // Prevent unbounded growth from hostile output.
            return 0;
        }
        let id = if let Some(slot) = self.free_graphemes.pop() {
            self.graphemes[slot as usize - 1] = s.clone();
            slot
        } else {
            self.graphemes.push(s.clone());
            self.graphemes.len() as u32
        };
        self.grapheme_index.insert(s, id);
        id
    }

    fn set_link(&mut self, id: &str, uri: &str) {
        if uri.is_empty() {
            self.cur_link = 0;
            return;
        }
        let key = self.link_index.hasher().hash_one((id, uri));
        if let Some(bucket) = self.link_index.get(&key) {
            for &i in bucket {
                let link = &self.links[i as usize - 1];
                if link.id == id && link.uri == uri {
                    self.cur_link = i;
                    return;
                }
            }
        }
        self.new_table_entry();
        if self.free_links.is_empty() && self.links.len() > 100_000 {
            self.cur_link = 0;
            return;
        }
        let value = Hyperlink { id: id.to_string(), uri: uri.to_string() };
        let i = if let Some(slot) = self.free_links.pop() {
            self.links[slot as usize - 1] = value;
            slot
        } else {
            self.links.push(value);
            self.links.len() as u32
        };
        self.link_index.entry(key).or_default().push(i);
        self.cur_link = i;
    }

    /// If a wide char half is at (y, x), blank both halves.
    fn break_wide_at(&mut self, y: usize, x: usize) {
        let cols = self.cols;
        let blank = self.blank();
        let row = self.grid_mut().row_mut(y);
        let a = row.cells[x].style.attrs;
        if a.has(Attrs::WIDE) && x + 1 < cols {
            row.cells[x] = blank;
            row.cells[x + 1] = blank;
        } else if a.has(Attrs::SPACER) && x > 0 {
            row.cells[x] = blank;
            row.cells[x - 1] = blank;
        }
    }

    fn linefeed(&mut self) {
        self.pending_wrap = false;
        if self.cy == self.bottom {
            self.scroll_up_region(1);
        } else if self.cy + 1 < self.rows {
            self.cy += 1;
        }
    }

    fn scroll_up_region(&mut self, n: usize) {
        let blank = self.blank();
        let (top, bottom) = (self.top, self.bottom);
        let keep = !self.in_alt;
        let pushed = self.grid_mut().scroll_up(top, bottom, n, blank, keep);
        if pushed > 0 && !self.images.is_empty() {
            self.prune_images();
        }
        if pushed > 0 && self.display_offset > 0 {
            let max = self.scrollback_len();
            self.display_offset = (self.display_offset + pushed).min(max);
        }
    }

    fn scroll_down_region(&mut self, n: usize) {
        let blank = self.blank();
        let (top, bottom) = (self.top, self.bottom);
        self.grid_mut().scroll_down(top, bottom, n, blank);
    }

    fn reverse_index(&mut self) {
        self.pending_wrap = false;
        if self.cy == self.top {
            self.scroll_down_region(1);
        } else if self.cy > 0 {
            self.cy -= 1;
        }
    }

    fn carriage_return(&mut self) {
        self.cx = 0;
        self.pending_wrap = false;
    }

    fn move_to(&mut self, row: usize, col: usize) {
        // row/col are 0-based; honour origin mode.
        let (rmin, rmax) = if self.modes.origin { (self.top, self.bottom) } else { (0, self.rows - 1) };
        let r = if self.modes.origin { row + self.top } else { row };
        self.cy = r.clamp(rmin, rmax);
        self.cx = col.min(self.cols - 1);
        self.pending_wrap = false;
    }

    fn erase_cells(&mut self, y: usize, from: usize, to: usize) {
        // [from, to) on row y.
        let to = to.min(self.cols);
        if from >= to {
            return;
        }
        self.break_wide_at(y, from);
        if to < self.cols {
            self.break_wide_at(y, to);
        }
        let blank = self.blank();
        let cols = self.cols;
        let row = self.grid_mut().row_mut(y);
        for c in &mut row.cells[from..to] {
            *c = blank;
        }
        if to >= cols {
            row.wrapped = false;
        }
    }

    fn erase_rows(&mut self, from: usize, to: usize) {
        self.drop_images_in_rows(from, to.min(self.rows));
        let blank = self.blank();
        for y in from..to.min(self.rows) {
            let row = self.grid_mut().row_mut(y);
            for c in row.cells.iter_mut() {
                *c = blank;
            }
            row.wrapped = false;
        }
    }

    fn next_tab(&self, x: usize) -> usize {
        for (i, &stop) in self.tabs.iter().enumerate().take(self.cols).skip(x + 1) {
            if stop {
                return i;
            }
        }
        self.cols - 1
    }
    fn prev_tab(&self, x: usize) -> usize {
        for i in (0..x).rev() {
            if self.tabs[i] {
                return i;
            }
        }
        0
    }

    fn save_cursor(&mut self) {
        let s = SavedCursor {
            x: self.cx,
            y: self.cy,
            pen: self.pen,
            pending_wrap: self.pending_wrap,
            origin: self.modes.origin,
            g: self.charsets,
            gl: self.gl,
        };
        if self.in_alt {
            self.saved_alt = Some(s)
        } else {
            self.saved_main = Some(s)
        }
    }

    fn restore_cursor(&mut self) {
        let s = if self.in_alt { self.saved_alt } else { self.saved_main };
        match s {
            Some(s) => {
                self.cx = s.x.min(self.cols - 1);
                self.cy = s.y.min(self.rows - 1);
                self.pen = s.pen;
                self.pending_wrap = s.pending_wrap;
                self.modes.origin = s.origin;
                self.charsets = s.g;
                self.gl = s.gl;
            }
            None => {
                self.cx = 0;
                self.cy = 0;
                self.pending_wrap = false;
                self.pen = Style::default();
            }
        }
    }

    fn enter_alt(&mut self, save: bool, clear: bool) {
        if self.in_alt {
            return;
        }
        if save {
            self.save_cursor();
        }
        self.in_alt = true;
        self.display_offset = 0;
        self.images.retain(|i| !i.alt);
        if clear || self.alt.rows == 0 {
            self.alt = Grid::new(self.rows, self.cols, 0);
        }
    }

    fn leave_alt(&mut self, restore: bool) {
        if !self.in_alt {
            return;
        }
        self.in_alt = false;
        self.images.retain(|i| !i.alt);
        if restore {
            self.restore_cursor();
        }
        self.top = 0;
        self.bottom = self.rows - 1;
    }

    fn mark(&mut self, kind: MarkKind) {
        if self.in_alt {
            return;
        }
        let g = &self.main;
        let row = g.base + (g.screen_top() + self.cy) as u64;
        let base = g.base;
        if self.marks.first().is_some_and(|m| m.row < base) {
            self.marks.retain(|m| m.row >= base);
        }
        if self.marks.len() > 5000 {
            self.marks.drain(0..1000);
        }
        self.marks.push(Mark { row, kind });
    }

    // ---------------------------------------------------------------- printing

    fn put_char(&mut self, c: char) {
        let c = match self.charsets[self.gl] {
            Charset::DecGraphics => dec_special(c).unwrap_or(c),
            Charset::Ascii => c,
        };
        // Printable ASCII in overwrite mode needs just one mutable row lookup.
        // Leave right-margin, insert and wide-cell repair to the general path.
        if (' '..='~').contains(&c) && !self.pending_wrap && !self.modes.insert && self.cx + 1 < self.cols {
            let (x, y) = (self.cx, self.cy);
            let cell = Cell { ch: c, comb: 0, link: self.cur_link, style: self.pen };
            let dst = &mut self.grid_mut().row_mut(y).cells[x];
            if !dst.style.attrs.has(Attrs::WIDE) && !dst.style.attrs.has(Attrs::SPACER) {
                *dst = cell;
                self.cx += 1;
                self.joiner_pending = false;
                self.last_char = Some(c);
                return;
            }
        }
        let w = match UnicodeWidthChar::width(c) {
            Some(w) => w,
            None => {
                if c == '\u{200D}' || ('\u{FE00}'..='\u{FE0F}').contains(&c) {
                    0
                } else {
                    return;
                }
            }
        };
        if w == 0 {
            self.attach_combining(c);
            return;
        }
        // Emoji sequences: ZWJ joins the next emoji, skin tones modify, flags pair up.
        let is_ri = ('\u{1F1E6}'..='\u{1F1FF}').contains(&c);
        let is_tone = ('\u{1F3FB}'..='\u{1F3FF}').contains(&c);
        if self.joiner_pending && !c.is_ascii() {
            self.attach_combining(c);
            return;
        }
        if is_tone && self.prev_glyph_exists() {
            self.attach_combining(c);
            return;
        }
        if is_ri && self.prev_cell_is_lone_ri() {
            self.attach_combining(c);
            return;
        }
        self.joiner_pending = false;
        let w = if is_ri { 2 } else { w };
        self.last_char = Some(c);

        if self.pending_wrap {
            if self.modes.autowrap {
                let cy = self.cy;
                self.grid_mut().row_mut(cy).wrapped = true;
                self.carriage_return();
                self.linefeed();
            }
            self.pending_wrap = false;
        }

        if w == 2 && self.cx + 1 >= self.cols {
            if self.cols < 2 {
                return;
            }
            if self.modes.autowrap {
                let cx = self.cx;
                let cy = self.cy;
                let blank = self.blank();
                let row = self.grid_mut().row_mut(cy);
                row.cells[cx] = blank;
                row.cells[cx].style.attrs.set(Attrs::WRAP_PAD, true);
                row.wrapped = true;
                self.carriage_return();
                self.linefeed();
            } else {
                self.cx = self.cols - 2;
            }
        }

        let (cx, cy) = (self.cx, self.cy);
        // Overwriting half of a wide char destroys the other half.
        self.break_wide_at(cy, cx);
        if w == 2 {
            self.break_wide_at(cy, cx + 1);
        }

        if self.modes.insert {
            let blank = self.blank();
            let row = self.grid_mut().row_mut(cy);
            for _ in 0..w {
                row.cells.pop();
                row.cells.insert(cx, blank);
            }
        }

        let mut style = self.pen;
        let link = self.cur_link;
        let cols = self.cols;
        let pen = self.pen;
        let row = self.grid_mut().row_mut(cy);
        if w == 2 {
            style.attrs.set(Attrs::WIDE, true);
        }
        row.cells[cx] = Cell { ch: c, comb: 0, link, style };
        if w == 2 {
            let mut sp = Cell::blank(pen);
            sp.link = link;
            sp.style.attrs = Attrs(Attrs::SPACER);
            row.cells[cx + 1] = sp;
        }
        let nx = cx + w;
        if nx >= cols {
            self.cx = cols - 1;
            self.pending_wrap = true;
        } else {
            self.cx = nx;
        }
    }

    fn prev_cell_pos(&self) -> Option<(usize, usize)> {
        let y = self.cy;
        let mut x = if self.pending_wrap {
            self.cx
        } else if self.cx > 0 {
            self.cx - 1
        } else {
            return None;
        };
        if self.grid().row(y).cells[x].style.attrs.has(Attrs::SPACER) {
            if x == 0 {
                return None;
            }
            x -= 1;
        }
        Some((y, x))
    }

    fn prev_glyph_exists(&self) -> bool {
        self.prev_cell_pos().is_some_and(|(y, x)| {
            let c = &self.grid().row(y).cells[x];
            c.ch != ' ' && c.ch != '\0'
        })
    }

    fn prev_cell_is_lone_ri(&self) -> bool {
        self.prev_cell_pos().is_some_and(|(y, x)| {
            let c = &self.grid().row(y).cells[x];
            c.comb == 0 && ('\u{1F1E6}'..='\u{1F1FF}').contains(&c.ch)
        })
    }

    fn attach_combining(&mut self, c: char) {
        self.joiner_pending = c == '\u{200D}';
        // Find the cell the previous glyph occupies.
        let y = self.cy;
        let mut x = if self.pending_wrap {
            self.cx
        } else if self.cx > 0 {
            self.cx - 1
        } else {
            return;
        };
        let (a, ch) = {
            let cell = &self.grid().row(y).cells[x];
            (cell.style.attrs, cell.ch)
        };
        if a.has(Attrs::SPACER) {
            if x == 0 {
                return;
            }
            x -= 1;
        }
        let (a, ch) = if a.has(Attrs::SPACER) {
            let cell = &self.grid().row(y).cells[x];
            (cell.style.attrs, cell.ch)
        } else {
            (a, ch)
        };
        if ch == ' ' && !a.has(Attrs::WIDE) && self.grid().row(y).cells[x].comb == 0 {
            return; // nothing to combine with
        }
        let mut s = {
            let cell = &self.grid().row(y).cells[x];
            match self.grapheme(cell) {
                Some(s) => s.to_string(),
                None => cell.ch.to_string(),
            }
        };
        s.push(c);
        let id = self.intern_grapheme(s);
        if id != 0 {
            self.grid_mut().row_mut(y).cells[x].comb = id;
        }
        // VS16 (emoji presentation) widens narrow chars.
        if c == '\u{FE0F}' && !a.has(Attrs::WIDE) && x + 1 < self.cols {
            let pen = self.pen;
            let row = self.grid_mut().row_mut(y);
            row.cells[x].style.attrs.set(Attrs::WIDE, true);
            let mut sp = Cell::blank(pen);
            sp.style.attrs = Attrs(Attrs::SPACER);
            row.cells[x + 1] = sp;
            if self.cx == x + 1 && !self.pending_wrap {
                if x + 2 >= self.cols {
                    self.cx = self.cols - 1;
                    self.pending_wrap = true;
                } else {
                    self.cx = x + 2;
                }
            }
        }
    }

    // ---------------------------------------------------------------- SGR

    fn sgr(&mut self, params: &Params) {
        if params.is_empty() {
            self.pen = Style::default();
            return;
        }
        let n = params.len();
        let mut i = 0;
        while i < n {
            let g = params.group(i);
            let p = g.first().copied().unwrap_or(0);
            match p {
                0 => self.pen = Style::default(),
                1 => self.pen.attrs.set(Attrs::BOLD, true),
                2 => self.pen.attrs.set(Attrs::DIM, true),
                3 => self.pen.attrs.set(Attrs::ITALIC, true),
                4 => {
                    self.pen.attrs.0 &= !Attrs::ANY_UNDERLINE;
                    let style = g.get(1).copied().unwrap_or(1);
                    match style {
                        0 => {}
                        2 => self.pen.attrs.0 |= Attrs::DOUBLE_UL,
                        3 => self.pen.attrs.0 |= Attrs::CURLY_UL,
                        4 => self.pen.attrs.0 |= Attrs::DOTTED_UL,
                        5 => self.pen.attrs.0 |= Attrs::DASHED_UL,
                        _ => self.pen.attrs.0 |= Attrs::UNDERLINE,
                    }
                }
                5 | 6 => self.pen.attrs.set(Attrs::BLINK, true),
                7 => self.pen.attrs.set(Attrs::INVERSE, true),
                8 => self.pen.attrs.set(Attrs::HIDDEN, true),
                9 => self.pen.attrs.set(Attrs::STRIKE, true),
                21 => {
                    self.pen.attrs.0 &= !Attrs::ANY_UNDERLINE;
                    self.pen.attrs.0 |= Attrs::DOUBLE_UL;
                }
                22 => {
                    self.pen.attrs.set(Attrs::BOLD, false);
                    self.pen.attrs.set(Attrs::DIM, false);
                }
                23 => self.pen.attrs.set(Attrs::ITALIC, false),
                24 => self.pen.attrs.0 &= !Attrs::ANY_UNDERLINE,
                25 => self.pen.attrs.set(Attrs::BLINK, false),
                27 => self.pen.attrs.set(Attrs::INVERSE, false),
                28 => self.pen.attrs.set(Attrs::HIDDEN, false),
                29 => self.pen.attrs.set(Attrs::STRIKE, false),
                30..=37 => self.pen.fg = Color::Indexed((p - 30) as u8),
                38 | 48 | 58 => {
                    let (color, used) = parse_extended_color(params, i);
                    if let Some(c) = color {
                        match p {
                            38 => self.pen.fg = c,
                            48 => self.pen.bg = c,
                            _ => self.pen.ul = c,
                        }
                    }
                    i += used;
                }
                39 => self.pen.fg = Color::Default,
                40..=47 => self.pen.bg = Color::Indexed((p - 40) as u8),
                49 => self.pen.bg = Color::Default,
                53 => self.pen.attrs.set(Attrs::OVERLINE, true),
                55 => self.pen.attrs.set(Attrs::OVERLINE, false),
                59 => self.pen.ul = Color::Default,
                90..=97 => self.pen.fg = Color::Indexed((p - 90 + 8) as u8),
                100..=107 => self.pen.bg = Color::Indexed((p - 100 + 8) as u8),
                _ => {}
            }
            i += 1;
        }
    }

    // ---------------------------------------------------------------- modes

    fn mode_get(&self, private: bool, mode: u32) -> Option<bool> {
        let m = &self.modes;
        Some(if private {
            match mode {
                1 => m.app_cursor,
                5 => m.reverse_video,
                6 => m.origin,
                7 => m.autowrap,
                12 => m.cursor_blink,
                25 => m.cursor_visible,
                45 => m.reverse_wrap,
                47 | 1047 | 1049 => self.in_alt,
                9 | 1000 => m.mouse == MouseMode::Click,
                1002 => m.mouse == MouseMode::Drag,
                1003 => m.mouse == MouseMode::Motion,
                1004 => m.focus_events,
                1005 => m.mouse_enc == MouseEncoding::Utf8,
                1006 => m.mouse_enc == MouseEncoding::Sgr,
                1007 => m.alt_scroll,
                2004 => m.bracketed_paste,
                2026 => m.sync_output,
                _ => return None,
            }
        } else {
            match mode {
                4 => m.insert,
                20 => m.linefeed_newline,
                _ => return None,
            }
        })
    }

    fn mode_set(&mut self, private: bool, mode: u32, on: bool) {
        if private {
            match mode {
                1 => self.modes.app_cursor = on,
                3 => {
                    // DECCOLM: we don't resize, but it clears the screen and homes the cursor.
                    self.erase_rows(0, self.rows);
                    self.top = 0;
                    self.bottom = self.rows - 1;
                    self.move_to(0, 0);
                }
                5 => self.modes.reverse_video = on,
                6 => {
                    self.modes.origin = on;
                    self.move_to(0, 0);
                }
                7 => self.modes.autowrap = on,
                12 => self.modes.cursor_blink = on,
                25 => self.modes.cursor_visible = on,
                45 => self.modes.reverse_wrap = on,
                47 | 1047 => {
                    if on {
                        self.enter_alt(false, true)
                    } else {
                        self.leave_alt(false)
                    }
                }
                1048 => {
                    if on {
                        self.save_cursor()
                    } else {
                        self.restore_cursor()
                    }
                }
                1049 => {
                    if on {
                        self.enter_alt(true, true)
                    } else {
                        self.leave_alt(true)
                    }
                }
                9 | 1000 => self.modes.mouse = if on { MouseMode::Click } else { MouseMode::None },
                1002 => self.modes.mouse = if on { MouseMode::Drag } else { MouseMode::None },
                1003 => self.modes.mouse = if on { MouseMode::Motion } else { MouseMode::None },
                1004 => self.modes.focus_events = on,
                1005 => self.modes.mouse_enc = if on { MouseEncoding::Utf8 } else { MouseEncoding::X10 },
                1006 => self.modes.mouse_enc = if on { MouseEncoding::Sgr } else { MouseEncoding::X10 },
                1007 => self.modes.alt_scroll = on,
                2004 => self.modes.bracketed_paste = on,
                2026 => self.modes.sync_output = on,
                _ => {}
            }
        } else {
            match mode {
                4 => self.modes.insert = on,
                20 => self.modes.linefeed_newline = on,
                _ => {}
            }
        }
    }

    fn report_mode(&mut self, private: bool, mode: u32) {
        let v = match self.mode_get(private, mode) {
            Some(true) => 1,
            Some(false) => 2,
            None => 0,
        };
        let s = format!("\x1b[{}{};{}$y", if private { "?" } else { "" }, mode, v);
        self.reply(&s);
    }

    fn soft_reset(&mut self) {
        self.modes = Modes::default();
        self.pen = Style::default();
        self.top = 0;
        self.bottom = self.rows - 1;
        self.charsets = [Charset::Ascii; 2];
        self.gl = 0;
        self.cur_link = 0;
        self.cursor_shape = self.default_cursor.0;
        self.modes.cursor_blink = self.default_cursor.1;
        self.saved_main = None;
        self.saved_alt = None;
    }

    // ---------------------------------------------------------------- OSC

    fn osc_dispatch(&mut self, parts: &[&[u8]], bell: bool) {
        let cmd = match parts.first().and_then(|p| std::str::from_utf8(p).ok()).and_then(|s| s.parse::<u32>().ok()) {
            Some(c) => c,
            None => return,
        };
        let rest = parts.get(1).map(|p| String::from_utf8_lossy(p).into_owned()).unwrap_or_default();
        let st = if bell { "\x07" } else { "\x1b\\" };
        match cmd {
            0 | 2 => {
                self.title = rest;
                self.title_changed = true;
            }
            1 => self.icon_title = rest,
            4 => {
                let mut it = rest.split(';');
                while let (Some(idx), Some(spec)) = (it.next(), it.next()) {
                    let Ok(i) = idx.parse::<usize>() else { continue };
                    if i > 255 {
                        continue;
                    }
                    if spec == "?" {
                        let c = self.palette.indexed(i as u8);
                        let s = format!("\x1b]4;{};{}{}", i, format_x11_color(c), st);
                        self.reply(&s);
                    } else if let Some(c) = parse_x11_color(spec) {
                        self.palette.overrides[i] = Some(c);
                    }
                }
            }
            104 => {
                if rest.is_empty() {
                    self.palette.overrides.iter_mut().for_each(|o| *o = None);
                } else {
                    for p in rest.split(';') {
                        if let Ok(i) = p.parse::<usize>() {
                            if i < 256 {
                                self.palette.overrides[i] = None;
                            }
                        }
                    }
                }
            }
            7 => {
                // file://host/path
                let path = rest.strip_prefix("file://").map(|r| {
                    let r = r.find('/').map(|i| &r[i..]).unwrap_or(r);
                    percent_decode(r)
                });
                self.cwd = path.map(|p| {
                    // Windows: /C:/Users -> C:/Users
                    let b = p.as_bytes();
                    if b.len() > 2 && b[0] == b'/' && b[2] == b':' {
                        p[1..].to_string()
                    } else {
                        p
                    }
                });
            }
            8 => {
                // params;uri
                let (params, uri) = rest.split_once(';').unwrap_or(("", ""));
                let id = params.split(':').find_map(|kv| kv.strip_prefix("id=")).unwrap_or("");
                self.set_link(id, uri);
            }
            9 => {
                // ConEmu extensions: 9;4;state;value (progress), 9;9;cwd, else a notification.
                let mut it = rest.splitn(3, ';');
                match it.next() {
                    Some("4") => {
                        let state = it.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
                        let val = it.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0).min(100) as u8;
                        self.progress = match state {
                            1 => (ProgressState::Normal, val),
                            2 => (ProgressState::Error, val),
                            3 => (ProgressState::Indeterminate, 0),
                            4 => (ProgressState::Warning, val),
                            _ => (ProgressState::None, 0),
                        };
                    }
                    Some("9") => {
                        let p = it.next().unwrap_or("").trim_matches('"');
                        if !p.is_empty() {
                            self.cwd = Some(p.replace('\\', "/"));
                        }
                    }
                    Some(_) => {
                        self.notification = Some((String::new(), rest.clone()));
                    }
                    None => {}
                }
            }
            777 => {
                // notify;title;body
                let mut it = rest.splitn(3, ';');
                if it.next() == Some("notify") {
                    let title = it.next().unwrap_or("").to_string();
                    let body = it.next().unwrap_or("").to_string();
                    self.notification = Some((title, body));
                }
            }
            10..=12 => {
                // Dynamic colours; may chain (10;fg;bg).
                let mut idx = cmd;
                for spec in rest.split(';') {
                    if spec == "?" {
                        let c = match idx {
                            10 => self.palette.default_fg(),
                            11 => self.palette.default_bg(),
                            _ => self.palette.cursor(),
                        };
                        let s = format!("\x1b]{};{}{}", idx, format_x11_color(c), st);
                        self.reply(&s);
                    } else if let Some(c) = parse_x11_color(spec) {
                        match idx {
                            10 => self.palette.fg_override = Some(c),
                            11 => self.palette.bg_override = Some(c),
                            _ => self.palette.cursor_override = Some(c),
                        }
                    }
                    idx += 1;
                    if idx > 12 {
                        break;
                    }
                }
            }
            110 => self.palette.fg_override = None,
            111 => self.palette.bg_override = None,
            112 => self.palette.cursor_override = None,
            52 => {
                // 52;c;base64 — set only (letting apps *read* the clipboard is a data-exfil risk).
                if let Some((_, data)) = rest.split_once(';') {
                    if data != "?" {
                        if let Some(bytes) = base64_decode(data) {
                            self.clipboard_set = Some(bytes);
                        }
                    }
                }
            }
            133 => {
                let mut it = rest.split(';');
                match it.next() {
                    Some("A") => self.mark(MarkKind::PromptStart),
                    Some("B") => self.mark(MarkKind::CommandStart),
                    Some("C") => self.mark(MarkKind::OutputStart),
                    Some("D") => {
                        let code = it.next().and_then(|s| s.parse::<i32>().ok());
                        self.mark(MarkKind::CommandEnd(code))
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn parse_extended_color(params: &Params, i: usize) -> (Option<Color>, usize) {
    let g = params.group(i);
    if g.len() > 1 {
        // Colon form: 38:5:n  38:2:[cs]:r:g:b
        return match g.get(1) {
            Some(5) => (g.get(2).map(|&n| Color::Indexed(n.min(255) as u8)), 0),
            Some(2) => {
                let v = &g[2..];
                let rgb = if v.len() >= 4 {
                    &v[1..4]
                } else if v.len() == 3 {
                    &v[0..3]
                } else {
                    return (None, 0);
                };
                (Some(Color::Rgb(rgb[0].min(255) as u8, rgb[1].min(255) as u8, rgb[2].min(255) as u8)), 0)
            }
            _ => (None, 0),
        };
    }
    // Semicolon form.
    match params.get(i + 1, u32::MAX) {
        5 => {
            let n = params.get(i + 2, 0);
            (Some(Color::Indexed(n.min(255) as u8)), 2)
        }
        2 => {
            let r = params.get(i + 2, 0).min(255) as u8;
            let g = params.get(i + 3, 0).min(255) as u8;
            let b = params.get(i + 4, 0).min(255) as u8;
            (Some(Color::Rgb(r, g, b)), 4)
        }
        _ => (None, 0),
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() + 1 && i + 3 <= b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

impl Perform for Terminal {
    fn apc(&mut self, data: &[u8]) {
        if let Some(rest) = data.strip_prefix(b"G") {
            self.kitty_command(rest);
        }
    }

    fn dcs(&mut self, _params: &Params, intermediates: &[u8], action: char, data: &[u8]) {
        if action == 'q' && intermediates.is_empty() {
            self.place_sixel(data);
        }
    }

    fn print(&mut self, c: char) {
        self.put_char(c);
    }

    fn execute(&mut self, b: u8) {
        match b {
            0x07 => self.bell = true,
            0x08 => {
                if self.cx > 0 {
                    self.cx -= 1;
                } else if self.modes.reverse_wrap && self.cy > 0 {
                    self.cy -= 1;
                    self.cx = self.cols - 1;
                }
                self.pending_wrap = false;
            }
            0x09 => {
                self.cx = self.next_tab(self.cx);
                self.pending_wrap = false;
            }
            0x0A..=0x0C => {
                self.linefeed();
                if self.modes.linefeed_newline {
                    self.carriage_return();
                }
            }
            0x0D => self.carriage_return(),
            0x0E => self.gl = 1,
            0x0F => self.gl = 0,
            _ => {}
        }
    }

    fn esc(&mut self, inter: &[u8], b: u8) {
        match (inter, b) {
            ([], b'7') => self.save_cursor(),
            ([], b'8') => self.restore_cursor(),
            ([], b'D') => self.linefeed(),
            ([], b'E') => {
                self.linefeed();
                self.carriage_return();
            }
            ([], b'H') => {
                if self.cx < self.tabs.len() {
                    self.tabs[self.cx] = true;
                }
            }
            ([], b'M') => self.reverse_index(),
            ([], b'c') => self.full_reset(),
            ([], b'=') => self.modes.app_keypad = true,
            ([], b'>') => self.modes.app_keypad = false,
            ([b'('], c) | ([b')'], c) => {
                let slot = if inter[0] == b'(' { 0 } else { 1 };
                self.charsets[slot] = if c == b'0' { Charset::DecGraphics } else { Charset::Ascii };
            }
            ([b'#'], b'8') => {
                // DECALN
                for y in 0..self.rows {
                    let row = self.grid_mut().row_mut(y);
                    for c in row.cells.iter_mut() {
                        *c = Cell { ch: 'E', ..Cell::default() };
                    }
                }
            }
            _ => {}
        }
    }

    fn csi(&mut self, p: &Params, inter: &[u8], private: u8, action: char) {
        let n1 = |i: usize| p.get_nz(i, 1) as usize;
        let q = private == b'?';
        match (private, inter, action) {
            (0, [], '@') => {
                let n = n1(0).min(self.cols - self.cx);
                self.break_wide_at(self.cy, self.cx);
                let blank = self.blank();
                let (cx, cy) = (self.cx, self.cy);
                let row = self.grid_mut().row_mut(cy);
                for _ in 0..n {
                    row.cells.pop();
                    row.cells.insert(cx, blank);
                }
                self.pending_wrap = false;
            }
            (0, [], 'A') | (0, [], 'k') => {
                let n = n1(0);
                let min = if self.cy >= self.top { self.top } else { 0 };
                self.cy = self.cy.saturating_sub(n).max(min);
                self.pending_wrap = false;
            }
            (0, [], 'B') | (0, [], 'e') => {
                let n = n1(0);
                let max = if self.cy <= self.bottom { self.bottom } else { self.rows - 1 };
                self.cy = (self.cy + n).min(max);
                self.pending_wrap = false;
            }
            (0, [], 'C') | (0, [], 'a') => {
                self.cx = (self.cx + n1(0)).min(self.cols - 1);
                self.pending_wrap = false;
            }
            (0, [], 'D') => {
                self.cx = self.cx.saturating_sub(n1(0));
                self.pending_wrap = false;
            }
            (0, [], 'E') => {
                self.cy = (self.cy + n1(0)).min(self.bottom.max(self.cy));
                self.carriage_return();
            }
            (0, [], 'F') => {
                self.cy = self.cy.saturating_sub(n1(0)).max(self.top.min(self.cy));
                self.carriage_return();
            }
            (0, [], 'G') | (0, [], '`') => {
                self.cx = (n1(0) - 1).min(self.cols - 1);
                self.pending_wrap = false;
            }
            (0, [], 'H') | (0, [], 'f') => self.move_to(n1(0) - 1, n1(1) - 1),
            (0, [], 'I') => {
                for _ in 0..n1(0) {
                    self.cx = self.next_tab(self.cx);
                }
                self.pending_wrap = false;
            }
            (0, [], 'Z') => {
                for _ in 0..n1(0) {
                    self.cx = self.prev_tab(self.cx);
                }
                self.pending_wrap = false;
            }
            (0 | b'?', [], 'J') => {
                let (cx, cy, rows, cols) = (self.cx, self.cy, self.rows, self.cols);
                match p.get(0, 0) {
                    0 => {
                        self.erase_cells(cy, cx, cols);
                        self.erase_rows(cy + 1, rows);
                    }
                    1 => {
                        self.erase_rows(0, cy);
                        self.erase_cells(cy, 0, cx + 1);
                    }
                    2 => self.erase_rows(0, rows),
                    3 if !self.in_alt => {
                        self.images.retain(|i| i.alt);
                        self.main.clear_scrollback();
                        self.collect_tables();
                        self.display_offset = 0;
                    }
                    _ => {}
                }
                self.pending_wrap = false;
            }
            (0 | b'?', [], 'K') => {
                let (cx, cy, cols) = (self.cx, self.cy, self.cols);
                match p.get(0, 0) {
                    0 => self.erase_cells(cy, cx, cols),
                    1 => self.erase_cells(cy, 0, cx + 1),
                    2 => self.erase_cells(cy, 0, cols),
                    _ => {}
                }
                self.pending_wrap = false;
            }
            (0, [], 'L') => {
                if self.cy >= self.top && self.cy <= self.bottom {
                    let blank = self.blank();
                    let (cy, bottom) = (self.cy, self.bottom);
                    self.grid_mut().scroll_down(cy, bottom, n1(0), blank);
                    self.carriage_return();
                }
            }
            (0, [], 'M') => {
                if self.cy >= self.top && self.cy <= self.bottom {
                    let blank = self.blank();
                    let (cy, bottom) = (self.cy, self.bottom);
                    self.grid_mut().scroll_up(cy, bottom, n1(0), blank, false);
                    self.carriage_return();
                }
            }
            (0, [], 'P') => {
                let n = n1(0).min(self.cols - self.cx);
                self.break_wide_at(self.cy, self.cx);
                if self.cx + n < self.cols {
                    self.break_wide_at(self.cy, self.cx + n);
                }
                let blank = self.blank();
                let (cx, cy) = (self.cx, self.cy);
                let row = self.grid_mut().row_mut(cy);
                for _ in 0..n {
                    row.cells.remove(cx);
                    row.cells.push(blank);
                }
                self.pending_wrap = false;
            }
            (0, [], 'S') => self.scroll_up_region(n1(0)),
            (0, [], 'T') => self.scroll_down_region(n1(0)),
            (0, [], 'X') => {
                let n = n1(0);
                self.erase_cells(self.cy, self.cx, (self.cx + n).min(self.cols));
                self.pending_wrap = false;
            }
            (0, [], 'b') => {
                if let Some(c) = self.last_char {
                    for _ in 0..n1(0).min(65535) {
                        self.put_char(c);
                    }
                }
            }
            (0, [], 'd') => {
                let r = n1(0) - 1;
                let (rmin, rmax) = if self.modes.origin { (self.top, self.bottom) } else { (0, self.rows - 1) };
                let r = if self.modes.origin { r + self.top } else { r };
                self.cy = r.clamp(rmin, rmax);
                self.pending_wrap = false;
            }
            (0, [], 'g') => match p.get(0, 0) {
                0 => {
                    if self.cx < self.tabs.len() {
                        self.tabs[self.cx] = false;
                    }
                }
                3 => self.tabs.iter_mut().for_each(|t| *t = false),
                _ => {}
            },
            (0 | b'?', [], 'h') | (0 | b'?', [], 'l') => {
                let on = action == 'h';
                for g in p.iter() {
                    if let Some(&m) = g.first() {
                        self.mode_set(q, m, on);
                    }
                }
            }
            (0, [], 'm') => self.sgr(p),
            (0, [], 'n') => match p.get(0, 0) {
                5 => self.reply("\x1b[0n"),
                6 => {
                    let y = if self.modes.origin { self.cy - self.top } else { self.cy } + 1;
                    let s = format!("\x1b[{};{}R", y, self.cx + 1);
                    self.reply(&s);
                }
                _ => {}
            },
            (b'?', [], 'n') => {
                if p.get(0, 0) == 6 {
                    let y = if self.modes.origin { self.cy - self.top } else { self.cy } + 1;
                    let s = format!("\x1b[?{};{}R", y, self.cx + 1);
                    self.reply(&s);
                }
            }
            (0, [], 'c') => {
                if p.get(0, 0) == 0 {
                    self.reply("\x1b[?61;6;7;14;21;22;28;32;42c");
                }
            }
            (b'>', [], 'c') => self.reply("\x1b[>0;10;1c"),
            (b'=', [], 'c') => self.reply("\x1bP!|00000000\x1b\\"),
            (b'>', [], 'q') => self.reply("\x1bP>|wt-rs 0.1.0\x1b\\"),
            (0 | b'?', [b'$'], 'p') => {
                let mode = p.get(0, 0);
                self.report_mode(q, mode);
            }
            (0, [b' '], 'q') => {
                let (shape, blink) = match p.get(0, 0) {
                    0 => self.default_cursor,
                    1 => (CursorShape::Block, true),
                    2 => (CursorShape::Block, false),
                    3 => (CursorShape::Underline, true),
                    4 => (CursorShape::Underline, false),
                    5 => (CursorShape::Bar, true),
                    6 => (CursorShape::Bar, false),
                    _ => return,
                };
                self.cursor_shape = shape;
                self.modes.cursor_blink = blink;
            }
            (0, [], 'r') => {
                let top = n1(0) - 1;
                let bottom = p.get_nz(1, self.rows as u32) as usize - 1;
                if top < bottom && bottom < self.rows {
                    self.top = top;
                    self.bottom = bottom;
                    self.move_to(0, 0);
                }
            }
            (0, [], 's') => self.save_cursor(),
            (0, [], 'u') => self.restore_cursor(),
            (b'?', [], 's') => {
                for g in p.iter() {
                    if let Some(&m) = g.first() {
                        if let Some(v) = self.mode_get(true, m) {
                            self.saved_modes.insert(m, v);
                        }
                    }
                }
            }
            (b'?', [], 'r') => {
                for g in p.iter() {
                    if let Some(&m) = g.first() {
                        if let Some(&v) = self.saved_modes.get(&m) {
                            self.mode_set(true, m, v);
                        }
                    }
                }
            }
            (0, [], 't') => match p.get(0, 0) {
                14 => {
                    let s = format!("\x1b[4;{};{}t", self.rows * 16, self.cols * 8);
                    self.reply(&s);
                }
                16 => self.reply("\x1b[6;16;8t"),
                18 => {
                    let s = format!("\x1b[8;{};{}t", self.rows, self.cols);
                    self.reply(&s);
                }
                _ => {}
            },
            (0, [b'!'], 'p') => self.soft_reset(),
            _ => {}
        }
    }

    fn osc(&mut self, params: &[&[u8]], bell_terminated: bool) {
        self.osc_dispatch(params, bell_terminated);
    }
}

pub type OutputRelay = Box<dyn Fn(&[u8], bool) + Send + Sync>;
