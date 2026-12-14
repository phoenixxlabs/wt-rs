//! Screen + scrollback storage.
//!
//! All rows live in one deque. The visible screen is always the last `rows`
//! entries. History is packed as rows leave the screen, never during a paint.

use crate::cell::*;
use std::{borrow::Cow, collections::VecDeque, sync::Arc};

/// Metadata for a contiguous range of cells, including the exact grapheme and link ids.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Run {
    end: usize,
    comb: u32,
    link: u32,
    style: Style,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Extras {
    Styled { runs: Box<[Run]>, widths: Box<[u8]> },
    // True-colour output often varies only the foreground on every cell.
    Gradient { style: Style, colors: Box<[Color]> },
}

/// A complete, immutable reference line, never a chain of deltas.
#[derive(serde::Serialize, serde::Deserialize)]
struct Template {
    text: Box<str>,
    extras: Option<Arc<Extras>>,
}

/// Live cells stay directly addressable. A history line stores one scalar per
/// cell (including spacers), omits only default blanks at the right edge and
/// uses runs for styling. Dense lines can keep their original representation.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum Line {
    Blank(Arc<Row>),
    // Keep the live buffer off the deque so history slots stay compact.
    Full(Box<Row>),
    Shared { base: Arc<Template>, patch: [u8; 8], offset: u16, len: u8, wrapped: bool },
    Packed { text: Box<str>, extras: Option<Arc<Extras>>, wrapped: bool },
}
impl Line {
    fn live(&self) -> &Row {
        if let Self::Blank(row) = self {
            return row;
        }
        let Self::Full(row) = self else { unreachable!("packed screen row") };
        row
    }
    fn live_mut(&mut self) -> &mut Row {
        if let Self::Blank(row) = self {
            *self = Self::Full(Box::new((**row).clone()));
        }
        let Self::Full(row) = self else { unreachable!("packed screen row") };
        row
    }
    fn read(&self, cols: usize) -> Cow<'_, Row> {
        let (text, extras, wrapped) = match self {
            Self::Full(_) | Self::Blank(_) => return Cow::Borrowed(self.live()),
            Self::Packed { text, extras, wrapped } => (text, extras, wrapped),
            Self::Shared { base, wrapped, .. } => (&base.text, &base.extras, wrapped),
        };
        let mut row = Row::new(cols);
        row.wrapped = *wrapped;
        for (cell, ch) in row.cells.iter_mut().zip(text.chars()) {
            cell.ch = ch;
        }
        if let Self::Shared { patch, offset, len, .. } = self {
            for (cell, &byte) in row.cells[*offset as usize..].iter_mut().zip(&patch[..*len as usize]) {
                cell.ch = byte as char;
            }
        }
        let (runs, widths) = match extras.as_deref() {
            None => return Cow::Owned(row),
            Some(Extras::Gradient { style, colors }) => {
                for (cell, &fg) in row.cells.iter_mut().zip(colors.iter()) {
                    cell.style = Style { fg, ..*style };
                }
                return Cow::Owned(row);
            }
            Some(Extras::Styled { runs, widths }) => (runs, widths),
        };
        let mut start = 0;
        for r in runs.iter() {
            for cell in &mut row.cells[start..r.end] {
                cell.style = r.style;
                cell.comb = r.comb;
                cell.link = r.link;
            }
            start = r.end;
        }
        for (cell, bits) in row.cells.iter_mut().zip(widths.iter()) {
            cell.style.attrs.0 |= (*bits as u16) << 13;
        }
        Cow::Owned(row)
    }
    fn restore(&mut self, cols: usize) {
        if let Cow::Owned(row) = self.read(cols) {
            *self = Self::Full(Box::new(row));
        }
    }

    fn extras(&self) -> Option<&Arc<Extras>> {
        match self {
            Self::Packed { extras, .. } => extras.as_ref(),
            Self::Shared { base, .. } => base.extras.as_ref(),
            _ => None,
        }
    }

    // Similar fixed-width log records need only an inline patch. Require ASCII
    // so byte offsets are cell offsets. Unrelated rows keep the regular format.
    fn encode(text: String, extras: Option<Arc<Extras>>, wrapped: bool, previous: Option<&Line>) -> Self {
        let plain = |text: String, extras| Self::Packed { text: text.into_boxed_str(), extras, wrapped };
        if !(10..=u16::MAX as usize).contains(&text.len()) || !text.is_ascii() {
            return plain(text, extras);
        }
        let prev = match previous {
            Some(Self::Packed { text: s, .. }) if s.is_ascii() => s,
            Some(Self::Shared { base, .. }) => &base.text,
            _ => return plain(text, extras),
        };
        if prev.len() != text.len() {
            return plain(text, extras);
        }
        let mut patch = [0u8; 8];
        let offset = prev.bytes().zip(text.bytes()).position(|(a, b)| a != b).unwrap_or(text.len());
        let end = (offset + patch.len()).min(text.len());
        if prev.as_bytes()[end..] != text.as_bytes()[end..] {
            return plain(text, extras);
        }
        if let Some(Self::Shared { base, .. }) = previous {
            let len = end - offset;
            patch[..len].copy_from_slice(&text.as_bytes()[offset..end]);
            Self::Shared { base: Arc::clone(base), patch, offset: offset as u16, len: len as u8, wrapped }
        } else {
            Self::Shared { base: Arc::new(Template { text: text.into_boxed_str(), extras }), patch, offset: 0, len: 0, wrapped }
        }
    }

    fn pack<'a>(row: &Row, recent: impl Iterator<Item = &'a Line>) -> Option<Self> {
        let len = row.cells.iter().rposition(|c| !c.is_blank()).map_or(0, |i| i + 1);
        let mut text = String::with_capacity(len);
        let mut runs = Vec::new();
        // The three high bits hold width and wrap flags. Keep them out of style
        // runs so alternating wide/spacer cells don't require one run per cell.
        let mut widths = Vec::new();
        let mut last = Cell::default();
        let mut gradient = None;
        for (i, mut c) in row.cells[..len].iter().copied().enumerate() {
            text.push(c.ch);
            let flags = (c.style.attrs.0 >> 13) as u8;
            if flags != 0 {
                if widths.is_empty() {
                    widths = vec![0; len];
                }
                widths[i] = flags;
                c.style.attrs.0 &= !(Attrs::WIDE | Attrs::SPACER | Attrs::WRAP_PAD);
            }
            if c.style != last.style || c.link != last.link || c.comb != last.comb {
                if (runs.len() + 2) * size_of::<Run>() + len >= row.cells.len() * size_of::<Cell>() {
                    let cells = &row.cells[..len];
                    let style = Style { fg: Color::Default, ..cells[0].style };
                    if cells.iter().any(|c| c.comb != 0 || c.link != 0 || Style { fg: Color::Default, ..c.style } != style) {
                        return None;
                    }
                    text.extend(cells[i + 1..].iter().map(|c| c.ch));
                    let colors = cells.iter().map(|c| c.style.fg).collect::<Box<[_]>>();
                    if text.len() + colors.len() * size_of::<Color>() + size_of::<Extras>() + 16 >= row.cells.len() * size_of::<Cell>() {
                        return None;
                    }
                    gradient = Some(Extras::Gradient { style, colors });
                    break;
                }
                if i != 0 {
                    runs.push(Run { end: i, style: last.style, link: last.link, comb: last.comb });
                }
                last = c;
            }
        }
        if last.style != Style::default() || last.comb != 0 || last.link != 0 {
            runs.push(Run { end: len, style: last.style, link: last.link, comb: last.comb });
        }
        let extras = if gradient.is_some() {
            gradient
        } else if widths.is_empty() && runs.is_empty() {
            None
        } else {
            if text.len() + widths.len() + runs.len() * size_of::<Run>() + size_of::<Extras>() >= row.cells.len() * size_of::<Cell>() {
                return None;
            }
            Some(Extras::Styled { widths: widths.into_boxed_slice(), runs: runs.into_boxed_slice() })
        };
        // Interleaved logs can share templates too. Bound the lookup cost
        // and never keep a template alive beyond its last referencing row.
        let mut shared = None;
        let previous = recent.take(8).find(|line| {
            let candidate = match line {
                Self::Shared { base, .. } => &base.text,
                Self::Packed { text, .. } => text,
                _ => return false,
            };
            if line.extras().map(Arc::as_ref) != extras.as_ref() {
                return false;
            }
            shared = line.extras();
            candidate.len() == text.len()
        });
        // Share immutable data only. No global pool can outlive its rows.
        let extras = extras.map(|e| shared.cloned().unwrap_or_else(|| Arc::new(e)));
        Some(Self::encode(text, extras, row.wrapped, previous))
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Grid {
    #[serde(deserialize_with = "read_lines")]
    lines: VecDeque<Line>,
    pub rows: usize,
    pub cols: usize,
    pub max_scrollback: usize,
    /// Number of rows ever dropped from the front; gives rows a stable id: `base + index`.
    pub base: u64,
}

// Serde serialises Arc values by value. Reconnect equal rows while reading,
// before a large history allocates a separate copy of every template.
fn read_lines<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<VecDeque<Line>, D::Error> {
    struct Lines;
    impl<'de> serde::de::Visitor<'de> for Lines {
        type Value = VecDeque<Line>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("terminal rows")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut input: A) -> Result<Self::Value, A::Error> {
            let mut rows = VecDeque::new();
            let mut blank: Option<Arc<Row>> = None;
            while let Some(mut row) = input.next_element::<Line>()? {
                match &mut row {
                    Line::Blank(current) => {
                        if let Some(prev) = blank.as_ref().filter(|p| p.wrapped == current.wrapped && p.cells == current.cells) {
                            *current = prev.clone();
                        } else {
                            blank = Some(current.clone());
                        }
                    }
                    Line::Shared { base, .. } => {
                        for previous in rows.iter().rev().take(8) {
                            if let Line::Shared { base: other, .. } = previous {
                                if base.text == other.text && base.extras == other.extras {
                                    *base = other.clone();
                                    break;
                                }
                            }
                        }
                    }
                    Line::Packed { extras: Some(extra), .. } => {
                        if let Some(prev) = rows.iter().rev().take(8).filter_map(Line::extras).find(|p| p.as_ref() == extra.as_ref()) {
                            *extra = prev.clone();
                        }
                    }
                    _ => {}
                }
                rows.push_back(row);
            }
            rows.shrink_to_fit();
            Ok(rows)
        }
    }
    deserializer.deserialize_seq(Lines)
}

