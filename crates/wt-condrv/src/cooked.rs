//! Line-buffered ("cooked") console reads: a port of OpenConsole's `COOKED_READ_DATA`
//! (src/host/readDataCooked.cpp, MIT).
//!
//! The editor owns the edit buffer and a *layout* of it. Whenever the buffer changed it lays
//! the text out from the prompt origin, works out what is different on screen and emits one
//! VT string that repaints exactly that, so wrapped lines, wide characters, tabs, control
//! characters (`^X`), shrinking lines and a prompt sitting at the bottom of the screen all
//! come out the way conhost draws them. The F-key popups are drawn the same way.

use crate::alias::Aliases;
use crate::history::CommandHistory;
use crate::input::*;
use crate::server::sgr_for_attr;
use std::collections::VecDeque;
use unicode_width::UnicodeWidthChar;

/// The screen the editor draws on.
pub trait Screen {
    /// Viewport size in cells.
    fn size(&self) -> (i32, i32);
    /// Cursor position within the viewport (x clamped to the last column).
    fn cursor(&self) -> (i32, i32);
    /// True when the cursor waits past the last column for the next character to wrap.
    fn pending_wrap(&self) -> bool {
        false
    }
    /// Feed VT output to the screen.
    fn write(&self, s: &str);
    /// The character, legacy attribute and the exact SGR sequence of a cell.
    fn read_cell(&self, x: i32, y: i32) -> (u16, u16, String);
}

const COMMAND_NUMBER_MAX: usize = 5;
const WORD_DELIMITERS: &[u16] = &[
    b'\\' as u16,
    b'+' as u16,
    b'!' as u16,
    b':' as u16,
    b'=' as u16,
    b'/' as u16,
    b'.' as u16,
    b'<' as u16,
    b'>' as u16,
    b';' as u16,
    b'|' as u16,
    b'&' as u16,
];

const LEFT_ALT_PRESSED: u32 = 0x0002;
const RIGHT_ALT_PRESSED: u32 = 0x0001;
const LEFT_CTRL_PRESSED: u32 = 0x0008;
const RIGHT_CTRL_PRESSED: u32 = 0x0004;
const SHIFT_PRESSED: u32 = 0x0010;

const VK_F1_: u16 = 0x70;
const VK_F2_: u16 = 0x71;
const VK_F3_: u16 = 0x72;
const VK_F4_: u16 = 0x73;
const VK_F5_: u16 = 0x74;
const VK_F6_: u16 = 0x75;
const VK_F7_: u16 = 0x76;
const VK_F8_: u16 = 0x77;
const VK_F9_: u16 = 0x78;
const VK_F10_: u16 = 0x79;

const CR: u16 = 13;
const LF: u16 = 10;
const BS: u16 = 8;
/// What Ctrl+Backspace arrives as.
const EXTKEY_ERASE_PREV_WORD: u16 = 0x7f;

fn delimiter_class(c: u16) -> u8 {
    if c == b' ' as u16 {
        1
    } else if WORD_DELIMITERS.contains(&c) {
        2
    } else {
        0
    }
}

fn u16s(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn units_to_string(v: &[u16]) -> String {
    String::from_utf16_lossy(v)
}

// ------------------------------------------------------------------ text helpers

/// Width in columns of the char starting at `i` and how many UTF-16 units it takes.
fn char_at(text: &[u16], i: usize) -> (char, usize) {
    let u = text[i];
    if (0xD800..0xDC00).contains(&u) && i + 1 < text.len() && (0xDC00..0xE000).contains(&text[i + 1]) {
        let c = 0x10000 + (((u as u32) - 0xD800) << 10) + (text[i + 1] as u32 - 0xDC00);
        (char::from_u32(c).unwrap_or('\u{FFFD}'), 2)
    } else {
        (char::from_u32(u as u32).unwrap_or('\u{FFFD}'), 1)
    }
}

pub(crate) fn cols_of(c: char) -> i32 {
    c.width().unwrap_or(0) as i32
}

/// How many leading units of `text` fit into `limit` columns, and the columns they use.
/// Zero-width characters stay attached to the glyph before them.
fn fit_text_into_columns(text: &[u16], limit: i32) -> (usize, i32) {
    let mut i = 0;
    let mut cols = 0;
    while i < text.len() {
        let (c, n) = char_at(text, i);
        let w = cols_of(c);
        if w > 0 && cols + w > limit {
            break;
        }
        cols += w;
        i += n;
    }
    (i, cols)
}

fn grapheme_next(text: &[u16], pos: usize) -> usize {
    if pos >= text.len() {
        return text.len();
    }
    let (_, n) = char_at(text, pos);
    let mut p = pos + n;
    while p < text.len() {
        let (c, n) = char_at(text, p);
        if cols_of(c) != 0 || c == '\u{0}' {
            break;
        }
        p += n;
    }
    p
}

fn grapheme_prev(text: &[u16], pos: usize) -> usize {
    let mut p = pos.min(text.len());
    if p == 0 {
        return 0;
    }
    loop {
        p -= 1;
        if p > 0 && (0xDC00..0xE000).contains(&text[p]) && (0xD800..0xDC00).contains(&text[p - 1]) {
            p -= 1;
        }
        let (c, _) = char_at(text, p);
        if p == 0 || cols_of(c) != 0 {
            return p;
        }
    }
}

fn word_prev(chars: &[u16], mut position: usize) -> usize {
    if position != 0 {
        position -= 1;
        while position != 0 && chars[position] == b' ' as u16 {
            position -= 1;
        }
        let dc = delimiter_class(chars[position]);
        while position != 0 && delimiter_class(chars[position - 1]) == dc {
            position -= 1;
        }
    }
    position
}

fn word_next(chars: &[u16], mut position: usize) -> usize {
    if position < chars.len() {
        position += 1;
        let dc = delimiter_class(chars[position - 1]);
        while position != chars.len() && dc == delimiter_class(chars[position]) {
            position += 1;
        }
        while position != chars.len() && chars[position] == b' ' as u16 {
            position += 1;
        }
    }
    position
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct LayoutResult {
    offset: usize,
    column: i32,
}

/// Lay `input[input_offset..]` out into one row that already holds `column_begin` columns.
/// Control characters become `^X`, tabs become spaces up to the next multiple of 8.
fn layout_line(output: &mut Vec<u16>, input: &[u16], input_offset: usize, column_begin: i32, column_limit: i32) -> LayoutResult {
    let mut it = input_offset.min(input.len());
    let mut column = column_begin.min(column_limit);

    'outer: while it != input.len() && column < column_limit {
        let next_ctrl = (it..input.len()).find(|&i| input[i] < b' ' as u16).unwrap_or(input.len());
        if it != next_ctrl {
            let text = &input[it..next_ctrl];
            let (len, cols) = fit_text_into_columns(text, column_limit - column);
            if len == 0 {
                // A 1-column terminal can never fit a wide glyph: skip it to avoid looping forever.
                it += grapheme_next(text, 0);
                break;
            }
            output.extend_from_slice(&text[..len]);
            column += cols;
            it += len;
            if it != next_ctrl {
                // Only a wide glyph that didn't fit is left: report the row as full, but don't pad
                // it. The terminal pads when the glyph is printed on the preceding line.
                column = column_limit;
                break;
            }
            if column >= column_limit {
                break;
            }
        }

        let next_plain = (it..input.len()).find(|&i| input[i] >= b' ' as u16).unwrap_or(input.len());
        while it != next_plain {
            let wch = input[it];
            let mut buf = [0u16; 8];
            let len: i32;
            if wch == 9 {
                let remaining = column_limit - column;
                len = (8 - (column & 7)).min(remaining);
                for b in buf.iter_mut().take(len as usize) {
                    *b = b' ' as u16;
                }
            } else {
                buf[0] = b'^' as u16;
                buf[1] = wch + b'@' as u16;
                len = 2;
            }
            if column + len > column_limit {
                // "^A" isn't a wide glyph, so the padding has to be written explicitly.
                output.extend(std::iter::repeat_n(b' ' as u16, (column_limit - column) as usize));
                column = column_limit;
                break 'outer;
            }
            output.extend_from_slice(&buf[..len as usize]);
            column += len;
            it += 1;
            if column >= column_limit {
                break 'outer;
            }
        }
    }
    LayoutResult { offset: it, column }
}

// ------------------------------------------------------------------ popups

const POPUP_ATTR: u16 = 0xF5; // conhost's default popup colours
const POPUP_ATTR_INVERTED: u16 = POPUP_ATTR | 0x4000;
/// Room kept for typing in the "Enter command number:" popup.
const MINIMUM_COMMAND_PROMPT_SIZE: i32 = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
enum PopupKind {
    CopyToChar,
    CopyFromChar,
    CommandNumber,
    CommandList,
}

#[derive(Clone, Debug)]
struct SavedCell {
    ch: u16,
    trailing: bool,
    sgr: String,
}

/// A boxed popup (F2, F4, F7, F9). It owns a rectangle of the screen; what was underneath is
/// kept so that closing the popup puts it back, like conhost does.
#[derive(Clone, Debug)]
struct Popup {
    kind: PopupKind,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    saved: Vec<SavedCell>,
    saved_width: i32,
    /// Digits typed into the "command number" popup.
    input: Vec<u16>,
    /// Command list: selected command and the index shown on the last row.
    current: i32,
    bottom_index: i32,
}

impl Popup {
    fn width(&self) -> i32 {
        self.right - self.left - 1
    }
    fn height(&self) -> i32 {
        self.bottom - self.top - 1
    }
    /// The cursor position conhost parks inside the popup.
    fn cursor_position(&self) -> (i32, i32) {
        (self.right - MINIMUM_COMMAND_PROMPT_SIZE, self.top + 1)
    }
}

fn cup(out: &mut String, x: i32, y: i32) {
    out.push_str(&format!("\x1b[{};{}H", y + 1, x + 1));
}

#[derive(Clone, Debug, Default)]
struct Line {
    text: Vec<u16>,
    dirty_beg_offset: usize,
    dirty_beg_column: i32,
    columns: i32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Accumulating,
    DoneWithCarriageReturn,
    DoneWithWakeupMask,
}

/// What a finished read hands back.
#[derive(Debug, Clone)]
pub struct Finished {
    /// The text for the client: the line plus its line ending, or the alias expansion
    /// (every line CR LF terminated), or the text up to a wakeup character.
    pub text: Vec<u16>,
    /// More than one means the text holds several lines that must be delivered one per read.
    pub line_count: usize,
    pub control_key_state: u32,
}

/// Per-call settings and shared state the editor needs.
pub struct Ctx<'a> {
    pub screen: &'a dyn Screen,
    pub history: Option<&'a mut CommandHistory>,
    pub aliases: &'a mut Aliases,
    pub exe: &'a str,
    pub echo: bool,
    pub processed: bool,
    pub vt_input: bool,
    pub no_dup: bool,
}

