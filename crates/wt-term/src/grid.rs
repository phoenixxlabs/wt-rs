//! Screen + scrollback storage.
//!
//! All rows live in one deque. The visible screen is always the last `rows`
//! entries. History is packed as rows leave the screen, never during a paint.

use crate::cell::*;
use std::{borrow::Cow, collections::VecDeque};

/// Metadata for a contiguous range of cells, including the exact grapheme and link ids.
#[derive(Clone)]
struct Run {
    end: usize,
    comb: u32,
    link: u32,
    style: Style,
}

#[derive(Clone)]
struct Extras {
    runs: Box<[Run]>,
    widths: Box<[u8]>,
}

/// Live cells stay directly addressable. A history line stores one scalar per
/// cell (including spacers), omits only default blanks at the right edge and
/// uses runs for styling. Dense lines can keep their original representation.
#[derive(Clone)]
enum Line {
    Full(Row),
    Packed { text: Box<str>, extras: Option<Box<Extras>>, wrapped: bool },
}
impl Line {
    fn live(&self) -> &Row {
        let Self::Full(row) = self else { unreachable!("packed screen row") };
        row
    }
    fn live_mut(&mut self) -> &mut Row {
        let Self::Full(row) = self else { unreachable!("packed screen row") };
        row
    }
    fn read(&self, cols: usize) -> Cow<'_, Row> {
        let Self::Packed { text, extras, wrapped } = self else { return Cow::Borrowed(self.live()) };
        let mut row = Row::new(cols);
        row.wrapped = *wrapped;
        for (cell, ch) in row.cells.iter_mut().zip(text.chars()) {
            cell.ch = ch;
        }
        let Some(Extras { runs, widths }) = extras.as_deref() else { return Cow::Owned(row) };
        let mut start = 0;
        for r in runs {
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
            *self = Self::Full(row);
        }
    }

    /// Return the previous allocation to reuse for the incoming blank line.
    fn pack(&mut self) -> Option<Row> {
        let Self::Full(row) = self else { return None };
        let len = row.cells.iter().rposition(|c| !c.is_blank()).map_or(0, |i| i + 1);
        let mut text = String::with_capacity(len);
        let mut runs = Vec::new();
        // The three high bits hold width and wrap flags. Keep them out of style
        // runs so alternating wide/spacer cells don't require one run per cell.
        let mut widths = Vec::new();
        let mut last = Cell::default();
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
                    return None;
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
        let extras = if widths.is_empty() && runs.is_empty() {
            None
        } else {
            if text.len() + widths.len() + runs.len() * size_of::<Run>() + size_of::<Extras>() >= row.cells.len() * size_of::<Cell>() {
                return None;
            }
            Some(Box::new(Extras { widths: widths.into_boxed_slice(), runs: runs.into_boxed_slice() }))
        };
        let packed = Self::Packed { text: text.into_boxed_str(), extras, wrapped: row.wrapped };
        let Self::Full(row) = std::mem::replace(self, packed) else { unreachable!() };
        Some(row)
    }
}

#[derive(Clone)]
pub struct Grid {
    lines: VecDeque<Line>,
    pub rows: usize,
    pub cols: usize,
    pub max_scrollback: usize,
    /// Number of rows ever dropped from the front; gives rows a stable id: `base + index`.
    pub base: u64,
}

impl Grid {
    pub fn new(rows: usize, cols: usize, max_scrollback: usize) -> Grid {
        let mut lines = VecDeque::with_capacity(rows);
        for _ in 0..rows {
            lines.push_back(Line::Full(Row::new(cols)));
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
        if top == 0 && bottom == self.rows - 1 && keep_history && self.max_scrollback > 0 {
            for _ in 0..n {
                let top = self.screen_top();
                let next = if let Some(mut row) = self.lines[top].pack() {
                    row.cells.fill(Cell::blank(blank.style));
                    row.wrapped = false;
                    row
                } else {
                    Row::blank_with(self.cols, blank.style)
                };
                self.lines.push_back(Line::Full(next));
            }
            let _ = self.trim_scrollback();
            return n;
        }
        let t = self.screen_top();
        for _ in 0..n {
            self.lines.remove(t + top);
            self.lines.insert(t + bottom, Line::Full(Row::blank_with(self.cols, blank.style)));
        }
        0
    }

    pub fn scroll_down(&mut self, top: usize, bottom: usize, n: usize, blank: Cell) {
        let height = bottom + 1 - top;
        let n = n.min(height);
        let t = self.screen_top();
        for _ in 0..n {
            self.lines.remove(t + bottom);
            self.lines.insert(t + top, Line::Full(Row::blank_with(self.cols, blank.style)));
        }
    }

    pub fn clear_scrollback(&mut self) {
        let keep = self.rows;
        while self.lines.len() > keep {
            self.lines.pop_front();
            self.base += 1;
        }
        self.lines.shrink_to_fit();
    }

    /// Resize without reflow (alternate screen).
    pub fn resize_plain(&mut self, rows: usize, cols: usize) {
        for r in self.lines.iter_mut() {
            r.restore(self.cols);
            r.live_mut().resize_plain(cols);
        }
        while self.lines.len() < rows {
            self.lines.push_back(Line::Full(Row::new(cols)));
        }
        // If the screen shrinks, drop from the bottom to keep the top of an alt-screen app.
        while self.lines.len() > rows + self.max_scrollback {
            self.lines.pop_front();
            self.base += 1;
        }
        self.rows = rows;
        self.cols = cols;
    }

    /// Resize with text reflow (primary screen).
    /// `cursor` is (x, y, pending_wrap) in screen coordinates; returns the new one.
    pub fn resize_reflow(&mut self, rows: usize, cols: usize, cursor: (usize, usize, bool)) -> (usize, usize, bool) {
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
                base: self.base,
            };
            reflow_lines(&mut self.lines, self.cols, cols, cursor_abs, cx, pending, &mut output);
            self.lines = output.lines;
            self.base = output.base;
            let ncur = output.cursor.unwrap_or_default();
            self.cols = cols;
            self.rows = rows;
            while self.lines.len() < rows {
                self.lines.push_back(Line::Full(Row::new(cols)));
            }
            let (cabs, ccol, pend) = ncur;
            let total = self.lines.len();
            let mut top = total - rows;
            if cabs < top {
                top = cabs;
            }
            // Anything below the screen can't be kept.
            self.lines.truncate(top + rows);
            while self.lines.len() < top + rows {
                self.lines.push_back(Line::Full(Row::new(cols)));
            }
            let y = cabs - top;
            self.trim_scrollback_after_resize();
            (ccol.min(cols - 1), y.min(rows - 1), pend)
        } else {
            while self.lines.len() < rows {
                self.lines.push_back(Line::Full(Row::new(cols)));
            }
            self.rows = rows;
            let top = self.lines.len() - rows;
            for i in old_top..top {
                self.lines[i].pack();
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
                cursor_in_blanks = Some(blanks + usize::from(pending));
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
    let mut line = Line::Full(std::mem::replace(cur, Row::new(0)));
    *cur = if let Some(mut buf) = line.pack() {
        buf.cells.fill(Cell::default());
        buf.wrapped = false;
        buf
    } else {
        Row::new(cols)
    };
    out.lines.push_back(line);
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let mut line = Line::Full(row.clone());
            assert_eq!(line.pack().is_some(), density != 240);
            let restored = line.read(240);
            assert_eq!(restored.cells, row.cells);
            assert!(restored.wrapped);
        }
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