// Avoid doubling a nearly full deque for the final few rows of history.
fn push_bounded(lines: &mut VecDeque<Line>, line: Line, limit: usize) {
    if lines.len() == lines.capacity() && limit > lines.len() && limit < lines.len().saturating_mul(2) {
        lines.reserve_exact(limit - lines.len());
    }
    lines.push_back(line);
}

impl Grid {
    pub fn new(rows: usize, cols: usize, max_scrollback: usize) -> Grid {
        let mut lines = VecDeque::with_capacity(rows);
        if rows > 0 {
            lines.resize(rows, Line::Blank(Arc::new(Row::new(cols))));
        }
        Grid { lines, rows, cols, max_scrollback, base: 0 }
    }

    #[inline]
    pub fn screen_top(&self) -> usize {
        self.lines.len() - self.rows
    }
    #[inline]
    pub fn scrollback_len(&self) -> usize {
        self.lines.len() - self.rows
    }
    #[inline]
    pub(crate) fn ascii_line(&self, index: usize, dst: &mut String) -> bool {
        let line = &self.lines[index];
        let text = match line {
            Line::Packed { text, .. } if text.is_ascii() => text,
            Line::Shared { base, .. } => &base.text,
            _ => return false,
        };
        match line.extras().map(Arc::as_ref) {
            None => {}
            Some(Extras::Styled { widths, runs }) if widths.is_empty() && runs.iter().all(|r| r.comb == 0) => {}
            _ => return false,
        }
        if text.as_bytes().contains(&0) {
            return false;
        }
        if let Line::Shared { offset, patch, len, .. } = line {
            let i = *offset as usize;
            let bytes = &patch[..*len as usize];
            if bytes.contains(&0) {
                return false;
            }
            dst.push_str(&text[..i]);
            dst.push_str(std::str::from_utf8(bytes).expect("ASCII patch"));
            dst.push_str(&text[i + bytes.len()..]);
        } else {
            dst.push_str(text);
        }
        dst.extend(std::iter::repeat_n(' ', self.cols.saturating_sub(text.len())));
        true
    }