/// Classified input of the cooked loop.
enum Item {
    Char(u16),
    Vkey(u16),
}

fn is_popup_key(vk: u16, state: u32) -> bool {
    if state & (RIGHT_ALT_PRESSED | LEFT_ALT_PRESSED | RIGHT_CTRL_PRESSED | LEFT_CTRL_PRESSED) != 0 {
        return false;
    }
    matches!(
        vk,
        VK_ESCAPE
            | VK_PRIOR
            | VK_NEXT
            | VK_END
            | VK_HOME
            | VK_LEFT
            | VK_UP
            | VK_RIGHT
            | VK_DOWN
            | VK_F2_
            | VK_F4_
            | VK_F7_
            | VK_F9_
            | VK_DELETE
    )
}

fn is_editing_key(vk: u16, state: u32) -> bool {
    if state & (RIGHT_ALT_PRESSED | LEFT_ALT_PRESSED | RIGHT_CTRL_PRESSED | LEFT_CTRL_PRESSED) == 0
        && matches!(
            vk,
            VK_ESCAPE
                | VK_PRIOR
                | VK_NEXT
                | VK_END
                | VK_HOME
                | VK_LEFT
                | VK_UP
                | VK_RIGHT
                | VK_DOWN
                | VK_INSERT
                | VK_DELETE
                | VK_F1_
                | VK_F2_
                | VK_F3_
                | VK_F4_
                | VK_F5_
                | VK_F6_
                | VK_F7_
                | VK_F8_
                | VK_F9_
        )
    {
        return true;
    }
    if state & (RIGHT_CTRL_PRESSED | LEFT_CTRL_PRESSED) != 0 && matches!(vk, VK_END | VK_HOME | VK_LEFT | VK_RIGHT) {
        return true;
    }
    if state & (RIGHT_ALT_PRESSED | LEFT_ALT_PRESSED) != 0 && matches!(vk, VK_F7_ | VK_F10_) {
        return true;
    }
    false
}

/// conhost's `GetChar`: turn one input record into a character or an editing key.
fn classify(r: &Rec, popup: bool, vt_input: bool) -> Option<(Item, u32)> {
    if r.event_type() != KEY_EVENT || !r.is_key_down() {
        return None;
    }
    let (vk, ch, state) = (r.vk(), r.ch(), r.state());
    let edit_key = if popup { is_popup_key(vk, state) } else { is_editing_key(vk, state) };
    if ch != 0 && !edit_key && (vt_input || (vk != VK_ESCAPE && ch != LF)) {
        return Some((Item::Char(ch), state));
    }
    if edit_key {
        return Some((Item::Vkey(vk), state));
    }
    None
}

/// An in-progress cooked read.
pub struct CookedRead {
    buffer: Vec<u16>,
    cursor: usize,
    dirty_beg: usize,
    dirty: bool,
    insert_mode: bool,
    ctrl_wakeup: u32,
    state: State,
    control_key_state: u32,

    origin: Option<(i32, i32)>,
    pager_prompt_end: (i32, i32),
    pager_content_top: i32,
    pager_height: i32,
    clear_pending: bool,
    redraw_pending: bool,
    popups: Vec<Popup>,
    /// Where the cursor was before a popup took it (after the last repaint).
    cursor_screen: (i32, i32),
}

impl CookedRead {
    /// Start a read. `initial` is text the client says it already put on screen right before the
    /// cursor (cmd.exe does this after Tab completion); the origin is searched for it.
    pub fn new(initial: &[u16], screen: &dyn Screen, ctrl_wakeup: u32, insert_mode: bool) -> CookedRead {
        let mut r = CookedRead {
            buffer: Vec::new(),
            cursor: 0,
            dirty_beg: 0,
            dirty: false,
            insert_mode,
            ctrl_wakeup,
            state: State::Accumulating,
            control_key_state: 0,
            origin: None,
            pager_prompt_end: (0, 0),
            pager_content_top: 0,
            pager_height: 0,
            clear_pending: false,
            redraw_pending: false,
            popups: Vec::new(),
            cursor_screen: (0, 0),
        };
        if initial.is_empty() {
            return r;
        }
        let (w, h) = screen.size();
        let cursor_pos = Self::viewport_cursor(screen);
        let column_remainder = (initial.len() as i32) % w.max(1);
        let best_guess = (cursor_pos.0 - column_remainder + w) % w.max(1);

        let mut best_distance = i32::MAX;
        let mut best_begin = 0;
        let mut best_newlines = 0;
        let attempts = 2 * w;
        let mut line = Vec::new();
        for i in 0..=attempts {
            // offsets 0, -1, +1, -2, +2 ... around the guess (see the bit trick in conhost)
            let offset = ((i >> 1) ^ ((i & 1) - 1)) + 1;
            let column_begin = best_guess + offset;
            if column_begin < 0 || column_begin >= w {
                continue;
            }
            let mut newlines = 0;
            let mut res = LayoutResult { offset: 0, column: column_begin };
            let mut beg = 0;
            while beg < initial.len() {
                line.clear();
                res = layout_line(&mut line, initial, beg, res.column, w);
                beg = res.offset;
                if res.column >= w {
                    res.column = 0;
                    newlines += 1;
                }
            }
            let distance = (res.column - cursor_pos.0).abs();
            if distance < best_distance {
                best_distance = distance;
                best_begin = column_begin;
                best_newlines = newlines;
            }
            if distance == 0 {
                break;
            }
        }
        let mut origin = (best_begin, cursor_pos.1 - best_newlines);
        if origin.1 < 0 {
            origin = (0, 0);
        }
        r.buffer = initial.to_vec();
        r.dirty_beg = r.buffer.len();
        r.cursor = r.buffer.len();
        r.origin = Some(origin);
        r.pager_prompt_end = cursor_pos;
        r.pager_height = h.min(best_newlines + 1);
        r
    }

    fn viewport_cursor(screen: &dyn Screen) -> (i32, i32) {
        let (x, y) = screen.cursor();
        (x.max(0), y.max(0))
    }