    #[inline]
    pub fn row(&self, y: usize) -> &Row {
        let t = self.screen_top();
        self.lines[t + y].live()
    }
    #[inline]
    pub fn row_mut(&mut self, y: usize) -> &mut Row {
        let t = self.screen_top();
        self.lines[t + y].live_mut()
    }

    pub fn line(&self, index: usize) -> Option<Cow<'_, Row>> {
        self.lines.get(index).map(|line| line.read(self.cols))
    }

    fn pack_at(&mut self, i: usize) -> Option<Box<Row>> {
        let packed = match &self.lines[i] {
            Line::Full(row) => Line::pack(row, self.lines.range(..i).rev())?,
            Line::Blank(_) => Line::Packed { text: Box::default(), extras: None, wrapped: false },
            _ => return None,
        };
        match std::mem::replace(&mut self.lines[i], packed) {
            Line::Full(row) => Some(row),
            _ => None,
        }
    }

    pub(crate) fn trim_scrollback(&mut self) -> usize {
        let mut dropped = 0;
        while self.lines.len() > self.rows + self.max_scrollback {
            self.lines.pop_front();
            self.base += 1;
            dropped += 1;
        }
        dropped
    }

    /// Scroll rows `top..=bottom` up by `n`. Returns number of rows pushed into scrollback.
    pub fn scroll_up(&mut self, top: usize, bottom: usize, n: usize, blank: Cell, keep_history: bool) -> usize {
        let height = bottom + 1 - top;
        let n = n.min(height);
        if n == 0 {
            return 0;
        }
        // A TUI can reserve a footer and scroll only the transcript above it.
        // Rows leaving the top still belong in primary scrollback.
        if top == 0 && keep_history && self.max_scrollback > 0 {
            for _ in 0..n {
                let top = self.screen_top();
                let next = if let Some(mut row) = self.pack_at(top) {
                    row.cells.fill(Cell::blank(blank.style));
                    row.wrapped = false;
                    row
                } else {
                    Box::new(Row::blank_with(self.cols, blank.style))
                };
                let limit = self.rows.saturating_add(self.max_scrollback);
                if self.lines.len() == limit {
                    self.lines.pop_front();
                    self.base += 1;
                }
                push_bounded(&mut self.lines, Line::Full(next), limit);
                // Insert the blank at the bottom margin, leaving the footer fixed.
                if bottom + 1 < self.rows {
                    let blank = self.lines.pop_back().unwrap();
                    self.lines.insert(self.lines.len() - (self.rows - bottom - 1), blank);
                }
            }
            let _ = self.trim_scrollback();
            return n;
        }
        let t = self.screen_top();
        for _ in 0..n {
            let next = self.recycled_blank(t + top, blank.style);
            self.lines.insert(t + bottom, next);
        }
        0
    }

    // A scrolling region or a shell host without history immediately reuses
    // the outgoing row. Never mutate a shared blank.
    fn recycled_blank(&mut self, index: usize, style: Style) -> Line {
        match self.lines.remove(index).unwrap() {
            Line::Full(mut row) => {
                row.cells.fill(Cell::blank(style));
                row.wrapped = false;
                Line::Full(row)
            }
            Line::Blank(row) if style == Style::default() => Line::Blank(row),
            _ => Line::Full(Box::new(Row::blank_with(self.cols, style))),
        }
    }

    pub fn scroll_down(&mut self, top: usize, bottom: usize, n: usize, blank: Cell) {
        let height = bottom + 1 - top;
        let n = n.min(height);
        let t = self.screen_top();
        for _ in 0..n {
            let next = self.recycled_blank(t + bottom, blank.style);
            self.lines.insert(t + top, next);
        }
    }

    /// Trace table IDs in place. Never expand packed rows just to collect unused entries.
    pub(crate) fn mark_ids(&self, links: &mut [bool], glyphs: &mut [bool]) {
        let mut mark = |link: u32, comb: u32| {
            if let Some(slot) = links.get_mut(link as usize) {
                *slot = true;
            }
            if let Some(slot) = glyphs.get_mut(comb as usize) {
                *slot = true;
            }
        };
        for line in &self.lines {
            match line {
                Line::Full(row) => {
                    for c in &row.cells {
                        mark(c.link, c.comb);
                    }
                }
                _ => {
                    if let Some(Extras::Styled { runs, .. }) = line.extras().map(Arc::as_ref) {
                        for r in runs.iter() {
                            mark(r.link, r.comb);
                        }
                    }
                }
            }
        }
    }

    pub fn clear_scrollback(&mut self) {
        let keep = self.rows;
        while self.lines.len() > keep {
            self.lines.pop_front();
            self.base += 1;
        }
        // Shrinking a large Windows heap block in place can leave most of it
        // committed. Move only the live rows and release the entire history block.
        if self.lines.capacity() > keep {
            let mut screen = VecDeque::with_capacity(keep);
            screen.extend(self.lines.drain(..));
            self.lines = screen;
        }
    }

    fn pad_screen(&mut self, count: usize, cols: usize) {
        if self.lines.len() < count {
            self.lines.resize(count, Line::Blank(Arc::new(Row::new(cols))));
        }
    }

    /// Resize without reflow (alternate screen).
    pub fn resize_plain(&mut self, rows: usize, cols: usize) {
        let blank = Line::Blank(Arc::new(Row::new(cols)));
        for r in self.lines.iter_mut() {
            if matches!(r, Line::Blank(_)) {
                *r = blank.clone();
                continue;
            }
            r.restore(self.cols);
            r.live_mut().resize_plain(cols);
        }
        self.pad_screen(rows, cols);
        // If the screen shrinks, drop from the bottom to keep the top of an alt-screen app.
        self.lines.truncate(rows.saturating_add(self.max_scrollback));
        self.rows = rows;
        self.cols = cols;
    }

    /// Resize with text reflow (primary screen).
    /// `cursor` is (x, y, pending_wrap) in screen coordinates; returns the new one.
    pub fn resize_reflow(&mut self, rows: usize, cols: usize, cursor: (usize, usize, bool)) -> (usize, usize, bool) {
        self.resize_anchored(rows, cols, cursor, &mut None)
    }

    pub(crate) fn resize_anchored(
        &mut self,
        rows: usize,
        cols: usize,
        cursor: (usize, usize, bool),
        anchor: &mut Option<u64>,
    ) -> (usize, usize, bool) {
        let (cx, cy, pending) = cursor;
        let old_top = self.screen_top();
        let cursor_abs = (old_top + cy).min(self.lines.len() - 1);

        // Drop blank rows below the cursor; they're re-created as padding.
        let mut spare = if cols != self.cols { usize::MAX } else { self.rows.saturating_sub(rows) };
        while self.lines.len() > cursor_abs + 1 && spare > 0 && self.lines.back().is_some_and(|r| r.live().is_blank()) {
            self.lines.pop_back();
            spare -= 1;
        }

        if cols != self.cols {
            let mut output = Reflow {
                lines: VecDeque::with_capacity(self.lines.len()),
                rows,
                limit: rows.saturating_add(self.max_scrollback),
                cursor: None,
                anchor_row: anchor.map(|id| id.saturating_sub(self.base) as usize),
                mapped: None,
                base: self.base,
            };
            reflow_lines(&mut self.lines, self.cols, cols, cursor_abs, cx, pending, &mut output);
            *anchor = output.mapped;
            self.lines = output.lines;
            self.base = output.base;
            let ncur = output.cursor.unwrap_or_default();
            self.cols = cols;
            self.rows = rows;
            self.pad_screen(rows, cols);
            let (cabs, ccol, pend) = ncur;
            let total = self.lines.len();
            let mut top = total - rows;
            if cabs < top {
                top = cabs;
            }
            // Anything below the screen can't be kept.
            self.lines.truncate(top + rows);
            self.pad_screen(top + rows, cols);
            let y = cabs - top;
            self.trim_scrollback_after_resize();
            (ccol.min(cols - 1), y.min(rows - 1), pend)
        } else {
            self.pad_screen(rows, cols);
            self.rows = rows;
            let top = self.lines.len() - rows;
            for i in old_top..top {
                self.pack_at(i);
            }
            let y = cursor_abs.saturating_sub(top);
            self.trim_scrollback_after_resize();
            (cx.min(cols - 1), y.min(rows - 1), pending)
        }
    }

    fn trim_scrollback_after_resize(&mut self) {
        let _ = self.trim_scrollback();
        for line in self.lines.iter_mut().rev().take(self.rows) {
            line.restore(self.cols);
        }
    }
}

/// Bound even transient storage when narrowing a long wrapped line to a
/// handful of columns. Rows past the cursor's screen are discarded as before.
struct Reflow {
    lines: VecDeque<Line>,
    rows: usize,
    limit: usize,
    cursor: Option<(usize, usize, bool)>,
    anchor_row: Option<usize>,
    mapped: Option<u64>,
    base: u64,
}

fn reflow_lines(
    old: &mut VecDeque<Line>,
    old_cols: usize,
    cols: usize,
    cursor_abs: usize,
    cursor_x: usize,
    pending: bool,
    out: &mut Reflow,
) {
    let mut cur = Row::new(cols);
    let mut col = 0;
    let mut blanks = 0;
    let mut cursor_in_blanks = None;
    let total = old.len();
    for (j, line) in old.drain(..).enumerate() {
        let row = line.read(old_cols);
        // The top visible row may be in the middle of a wrapped paragraph.
        // Map its first cell before the bounded queue evicts older output.
        if out.anchor_row == Some(j) {
            out.mapped = Some(out.base + (out.lines.len() + (col + blanks) / cols) as u64);
        }
        // Delay only blank counts, rather than collecting a potentially
        // multi-megabyte wrapped logical line into a second cell vector.
        let mut place = |cell: Cell, at_cursor: bool| {
            let w = cell.width();
            if col + w > cols {
                if w == 2 && col == cols - 1 {
                    cur.cells[col].style.attrs.set(Attrs::WRAP_PAD, true);
                }
                cur.wrapped = true;
                emit(out, &mut cur, cols);
                col = 0;
            }
            if at_cursor {
                out.cursor = Some((out.lines.len(), col, false));
            }
            cur.cells[col] = cell;
            if w == 2 && col + 1 < cols {
                let mut sp = Cell::blank(cell.style);
                sp.style.attrs = Attrs(Attrs::SPACER);
                cur.cells[col + 1] = sp;
            }
            col += w;
        };
        for (x, cell) in row.cells.iter().enumerate() {
            if j == cursor_abs && x == cursor_x {
                // The second half of a wide character was already placed.
                cursor_in_blanks = Some(blanks + usize::from(pending && !cell.style.attrs.has(Attrs::SPACER)));
            }
            if cell.style.attrs.has(Attrs::SPACER | Attrs::WRAP_PAD) {
                continue;
            }
            if cell.is_blank() {
                blanks += 1;
                continue;
            }
            for b in 0..blanks {
                place(Cell::default(), cursor_in_blanks == Some(b));
            }
            place(*cell, cursor_in_blanks == Some(blanks));
            cursor_in_blanks = (cursor_in_blanks == Some(blanks + 1)).then_some(0);
            blanks = 0;
        }
        if row.wrapped && j + 1 < total {
            continue;
        }
        if let Some(n) = cursor_in_blanks.take() {
            for _ in 0..n {
                place(Cell::default(), false);
            }
            out.cursor = Some((out.lines.len(), col.min(cols - 1), col >= cols));
        }
        emit(out, &mut cur, cols);
        col = 0;
        blanks = 0;
    }
}