    /// The origin is only fixed when it's first needed: some programs start the read and print
    /// the prompt afterwards.
    fn origin(&mut self, screen: &dyn Screen) -> (i32, i32) {
        if self.origin.is_none() {
            let mut c = Self::viewport_cursor(screen);
            if screen.pending_wrap() {
                // The prompt filled the row: start on the next one. The space forces the wrap
                // (and the scroll, at the bottom row).
                screen.write(" \r");
                c = Self::viewport_cursor(screen);
            }
            self.origin = Some(c);
        }
        self.origin.unwrap()
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty() && self.popups.is_empty()
    }

    pub fn presenting_popup(&self) -> bool {
        !self.popups.is_empty()
    }

    /// The text typed so far (for diagnostics and tests).
    pub fn text(&self) -> &[u16] {
        &self.buffer
    }

    // ------------------------------------------------------------ editing primitives

    fn replace(&mut self, offset: usize, remove: usize, input: &[u16]) {
        let size = self.buffer.len();
        let offset = offset.min(size);
        let remove = remove.min(size - offset);
        if remove == 0 && input.is_empty() {
            return;
        }
        self.buffer.splice(offset..offset + remove, input.iter().copied());
        self.cursor = offset + input.len();
        self.dirty_beg = self.dirty_beg.min(offset);
        self.dirty = true;
    }

    fn replace_all(&mut self, s: &[u16]) {
        self.buffer = s.to_vec();
        self.cursor = self.buffer.len();
        self.dirty_beg = 0;
        self.dirty = true;
    }

    fn set_cursor(&mut self, position: usize) {
        self.cursor = position.min(self.buffer.len());
        self.dirty = true;
    }

    // ------------------------------------------------------------ the read loop

    /// Consume queued input until the line is done or the queue runs dry, then repaint.
    pub fn read(&mut self, ctx: &mut Ctx, queue: &mut VecDeque<Rec>) -> Option<Finished> {
        while self.state == State::Accumulating {
            let Some(rec) = queue.pop_front() else { break };
            let has_popup = !self.popups.is_empty();
            let Some((item, mods)) = classify(&rec, has_popup, ctx.vt_input) else { continue };
            if has_popup {
                let (wch, vkey) = match item {
                    Item::Char(c) => (c, 0),
                    Item::Vkey(v) => (0, v),
                };
                self.popup_handle_input(ctx, wch, vkey, mods);
            } else {
                match item {
                    Item::Vkey(v) => self.handle_vkey(ctx, v, mods),
                    Item::Char(c) => self.handle_char(ctx, c, mods),
                }
            }
        }
        self.redisplay(ctx);
        if self.state == State::Accumulating {
            return None;
        }
        Some(self.finish(ctx))
    }

    fn handle_char(&mut self, ctx: &mut Ctx, wch: u16, modifiers: u32) {
        if self.ctrl_wakeup != 0 && wch < b' ' as u16 && (self.ctrl_wakeup & (1u32 << wch)) != 0 {
            // The wakeup character is for the client only: drop everything after the cursor,
            // show the text, then hand over "text + wch" without echoing wch.
            let c = self.cursor;
            self.replace(c, usize::MAX, &[]);
            self.redisplay(ctx);
            let c = self.cursor;
            self.replace(c, 0, &[wch]);
            self.dirty = false;
            self.control_key_state = modifiers;
            self.state = State::DoneWithWakeupMask;
            return;
        }

        match wch {
            CR => {
                self.set_cursor(usize::MAX);
                self.state = State::DoneWithCarriageReturn;
                return;
            }
            EXTKEY_ERASE_PREV_WORD | BS if ctx.processed => {
                let cursor = self.cursor;
                let pos = if wch == EXTKEY_ERASE_PREV_WORD { word_prev(&self.buffer, cursor) } else { grapheme_prev(&self.buffer, cursor) };
                self.replace(pos, cursor - pos, &[]);
                return;
            }
            // Without processed input, control characters are ordinary input.
            _ => {}
        }

        let mut remove = 0;
        if !self.insert_mode {
            let cursor = self.cursor;
            remove = grapheme_next(&self.buffer, cursor) - cursor;
        }
        let c = self.cursor;
        self.replace(c, remove, &[wch]);
    }