fn emit(out: &mut Reflow, cur: &mut Row, cols: usize) {
    if out.cursor.is_some_and(|(y, _, _)| out.lines.len() >= y + out.rows) {
        cur.cells.fill(Cell::default());
        cur.wrapped = false;
        return;
    }
    if out.lines.len() == out.limit {
        out.lines.pop_front();
        out.base += 1;
        if let Some((y, _, _)) = &mut out.cursor {
            *y -= 1;
        }
    }
    let line = if let Some(packed) = Line::pack(cur, out.lines.iter().rev()) {
        cur.cells.fill(Cell::default());
        cur.wrapped = false;
        packed
    } else {
        Line::Full(Box::new(std::mem::replace(cur, Row::new(cols))))
    };
    push_bounded(&mut out.lines, line, out.limit);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_history_slot() {
        #[cfg(target_pointer_width = "64")]
        assert!(size_of::<Line>() <= 32);
    }

    #[test]
    fn blank_rows_detach_on_write_and_resize() {
        let mut grid = Grid::new(100, 320, 0);
        assert!(std::ptr::eq(grid.row(0), grid.row(99)));
        grid.row_mut(42).cells[1].ch = 'x';
        grid.resize_plain(120, 340);
        assert_eq!(grid.row(42).cells[1].ch, 'x');
        assert!(grid.row(99).is_blank());
        assert_eq!(grid.row(119).cells.len(), 340);
        assert!(std::ptr::eq(grid.row(0), grid.row(99)));
    }

    #[test]
    fn roundtrip_exact_metadata_and_trailing_cells() {
        for density in [0, 1, 7, 240] {
            let mut row = Row::new(240);
            row.wrapped = true;
            for (i, c) in row.cells.iter_mut().take(density).enumerate() {
                c.ch = ['\u{1f9ea}', '\0', ' ', '\u{754c}'][i % 4];
                c.link = i as u32 + 1;
                c.comb = i as u32 + 3;
                c.style = Style {
                    fg: Color::Rgb(15, 22, i as u8),
                    bg: Color::Indexed(2),
                    ul: Color::Rgb(1, 2, 3),
                    attrs: Attrs(u16::MAX - (i as u16)),
                };
            }
            row.cells[234].style.bg = Color::Indexed(6);
            row.cells[239].style.attrs = Attrs(Attrs::WRAP_PAD);
            let packed = Line::pack(&row, std::iter::empty());
            assert_eq!(packed.is_some(), density != 240);
            let line = packed.unwrap_or_else(|| Line::Full(Box::new(row.clone())));
            let restored = line.read(240);
            assert_eq!(restored.cells, row.cells);
            assert!(restored.wrapped);
        }
    }

    #[test]
    fn shared_template_survives_history_eviction_and_restores_exact_bytes() {
        let mut g = Grid::new(1, 80, 127);
        for i in 0..10000 {
            let text = format!("job {i:08} completed");
            for (j, c) in text.chars().enumerate() {
                g.row_mut(0).cells[j] = Cell { ch: c, link: 4, ..Cell::default() };
            }
            g.scroll_up(0, 0, 1, Cell::default(), true);
        }
        assert_eq!(g.lines.capacity(), 128);
        assert!(matches!(g.lines[0], Line::Shared { .. }));
        for i in 0..127 {
            let r = g.line(i).unwrap();
            let text: String = r.cells.iter().map(|c| c.ch).collect();
            assert_eq!(text.trim_end(), format!("job {:08} completed", 9873 + i));
            assert_eq!(r.cells[0].link, 4);
        }
        g.resize_reflow(128, 80, (0, 0, false));
        assert_eq!(g.row(126).cells[11].ch, '9');
    }

    #[test]
    fn dense_foregrounds_roundtrip_and_keep_background_and_attributes() {
        let mut row = Row::new(180);
        for (i, c) in row.cells.iter_mut().enumerate() {
            c.ch = 'X';
            c.style.fg = Color::Rgb(i as u8, 5, 7);
            c.style.bg = Color::Indexed(40);
            c.style.attrs = Attrs(Attrs::UNDERLINE);
        }
        let line = Line::pack(&row, std::iter::empty()).unwrap();
        assert!(matches!(line.extras().map(Arc::as_ref), Some(Extras::Gradient { .. })));
        assert_eq!(line.read(180).cells, row.cells);
    }

    #[test]
    fn narrow_reflow_caps_history_without_losing_cursor() {
        let mut grid = Grid::new(2, 200, 10);
        grid.row_mut(0).cells.fill(Cell { ch: 'X', ..Default::default() });
        grid.row_mut(1).cells[0].ch = '!';
        let cursor = grid.resize_reflow(2, 1, (0, 1, false));
        assert_eq!(cursor, (0, 1, false));
        assert_eq!(grid.base, 189);
        assert_eq!(grid.scrollback_len(), 10);
        assert_eq!(grid.row(1).cells[0].ch, '!');
        assert!(grid.lines.capacity() <= 24);
    }

    #[test]
    fn height_resize_restores_rows_and_handles_removed_padding() {
        let mut grid = Grid::new(20, 120, 100);
        grid.resize_reflow(2, 120, (0, 0, false));
        for n in 0..60 {
            grid.row_mut(0).cells[42].link = n;
            grid.scroll_up(0, 1, 1, Cell::default(), true);
        }
        grid.resize_reflow(62, 120, (0, 1, false));
        for n in 0..60 {
            assert_eq!(grid.row(n).cells[42].link, n as u32);
        }
        grid.resize_reflow(2, 120, (0, 61, false));
        grid.clear_scrollback();
        assert_eq!(grid.scrollback_len(), 0);
        assert_eq!(grid.base, 60);
    }
}