    fn handle_vkey(&mut self, ctx: &mut Ctx, vkey: u16, modifiers: u32) {
        let ctrl = modifiers & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0;
        let alt = modifiers & (LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED) != 0;

        match vkey {
            VK_ESCAPE => {
                if !self.buffer.is_empty() {
                    self.replace(0, usize::MAX, &[]);
                }
            }
            VK_HOME => {
                if self.cursor > 0 {
                    if ctrl {
                        let c = self.cursor;
                        self.replace(0, c, &[]);
                    }
                    self.set_cursor(0);
                }
            }
            VK_END => {
                if self.cursor < self.buffer.len() {
                    if ctrl {
                        let c = self.cursor;
                        self.replace(c, usize::MAX, &[]);
                    }
                    self.set_cursor(usize::MAX);
                }
            }
            VK_LEFT => {
                if self.cursor != 0 {
                    let p = if ctrl { word_prev(&self.buffer, self.cursor) } else { grapheme_prev(&self.buffer, self.cursor) };
                    self.set_cursor(p);
                }
            }
            VK_F1 | VK_RIGHT => {
                if self.cursor != self.buffer.len() {
                    let p = if ctrl && vkey == VK_RIGHT {
                        word_next(&self.buffer, self.cursor)
                    } else {
                        grapheme_next(&self.buffer, self.cursor)
                    };
                    self.set_cursor(p);
                } else if let Some(h) = ctx.history.as_deref() {
                    // At the end of the line, Right pastes characters from the previous command.
                    let cmd = h.last_command();
                    let mut buffer_beg = 0;
                    let mut cmd_beg = 0;
                    while cmd_beg < cmd.len() {
                        let cmd_end = grapheme_next(&cmd, cmd_beg);
                        if buffer_beg >= self.buffer.len() {
                            self.replace(usize::MAX, 0, &cmd[cmd_beg..cmd_end]);
                            break;
                        }
                        buffer_beg = grapheme_next(&self.buffer, buffer_beg);
                        cmd_beg = cmd_end;
                    }
                }
            }
            VK_INSERT => {
                self.insert_mode = !self.insert_mode;
            }
            VK_DELETE => {
                if self.cursor < self.buffer.len() {
                    let beg = self.cursor;
                    let end = grapheme_next(&self.buffer, beg);
                    self.replace(beg, end - beg, &[]);
                }
            }
            VK_UP | VK_F5_ => {
                if let Some(h) = ctx.history.as_deref_mut() {
                    if !h.at_first() {
                        let s = h.retrieve(true);
                        self.replace_all(&s);
                    }
                }
            }
            VK_DOWN => {
                if let Some(h) = ctx.history.as_deref_mut() {
                    if !h.at_last() {
                        let s = h.retrieve(false);
                        self.replace_all(&s);
                    }
                }
            }
            VK_PRIOR => {
                if let Some(h) = ctx.history.as_deref_mut() {
                    if !h.at_first() {
                        let s = h.retrieve_nth(0);
                        self.replace_all(&s);
                    }
                }
            }
            VK_NEXT => {
                if let Some(h) = ctx.history.as_deref_mut() {
                    if !h.at_last() {
                        let s = h.retrieve_nth(i32::MAX);
                        self.replace_all(&s);
                    }
                }
            }
            VK_F2_ => {
                self.popup_push(ctx, PopupKind::CopyToChar);
            }
            VK_F3_ => {
                if let Some(h) = ctx.history.as_deref() {
                    let last = h.last_command();
                    if last.len() > self.cursor {
                        let c = self.cursor;
                        self.replace(c, usize::MAX, &last[c..]);
                    }
                }
            }
            VK_F4_ => {
                self.popup_push(ctx, PopupKind::CopyFromChar);
            }
            VK_F6_ => self.handle_char(ctx, 0x1a, modifiers),
            VK_F7_ => {
                if !ctrl && !alt {
                    self.popup_push(ctx, PopupKind::CommandList);
                } else if alt {
                    if let Some(h) = ctx.history.as_deref_mut() {
                        h.empty();
                    }
                }
            }
            VK_F8_ => {
                if let Some(h) = ctx.history.as_deref_mut() {
                    let cursor_pos = self.cursor;
                    let prefix = self.buffer[..cursor_pos].to_vec();
                    let start = h.last_displayed;
                    if let Some(index) = h.find_matching(&prefix, start, false, false) {
                        let s = h.retrieve_nth(index);
                        self.replace_all(&s);
                        self.set_cursor(cursor_pos);
                    }
                }
            }
            VK_F9_ => {
                self.popup_push(ctx, PopupKind::CommandNumber);
            }
            VK_F10_ if alt => {
                ctx.aliases.clear_cmd_exe();
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ completion

    /// Everything that happens once the loop finished: the line ending is echoed, the command is
    /// remembered and aliases are expanded.
    fn finish(&mut self, ctx: &mut Ctx) -> Finished {
        let mut buffer = std::mem::take(&mut self.buffer);
        let mut line_count = 1;

        if self.state == State::DoneWithCarriageReturn {
            let suffix: &[u16] = if ctx.processed { &[CR, LF] } else { &[CR] };
            // The text itself was echoed by redisplay(); only the line ending is written here.
            ctx.screen.write(&units_to_string(suffix));

            let mut alias = Vec::new();
            if ctx.echo {
                if let Some(h) = ctx.history.as_deref_mut() {
                    h.add(&buffer, ctx.no_dup);
                }
                if let Some((text, n)) = ctx.aliases.expand(&buffer, ctx.exe) {
                    alias = text;
                    line_count = n;
                }
            }
            if !alias.is_empty() {
                buffer = alias;
            } else {
                buffer.extend_from_slice(suffix);
            }
        }
        Finished { text: buffer, line_count, control_key_state: self.control_key_state }
    }

    // ------------------------------------------------------------ popups
    //
    // The boxed popups of conhost: the covered part of the screen is saved, the popup is drawn
    // straight into the cells, and closing it writes the saved cells back.

    /// Open a popup. Returns false when it can't be shown (no history, screen too small).
    fn popup_push(&mut self, ctx: &mut Ctx, kind: PopupKind) -> bool {
        let (vw, vh) = ctx.screen.size();
        let has_history = ctx.history.as_deref().is_some_and(|h| !h.is_empty());
        match kind {
            PopupKind::CopyToChar | PopupKind::CopyFromChar if ctx.history.is_none() => return false,
            PopupKind::CommandList if !has_history => return false,
            PopupKind::CommandNumber if !has_history || vw < MINIMUM_COMMAND_PROMPT_SIZE + 2 => return false,
            _ => {}
        }
        // Whatever the line editor still owes the screen must be there before it gets covered.
        self.redisplay(ctx);

        let (pw, ph, current) = match kind {
            PopupKind::CopyToChar => (26, 1, 0),
            PopupKind::CopyFromChar => (28, 1, 0),
            PopupKind::CommandNumber => (22 + 5, 1, 0),
            PopupKind::CommandList => {
                let h = ctx.history.as_deref().unwrap();
                let mut width = 40usize;
                for i in 0..h.len() {
                    width = width.max(h.nth(i).len() + 4);
                }
                let height = (h.len()).clamp(10, 20);
                (width.min(0x7FFF) as i32, height, h.last_displayed.min(h.len() - 1))
            }
        };
        let (pw, ph) = (pw + 2, ph + 2);
        let (pw, ph) = (pw.min(vw), ph.min(vh));
        if pw < 2 || ph < 2 {
            return false;
        }
        let left = (vw - pw) / 2;
        let top = (vh - ph) / 2;
        let mut popup = Popup {
            kind,
            left,
            top,
            right: left + pw - 1,
            bottom: top + ph - 1,
            saved: Vec::new(),
            saved_width: vw,
            input: Vec::new(),
            current,
            bottom_index: 0,
        };
        for y in popup.top..=popup.bottom {
            for x in 0..vw {
                let (ch, attr, sgr) = ctx.screen.read_cell(x, y);
                popup.saved.push(SavedCell { ch, trailing: attr & 0x0200 != 0, sgr });
            }
        }
        if kind == PopupKind::CommandList {
            popup.bottom_index = Self::bottom_index_for(ctx.history.as_deref().unwrap().len(), popup.current, popup.height());
        }
        let mut out = String::new();
        if self.popups.is_empty() {
            self.cursor_screen = ctx.screen.cursor();
            out.push_str("\x1b[?25l");
        }
        self.popups.insert(0, popup);
        self.draw_popup(ctx, &mut out);
        if kind == PopupKind::CommandNumber {
            self.cursor_screen = ctx.screen.cursor();
            let (cx, cy) = self.popups[0].cursor_position();
            cup(&mut out, cx, cy);
        }
        ctx.screen.write(&out);
        true
    }

    fn bottom_index_for(count: i32, current: i32, height: i32) -> i32 {
        if current < count - height {
            current.max(height - 1)
        } else {
            count - 1
        }
    }

    /// Frame and content of the topmost popup.
    fn draw_popup(&mut self, ctx: &Ctx, out: &mut String) {
        let p = &self.popups[0];
        let attr = POPUP_ATTR;
        let sgr = sgr_for_attr(attr);
        out.push_str(&sgr);
        let w = p.width();
        // frame
        cup(out, p.left, p.top);
        out.push('┌');
        out.push_str(&"─".repeat(w as usize));
        out.push('┐');
        for y in 1..=p.height() {
            cup(out, p.left, p.top + y);
            out.push('│');
            out.push_str(&" ".repeat(w as usize));
            out.push('│');
        }
        cup(out, p.left, p.bottom);
        out.push('└');
        out.push_str(&"─".repeat(w as usize));
        out.push('┘');
        match p.kind {
            PopupKind::CopyToChar => Self::draw_prompt(out, p, "Enter char to copy up to: "),
            PopupKind::CopyFromChar => Self::draw_prompt(out, p, "Enter char to delete up to: "),
            PopupKind::CommandNumber => Self::draw_prompt(out, p, "Enter command number: "),
            PopupKind::CommandList => self.draw_list(ctx, out),
        }
    }

    fn draw_prompt(out: &mut String, p: &Popup, text: &str) {
        cup(out, p.left + 1, p.top + 1);
        let max = p.width() as usize;
        let t: String = text.chars().take(max).collect();
        out.push_str(&t);
    }

    fn draw_list(&self, ctx: &Ctx, out: &mut String) {
        let Some(h) = ctx.history.as_deref() else { return };
        let p = &self.popups[0];
        let w = p.width();
        let top_index = (p.bottom_index - p.height() + 1).max(0);
        for i in top_index..=p.bottom_index.min(h.len() - 1) {
            let row = p.top + 1 + (i - top_index);
            cup(out, p.left + 1, row);
            let num = format!("{i}: ");
            let num: String = num.chars().take(w as usize).collect();
            let mut used = num.chars().count() as i32;
            let mut line = num;
            // as many characters of the command as fit
            let cmd = String::from_utf16_lossy(h.nth(i));
            for c in cmd.chars() {
                let cw = cols_of(c).max(if (c as u32) < 0x20 { 1 } else { 0 });
                if used + cw > w {
                    break;
                }
                line.push(if (c as u32) < 0x20 { ' ' } else { c });
                used += cw;
            }
            out.push_str(&line);
            if i == p.current {
                // the selection is the same row with swapped colours
                cup(out, p.left + 1, row);
                out.push_str(&sgr_for_attr(POPUP_ATTR_INVERTED));
                out.push_str(&line);
                out.push_str(&" ".repeat((w - used).max(0) as usize));
                out.push_str(&sgr_for_attr(POPUP_ATTR));
            }
        }
    }

    /// Close the topmost popup and put back what it covered.
    fn end_current_popup(&mut self, ctx: &Ctx) {
        if self.popups.is_empty() {
            return;
        }
        let p = self.popups.remove(0);
        let mut out = String::new();
        let w = p.saved_width;
        let mut i = 0usize;
        let mut last_sgr: Option<&str> = None;
        for y in p.top..=p.bottom {
            cup(&mut out, 0, y);
            for _ in 0..w {
                let c = &p.saved[i];
                i += 1;
                if c.trailing {
                    continue;
                }
                if last_sgr != Some(c.sgr.as_str()) {
                    out.push_str(&c.sgr);
                    last_sgr = Some(c.sgr.as_str());
                }
                out.push(char::from_u32(c.ch as u32).filter(|ch| *ch >= ' ').unwrap_or(' '));
            }
        }
        out.push_str("\x1b[0m");
        if self.popups.is_empty() {
            out.push_str("\x1b[?25h");
            cup(&mut out, self.cursor_screen.0, self.cursor_screen.1);
        }
        ctx.screen.write(&out);
    }

    fn end_all_popups(&mut self, ctx: &Ctx) {
        while !self.popups.is_empty() {
            self.end_current_popup(ctx);
        }
    }

    /// Write text at the cursor like typing it would (insert or overwrite).
    fn write_text(&mut self, text: &[u16]) {
        for &c in text {
            let mut remove = 0;
            if !self.insert_mode {
                let cur = self.cursor;
                remove = grapheme_next(&self.buffer, cur) - cur;
            }
            let cur = self.cursor;
            self.replace(cur, remove, &[c]);
        }
    }

    fn popup_handle_input(&mut self, ctx: &mut Ctx, wch: u16, vkey: u16, modifiers: u32) {
        let Some(kind) = self.popups.first().map(|p| p.kind) else { return };
        // Popup keys arrive as their virtual-key code, typed characters as themselves.
        let code = if vkey != 0 { vkey } else { wch };
        match kind {
            PopupKind::CopyToChar => {
                self.end_current_popup(ctx);
                if vkey == VK_ESCAPE {
                    return;
                }
                let last = ctx.history.as_deref().map(|h| h.last_command()).unwrap_or_default();
                if !last.is_empty() && self.cursor < last.len() {
                    if let Some(rel) = last[self.cursor + 1..].iter().position(|&c| c == code) {
                        let (a, b) = (self.cursor, self.cursor + 1 + rel);
                        self.write_text(&last[a..b]);
                    }
                }
            }
            PopupKind::CopyFromChar => {
                self.end_current_popup(ctx);
                if vkey == VK_ESCAPE {
                    return;
                }
                if self.cursor < self.buffer.len() {
                    let c = self.cursor;
                    match self.buffer[c + 1..].iter().position(|&x| x == code) {
                        None => self.replace(c, usize::MAX, &[]),
                        Some(rel) => self.replace(c, rel + 1, &[]),
                    }
                }
            }
            PopupKind::CommandNumber => {
                if vkey == VK_ESCAPE || (vkey == 0 && wch == VK_ESCAPE) {
                    self.end_all_popups(ctx);
                    ctx.screen.write(&format!("\x1b[{};{}H", self.cursor_screen.1 + 1, self.cursor_screen.0 + 1));
                } else if vkey == 0 && wch == CR {
                    let n = ctx.history.as_deref().map_or(0, |h| h.len());
                    let typed = units_to_string(&self.popups[0].input).parse::<i64>().unwrap_or(0).max(0);
                    let index = (typed.min(n as i64 - 1)).max(0) as i32;
                    self.end_all_popups(ctx);
                    if let Some(h) = ctx.history.as_deref_mut() {
                        let s = h.retrieve_nth(index);
                        self.replace_all(&s);
                    }
                } else if vkey == 0 && (b'0' as u16..=b'9' as u16).contains(&wch) {
                    if self.popups[0].input.len() < COMMAND_NUMBER_MAX {
                        self.popups[0].input.push(wch);
                        self.redraw_number(ctx);
                    }
                } else if vkey == 0 && wch == BS && self.popups[0].input.pop().is_some() {
                    self.redraw_number(ctx);
                }
            }
            PopupKind::CommandList => self.popup_command_list_input(ctx, wch, vkey, modifiers),
        }
    }

    fn redraw_number(&mut self, ctx: &Ctx) {
        let p = &self.popups[0];
        let mut out = sgr_for_attr(POPUP_ATTR);
        let (cx, cy) = p.cursor_position();
        cup(&mut out, cx, cy);
        out.push_str(&units_to_string(&p.input));
        out.push_str(&" ".repeat(COMMAND_NUMBER_MAX - p.input.len()));
        cup(&mut out, cx + p.input.len() as i32, cy);
        ctx.screen.write(&out);
    }

    fn popup_command_list_input(&mut self, ctx: &mut Ctx, wch: u16, vkey: u16, modifiers: u32) {
        let shift = modifiers & SHIFT_PRESSED != 0;
        let count = ctx.history.as_deref().map_or(0, |h| h.len());
        if vkey != 0 {
            match vkey {
                VK_F9_ => {
                    self.popup_push(ctx, PopupKind::CommandNumber);
                }
                VK_ESCAPE => self.end_current_popup(ctx),
                VK_UP => {
                    if shift {
                        self.swap_selection(ctx, -1);
                    } else {
                        self.update_selection(ctx, -1, false);
                    }
                }
                VK_DOWN => {
                    if shift {
                        self.swap_selection(ctx, 1);
                    } else {
                        self.update_selection(ctx, 1, false);
                    }
                }
                VK_END => self.update_selection(ctx, count, false),
                VK_HOME => self.update_selection(ctx, -count, false),
                VK_PRIOR => {
                    let h = self.popups[0].height();
                    self.update_selection(ctx, -h, false);
                }
                VK_NEXT => {
                    let h = self.popups[0].height();
                    self.update_selection(ctx, h, false);
                }
                VK_DELETE => {
                    let cur = self.popups[0].current;
                    if let Some(h) = ctx.history.as_deref_mut() {
                        h.remove(cur);
                        if h.is_empty() {
                            self.end_all_popups(ctx);
                            return;
                        }
                        let n = h.len();
                        let height = self.popups[0].height();
                        let p = &mut self.popups[0];
                        p.bottom_index = Self::bottom_index_for(n, p.current, height);
                        if p.current >= n {
                            p.current = n - 1;
                            p.bottom_index = p.current;
                        }
                    }
                    let mut out = String::new();
                    out.push_str(&sgr_for_attr(POPUP_ATTR));
                    self.clear_list_area(&mut out);
                    self.draw_list(ctx, &mut out);
                    ctx.screen.write(&out);
                }
                VK_LEFT | VK_RIGHT => {
                    let idx = self.popups[0].current;
                    self.end_current_popup(ctx);
                    if let Some(h) = ctx.history.as_deref_mut() {
                        let s = h.retrieve_nth(idx);
                        self.replace_all(&s);
                    }
                }
                _ => {}
            }
        } else if wch == CR {
            let idx = self.popups[0].current;
            self.end_current_popup(ctx);
            if let Some(h) = ctx.history.as_deref_mut() {
                let s = h.retrieve_nth(idx);
                self.replace_all(&s);
            }
            self.handle_char(ctx, CR, modifiers);
        } else {
            // typing jumps to the next command starting with that character
            let cur = self.popups[0].current;
            if let Some(h) = ctx.history.as_deref_mut() {
                if let Some(index) = h.find_matching(&[wch], cur, false, true) {
                    self.update_selection(ctx, index - cur, true);
                }
            }
        }
    }

    fn clear_list_area(&self, out: &mut String) {
        let p = &self.popups[0];
        for y in 0..p.height() {
            cup(out, p.left + 1, p.top + 1 + y);
            out.push_str(&" ".repeat(p.width() as usize));
        }
    }

    fn swap_selection(&mut self, ctx: &mut Ctx, delta: i32) {
        let cur = self.popups[0].current;
        let Some(h) = ctx.history.as_deref_mut() else { return };
        if h.len() <= 1 || (delta < 0 && cur == 0) || (delta > 0 && cur == h.len() - 1) {
            return;
        }
        h.swap(cur, cur + delta);
        self.update_selection(ctx, delta, false);
        let mut out = String::new();
        out.push_str(&sgr_for_attr(POPUP_ATTR));
        self.clear_list_area(&mut out);
        self.draw_list(ctx, &mut out);
        ctx.screen.write(&out);
    }

    /// Move the selection; scroll the list when it leaves the visible part.
    fn update_selection(&mut self, ctx: &mut Ctx, delta: i32, wrap: bool) {
        if delta == 0 {
            return;
        }
        let count = ctx.history.as_deref().map_or(0, |h| h.len());
        if count == 0 {
            return;
        }
        let p = &mut self.popups[0];
        let size = p.height();
        let cur = p.current;
        let mut new = cur + delta;
        if wrap {
            new = new.rem_euclid(count);
        } else if new >= count {
            new = count - 1;
        } else if new < 0 {
            new = 0;
        }
        let delta = new - cur;
        let mut scroll = false;
        if new <= p.bottom_index - size {
            p.bottom_index += delta;
            if p.bottom_index < size - 1 {
                p.bottom_index = size - 1;
            }
            scroll = true;
        } else if new > p.bottom_index {
            p.bottom_index += delta;
            if p.bottom_index >= count {
                p.bottom_index = count - 1;
            }
            scroll = true;
        }
        let old = p.current;
        p.current = new;
        let mut out = String::new();
        if scroll {
            out.push_str(&sgr_for_attr(POPUP_ATTR));
            self.clear_list_area(&mut out);
            self.draw_list(ctx, &mut out);
        } else {
            // only the two affected rows change colour
            let p = &self.popups[0];
            let top_index = if p.bottom_index < p.height() { 0 } else { p.bottom_index - p.height() + 1 };
            let w = p.width() as usize;
            out.push_str(&format!("\x1b[{};{}H", p.top + 2 + old - top_index, p.left + 2));
            out.push_str(&sgr_for_attr(POPUP_ATTR));
            out.push_str(&Self::row_text(ctx, old, w));
            out.push_str(&format!("\x1b[{};{}H", p.top + 2 + new - top_index, p.left + 2));
            out.push_str(&sgr_for_attr(POPUP_ATTR_INVERTED));
            out.push_str(&Self::row_text(ctx, new, w));
            out.push_str(&sgr_for_attr(POPUP_ATTR));
        }
        ctx.screen.write(&out);
    }

    /// "N: command" padded/cut to the popup width.
    fn row_text(ctx: &Ctx, index: i32, width: usize) -> String {
        let h = ctx.history.as_deref().unwrap();
        let mut line = format!("{index}: ");
        let mut used = line.chars().count();
        for c in String::from_utf16_lossy(h.nth(index)).chars() {
            let cw = (cols_of(c).max(if (c as u32) < 0x20 { 1 } else { 0 })) as usize;
            if used + cw > width {
                break;
            }
            line.push(if (c as u32) < 0x20 { ' ' } else { c });
            used += cw;
        }
        line.push_str(&" ".repeat(width.saturating_sub(used)));
        line
    }

    // ------------------------------------------------------------ resize

    /// Park the cursor at the prompt origin right before the terminal reflows, so that its
    /// new position afterwards tells where the prompt went.
    pub fn erase_before_resize(&mut self, screen: &dyn Screen) {
        if self.redraw_pending {
            return;
        }
        let Some(o) = self.origin else { return };
        self.redraw_pending = true;
        screen.write(&format!("\x1b[{};{}H", o.1 + 1, o.0 + 1));
    }

    pub fn redraw_after_resize(&mut self, ctx: &mut Ctx) {
        if !self.redraw_pending {
            return;
        }
        self.redraw_pending = false;
        if self.origin.is_some() {
            self.origin = Some(Self::viewport_cursor(ctx.screen));
        }
        self.pager_height = 0;
        self.dirty_beg = 0;
        self.dirty = !self.buffer.is_empty();
        self.clear_pending = true;
        self.redisplay(ctx);
    }

    // ------------------------------------------------------------ drawing

    fn redisplay(&mut self, ctx: &mut Ctx) {
        if !self.dirty || !ctx.echo || !self.popups.is_empty() {
            return;
        }
        let screen = ctx.screen;
        let (width, height) = screen.size();
        let width = width.max(1);
        let height = height.max(1);
        let mut origin = self.origin(screen);
        let mut origin_final = origin;
        let mut cursor_final: (i32, i32);
        let mut prompt_end: (i32, i32);
        let mut lines: Vec<Line>;

        loop {
            cursor_final = (origin.0, 0);
            let mut res = LayoutResult { offset: 0, column: cursor_final.0 };
            lines = vec![Line { text: Vec::new(), dirty_beg_offset: 0, dirty_beg_column: cursor_final.0, columns: cursor_final.0 }];

            // Three segments, so the cursor's row/column and the start of the dirty part are found.
            let offsets = [0usize, self.dirty_beg.min(self.cursor), self.dirty_beg.max(self.cursor), usize::MAX];
            for i in 0..3 {
                let a = offsets[i].min(self.buffer.len());
                let b = offsets[i + 1].min(self.buffer.len());
                let segment: &[u16] = if a < b { &self.buffer[a..b] } else { &[] };
                if segment.is_empty() {
                    continue;
                }
                let dirty = offsets[i] >= self.dirty_beg;
                let mut beg = 0;
                while beg < segment.len() {
                    if res.column >= width {
                        lines.push(Line::default());
                    }
                    let line = lines.last_mut().unwrap();
                    res = layout_line(&mut line.text, segment, beg, line.columns, width);
                    line.columns = res.column;
                    if !dirty {
                        line.dirty_beg_offset = line.text.len();
                        line.dirty_beg_column = res.column;
                    }
                    beg = res.offset;
                }
                if offsets[i + 1] == self.cursor {
                    cursor_final = (res.column, lines.len() as i32 - 1);
                }
            }
            prompt_end = (res.column, lines.len() as i32 - 1);

            // A line that got shorter leaves its old tail behind: blank it.
            if prompt_end.1 <= self.pager_prompt_end.1 {
                let end_x = if self.pager_prompt_end.1 == prompt_end.1 { self.pager_prompt_end.0 } else { width };
                let remaining = end_x - prompt_end.0;
                if remaining > 0 {
                    let line = lines.last_mut().unwrap();
                    if remaining <= 16 {
                        line.text.extend(std::iter::repeat_n(b' ' as u16, remaining as usize));
                        line.columns += remaining;
                    } else {
                        line.text.extend(u16s("\x1b[K"));
                    }
                }
            }

            if cursor_final.0 >= width {
                // The cursor sits at a delayed wrap: wrap explicitly so it is always "after" the text.
                cursor_final.0 = 0;
                cursor_final.1 += 1;
                if self.cursor == self.buffer.len() {
                    let mut line = Line::default();
                    let mut remaining = (self.pager_prompt_end.1 - prompt_end.1) * width + self.pager_prompt_end.0 - prompt_end.0;
                    remaining = remaining.max(1);
                    if remaining <= 16 {
                        line.text.extend(std::iter::repeat_n(b' ' as u16, remaining as usize));
                        line.text.push(CR);
                    } else {
                        line.text.extend(u16s(" \r\x1b[K"));
                    }
                    lines.push(line);
                }
            }

            // Once the text no longer fits above the bottom edge, behave like a pager: the origin
            // is then (0, 0) and the layout is redone from there.
            if lines.len() as i32 > height && origin_final.0 != 0 {
                lines.clear();
                self.dirty_beg = 0;
                origin.0 = 0;
                origin_final = (0, 0);
                continue;
            }
            break;
        }

        let line_count = lines.len() as i32;
        let pager_height = line_count.min(height);

        // As the screen fills up, the origin migrates towards row 0.
        origin_final.1 = origin_final.1.min(height - pager_height);

        let mut pager_content_top = self.pager_content_top;
        pager_content_top = pager_content_top.min(cursor_final.1);
        pager_content_top = pager_content_top.max(cursor_final.1 - height + 1);
        pager_content_top = pager_content_top.clamp(0, line_count - pager_height);

        cursor_final.1 += origin_final.1 - pager_content_top;

        let mut out: Vec<u16> = Vec::new();
        let cup_u16 = |out: &mut Vec<u16>, p: (i32, i32)| out.extend(u16s(&format!("\x1b[{};{}H", p.1 + 1, p.0 + 1)));

        if self.clear_pending {
            self.clear_pending = false;
            cup_u16(&mut out, origin);
            out.extend(u16s("\x1b[J"));
        }

        // If the text is taller than the screen, scroll what is already there and only write
        // the newly uncovered rows.
        let delta = pager_content_top - self.pager_content_top;
        if delta != 0 && origin == (0, 0) {
            let delta_abs = delta.abs();
            let mut beg = 0;
            let mut end = pager_height;
            if delta_abs < self.pager_height.min(pager_height) {
                beg = if delta >= 0 { pager_height - delta_abs } else { 0 };
                end = if delta >= 0 { pager_height } else { delta_abs };
                out.extend(u16s(&format!("\x1b[{}{}", delta_abs, if delta >= 0 { 'S' } else { 'T' })));
            } else {
                let last = &mut lines[(pager_height - 1 + pager_content_top) as usize];
                if last.columns < width {
                    last.text.extend(u16s("\x1b[K"));
                }
            }
            for i in beg..end {
                let line = &mut lines[(i + pager_content_top) as usize];
                line.dirty_beg_offset = 0;
                line.dirty_beg_column = 0;
            }
        }

        let mut any_dirty = false;
        for i in 0..pager_height {
            let line = &lines[(i + pager_content_top) as usize];
            any_dirty = line.dirty_beg_offset < line.text.len();
            if any_dirty {
                break;
            }
        }

        if any_dirty {
            let mut write_pos = (-1, -1);
            for i in 0..pager_height {
                let row = (origin.1 + i).min(height - 1);
                // Text that ended at the right edge continues on the next row by itself.
                if write_pos.0 >= width {
                    write_pos = (0, row);
                }
                let line = &lines[(i + pager_content_top) as usize];
                if line.dirty_beg_column >= width {
                    continue;
                }
                let pos = (line.dirty_beg_column, row);
                if write_pos != pos {
                    write_pos = pos;
                    cup_u16(&mut out, pos);
                }
                out.extend_from_slice(&line.text[line.dirty_beg_offset.min(line.text.len())..]);
                write_pos.0 = line.columns;
            }
        }

        // Rows we used to fill and no longer do.
        let previous_height = self.pager_height.min(height);
        if pager_height < previous_height {
            let row = (origin.1 + pager_height).min(height - 1);
            cup_u16(&mut out, (0, row));
            out.extend(u16s("\x1b[K"));
            for _ in (pager_height + 1)..previous_height {
                out.extend(u16s("\x1b[E\x1b[K"));
            }
        }

        cup_u16(&mut out, cursor_final);
        self.cursor_screen = cursor_final;
        screen.write(&units_to_string(&out));

        self.origin = Some(origin_final);
        self.pager_prompt_end = prompt_end;
        self.pager_content_top = pager_content_top;
        self.pager_height = pager_height;
        self.dirty_beg = self.buffer.len();
        self.dirty = false;
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use wt_term::{Terminal, Theme};

    /// A real emulator behind the `Screen` trait.
    struct Emu(RefCell<Terminal>);

    impl Emu {
        fn new(rows: usize, cols: usize) -> Emu {
            Emu(RefCell::new(Terminal::new(rows, cols, 100, Theme::default())))
        }
        fn put(&self, s: &str) {
            self.0.borrow_mut().advance(s.as_bytes());
        }
        fn row(&self, y: usize) -> String {
            let t = self.0.borrow();
            let r = t.grid().row(y);
            let s: String = r.cells.iter().filter(|c| !c.style.attrs.has(wt_term::Attrs::SPACER)).map(|c| c.ch).collect();
            s.trim_end().to_string()
        }
        fn screen(&self) -> Vec<String> {
            let rows = self.0.borrow().rows;
            (0..rows).map(|y| self.row(y)).collect()
        }
    }

    impl Screen for Emu {
        fn size(&self) -> (i32, i32) {
            let t = self.0.borrow();
            (t.cols as i32, t.rows as i32)
        }
        fn cursor(&self) -> (i32, i32) {
            let t = self.0.borrow();
            (t.cx as i32, t.cy as i32)
        }
        fn pending_wrap(&self) -> bool {
            self.0.borrow().pending_wrap
        }
        fn write(&self, s: &str) {
            self.put(s);
        }
        fn read_cell(&self, x: i32, y: i32) -> (u16, u16, String) {
            let t = self.0.borrow();
            let c = &t.grid().row(y as usize).cells[x as usize];
            let (ch, attr) = crate::term_host::cell_to_console(c);
            (ch, attr, crate::term_host::style_sgr(&c.style))
        }
    }

    struct Rig {
        emu: Emu,
        rd: CookedRead,
        hist: CommandHistory,
        aliases: Aliases,
        q: VecDeque<Rec>,
    }

    impl Rig {
        fn new(rows: usize, cols: usize, prompt: &str) -> Rig {
            let emu = Emu::new(rows, cols);
            emu.put(prompt);
            let rd = CookedRead::new(&[], &emu, 0, true);
            let mut h = crate::history::History::default();
            let i = h.for_process(1, "test.exe").unwrap();
            let hist = h.get(i).clone();
            Rig { emu, rd, hist, aliases: Aliases::default(), q: VecDeque::new() }
        }
        fn type_text(&mut self, s: &str) {
            for c in s.encode_utf16() {
                self.q.push_back(Rec::key(true, 0, c, 0));
            }
        }
        fn key(&mut self, vk: u16, state: u32) {
            self.q.push_back(Rec::key(true, vk, 0, state));
        }
        fn chr(&mut self, vk: u16, ch: u16, state: u32) {
            self.q.push_back(Rec::key(true, vk, ch, state));
        }
        fn pump(&mut self) -> Option<Finished> {
            let mut ctx = Ctx {
                screen: &self.emu,
                history: Some(&mut self.hist),
                aliases: &mut self.aliases,
                exe: "test.exe",
                echo: true,
                processed: true,
                vt_input: false,
                no_dup: false,
            };
            self.rd.read(&mut ctx, &mut self.q)
        }
        fn enter(&mut self) -> Finished {
            self.chr(VK_RETURN, 13, 0);
            self.pump().expect("line finished")
        }
        fn text(&self) -> String {
            units_to_string(self.rd.text())
        }
    }

    #[test]
    fn typing_echoes_after_the_prompt() {
        let mut r = Rig::new(5, 40, "C:\\> ");
        r.type_text("echo hi");
        assert!(r.pump().is_none());
        assert_eq!(r.emu.row(0), "C:\\> echo hi");
        let f = r.enter();
        assert_eq!(units_to_string(&f.text), "echo hi\r\n");
        assert_eq!(r.emu.cursor(), (0, 1));
    }

    #[test]
    fn editing_in_the_middle_keeps_the_rest() {
        let mut r = Rig::new(5, 40, "> ");
        r.type_text("hello world");
        for _ in 0..5 {
            r.key(VK_LEFT, 0);
        }
        r.type_text("big ");
        r.pump();
        assert_eq!(r.emu.row(0), "> hello big world");
        assert_eq!(r.emu.cursor(), (12, 0), "cursor sits after the inserted text");
        r.key(VK_DELETE, 0); // removes the 'w'
        r.chr(VK_BACK, 8, 0); // removes the space before the cursor
        r.pump();
        assert_eq!(r.emu.row(0), "> hello bigorld");
        assert_eq!(r.text(), "hello bigorld");
        assert_eq!(r.emu.cursor(), (11, 0));
    }

    #[test]
    fn a_wrapped_line_can_be_edited_anywhere() {
        // 12 columns: the line wraps twice.
        let mut r = Rig::new(6, 12, "$ ");
        r.type_text("abcdefghijklmnopqrstuvwxyz");
        r.pump();
        assert_eq!(r.emu.screen()[..3], ["$ abcdefghij", "klmnopqrstuv", "wxyz"]);
        // go home, insert, then delete a character from the first row
        r.key(VK_HOME, 0);
        r.type_text("<<");
        r.key(VK_DELETE, 0);
        r.pump();
        assert_eq!(r.text(), "<<bcdefghijklmnopqrstuvwxyz");
        assert_eq!(r.emu.screen()[..3], ["$ <<bcdefghi", "jklmnopqrstu", "vwxyz"]);
        assert_eq!(r.emu.cursor(), (4, 0));
        // End goes to the very end, and deleting shrinks the layout back
        r.key(VK_END, 0);
        for _ in 0..8 {
            r.chr(VK_BACK, 8, 0);
        }
        r.pump();
        assert_eq!(r.emu.screen()[..3], ["$ <<bcdefghi", "jklmnopqr", ""]);
        for _ in 0..12 {
            r.chr(VK_BACK, 8, 0);
        }
        r.pump();
        assert_eq!(r.emu.screen()[..2], ["$ <<bcdef", ""]);
        assert_eq!(r.emu.cursor(), (9, 0));
    }

    #[test]
    fn line_exactly_as_wide_as_the_screen_wraps_the_cursor() {
        let mut r = Rig::new(4, 10, "");
        r.type_text("0123456789");
        r.pump();
        assert_eq!(r.emu.cursor(), (0, 1), "cursor is after the text, on the next row");
        r.type_text("x");
        r.pump();
        assert_eq!(r.emu.screen()[..2], ["0123456789", "x"]);
        r.chr(VK_BACK, 8, 0);
        r.chr(VK_BACK, 8, 0);
        r.pump();
        assert_eq!(r.text(), "012345678");
        assert_eq!(r.emu.screen()[..2], ["012345678", ""]);
        assert_eq!(r.emu.cursor(), (9, 0));
    }

    #[test]
    fn prompt_on_the_bottom_row_scrolls_as_the_line_grows() {
        let mut r = Rig::new(3, 10, "1\r\n2\r\n> ");
        r.type_text("abcdefghijklmnopqrstuvwxyz");
        r.pump();
        assert_eq!(r.emu.screen(), ["> abcdefgh", "ijklmnopqr", "stuvwxyz"]);
        r.key(VK_HOME, 0);
        r.type_text("#");
        r.pump();
        assert_eq!(r.emu.screen(), ["> #abcdefg", "hijklmnopq", "rstuvwxyz"]);
        assert_eq!(r.emu.cursor(), (3, 0));
        let f = r.enter();
        assert_eq!(units_to_string(&f.text), "#abcdefghijklmnopqrstuvwxyz\r\n");
    }

    #[test]
    fn tabs_and_control_characters_are_shown_like_conhost() {
        let mut r = Rig::new(3, 40, "> ");
        r.chr(VK_TAB, 9, 0);
        r.type_text("a");
        r.chr(0x41, 1, LEFT_CTRL); // Ctrl+A arrives as ^A
        r.pump();
        assert_eq!(r.emu.row(0), ">       a^A");
    }

    #[test]
    fn wide_characters_wrap_without_splitting() {
        let mut r = Rig::new(4, 5, "");
        r.type_text("abcd");
        r.type_text("漢字");
        r.pump();
        // "abcd" leaves one cell; the wide glyph moves to the next row.
        assert_eq!(r.emu.screen()[..2], ["abcd", "漢字"]);
        assert_eq!(r.emu.cursor(), (4, 1));
    }

    #[test]
    fn history_up_down_and_f3_f8() {
        let mut r = Rig::new(4, 40, "> ");
        r.hist.add(&u16s("dir"), false);
        r.hist.add(&u16s("echo one"), false);
        r.hist.add(&u16s("echo two"), false);
        r.key(VK_UP, 0);
        r.pump();
        assert_eq!(r.emu.row(0), "> echo two");
        r.key(VK_UP, 0);
        r.pump();
        assert_eq!(r.emu.row(0), "> echo one");
        r.key(VK_DOWN, 0);
        r.pump();
        assert_eq!(r.emu.row(0), "> echo two");
        r.key(VK_ESCAPE, 0);
        r.pump();
        assert_eq!(r.emu.row(0), ">");
        // F3 recalls the last displayed command
        r.key(VK_F3_, 0);
        r.pump();
        assert_eq!(r.emu.row(0), "> echo two");
        // F8: complete from the typed prefix
        r.key(VK_ESCAPE, 0);
        r.type_text("di");
        r.key(VK_F8_, 0);
        r.pump();
        assert_eq!(r.text(), "dir");
    }

    #[test]
    fn enter_remembers_the_command_and_aliases_expand() {
        let mut r = Rig::new(4, 40, "> ");
        r.aliases.add("test.exe", "ll", "dir $*");
        r.type_text("ll /w");
        let f = r.enter();
        assert_eq!(units_to_string(&f.text), "dir /w\r\n");
        assert_eq!(r.hist.nth(0), &u16s("ll /w")[..], "the history keeps what was typed, not the expansion");
    }

    #[test]
    fn wakeup_character_returns_early_without_echo() {
        let emu = Emu::new(3, 30);
        emu.put("> ");
        let mut rd = CookedRead::new(&[], &emu, 1 << 9, true);
        let mut h = crate::history::History::default();
        let i = h.for_process(1, "cmd.exe").unwrap();
        let mut hist = h.get(i).clone();
        let mut aliases = Aliases::default();
        let mut q: VecDeque<Rec> = VecDeque::new();
        for c in "dir f".encode_utf16() {
            q.push_back(Rec::key(true, 0, c, 0));
        }
        q.push_back(Rec::key(true, VK_TAB, 9, SHIFT));
        let mut ctx = Ctx {
            screen: &emu,
            history: Some(&mut hist),
            aliases: &mut aliases,
            exe: "cmd.exe",
            echo: true,
            processed: true,
            vt_input: false,
            no_dup: false,
        };
        let f = rd.read(&mut ctx, &mut q).unwrap();
        assert_eq!(units_to_string(&f.text), "dir f\t");
        assert_eq!(f.control_key_state, SHIFT);
        assert_eq!(emu.row(0), "> dir f", "the tab itself is not echoed");
    }

    #[test]
    fn initial_data_continues_an_existing_prompt() {
        // cmd.exe wrote the completed text itself, then reads again with it as initial data.
        let emu = Emu::new(4, 20);
        emu.put("C:\\> dir foo.txt");
        let initial = u16s("dir foo.txt");
        let mut rd = CookedRead::new(&initial, &emu, 0, true);
        let mut aliases = Aliases::default();
        let mut q: VecDeque<Rec> = VecDeque::new();
        q.push_back(Rec::key(true, VK_BACK, 8, 0));
        q.push_back(Rec::key(true, 0, b'g' as u16, 0));
        let mut ctx = Ctx {
            screen: &emu,
            history: None,
            aliases: &mut aliases,
            exe: "cmd.exe",
            echo: true,
            processed: true,
            vt_input: false,
            no_dup: false,
        };
        assert!(rd.read(&mut ctx, &mut q).is_none());
        assert_eq!(emu.row(0), "C:\\> dir foo.txg");
    }

    #[test]
    fn word_movement_and_deletion() {
        let mut r = Rig::new(3, 60, "> ");
        r.type_text("cd C:\\Users\\me\\x.txt");
        r.key(VK_LEFT, LEFT_CTRL);
        r.key(VK_LEFT, LEFT_CTRL);
        r.pump();
        // conhost's classic word walk stops at the delimiter classes
        let x = r.emu.cursor().0 as usize;
        assert!(x < "> cd C:\\Users\\me\\x.txt".len());
        r.chr(VK_BACK, EXTKEY_ERASE_PREV_WORD, LEFT_CTRL); // Ctrl+Backspace
        r.pump();
        assert!(r.text().len() < "cd C:\\Users\\me\\x.txt".len());
        r.key(VK_END, LEFT_CTRL); // Ctrl+End kills to end of line
        r.pump();
        assert_eq!(r.text().len(), r.emu.cursor().0 as usize - 2);
    }

    #[test]
    fn f2_popup_copies_up_to_a_character_and_restores_the_screen() {
        let mut r = Rig::new(8, 40, "> ");
        r.hist.add(&u16s("echo alpha beta"), false);
        r.type_text("echo ");
        r.key(VK_F2_, 0);
        r.pump();
        let s = r.emu.screen();
        assert!(s.iter().any(|l| l.contains("┌") && l.contains("┐")), "{s:?}");
        assert!(s.iter().any(|l| l.contains("│Enter char to copy up to: │")), "{s:?}");
        assert!(r.emu.row(0).starts_with("> echo"), "the line stays around the box");
        r.type_text("b"); // up to, not including, the first 'b' after the cursor
        r.pump();
        assert!(!r.emu.screen().iter().any(|l| l.contains("Enter char")), "popup is gone");
        // the emulator trims trailing blanks; the copied text ends in a space
        assert_eq!(r.emu.row(0), "> echo alpha", "{:?}", r.emu.screen());
        assert_eq!(r.text(), "echo alpha ");
        assert_eq!(r.emu.cursor(), (13, 0));
    }

    #[test]
    fn f4_popup_deletes_up_to_a_character() {
        let mut r = Rig::new(8, 50, "> ");
        r.type_text("echo one two three");
        r.key(VK_HOME, 0);
        r.key(VK_RIGHT, 0);
        r.key(VK_RIGHT, 0);
        r.key(VK_F4_, 0);
        r.pump();
        assert!(r.emu.screen().iter().any(|l| l.contains("Enter char to delete up to:")));
        r.type_text("t");
        r.pump();
        assert_eq!(r.text(), "ectwo three");
    }

    #[test]
    fn f7_list_selects_and_runs_a_command() {
        let mut r = Rig::new(14, 50, "> ");
        r.hist.add(&u16s("echo alpha"), false);
        r.hist.add(&u16s("echo beta"), false);
        r.type_text("ec");
        r.key(VK_F7_, 0);
        r.pump();
        let s = r.emu.screen();
        assert!(s.iter().any(|l| l.contains("0: echo alpha")), "{s:?}");
        assert!(s.iter().any(|l| l.contains("1: echo beta")), "{s:?}");
        r.key(VK_UP, 0);
        r.chr(VK_RETURN, 13, 0);
        let f = r.pump().expect("Enter in the list finishes the line");
        assert_eq!(units_to_string(&f.text), "echo alpha\r\n");
        assert!(!r.emu.screen().iter().any(|l| l.contains("┌")), "the box is gone: {:?}", r.emu.screen());
    }

    #[test]
    fn f9_popup_takes_a_command_number() {
        let mut r = Rig::new(10, 50, "> ");
        r.hist.add(&u16s("dir"), false);
        r.hist.add(&u16s("echo two"), false);
        r.key(VK_F9_, 0);
        r.pump();
        assert!(r.emu.screen().iter().any(|l| l.contains("Enter command number:")));
        r.type_text("0");
        r.chr(VK_RETURN, 13, 0);
        r.pump();
        assert_eq!(r.text(), "dir");
        assert_eq!(r.emu.row(0), "> dir", "{:?}", r.emu.screen());
    }
}
