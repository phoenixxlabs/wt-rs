//! Selection, text extraction, word/URL detection and search.
//! Everything is keyed by *stable row ids* so it survives scrollback trimming.

use crate::cell::*;
use crate::term::Terminal;

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Point {
    pub row: u64,
    pub col: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum SelMode {
    Cells,
    Words,
    Lines,
    Block,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Selection {
    pub anchor: Point,
    pub head: Point,
    pub mode: SelMode,
}

impl Selection {
    pub fn new(p: Point, mode: SelMode) -> Self {
        Selection { anchor: p, head: p, mode }
    }
    pub fn ordered(&self) -> (Point, Point) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
    /// Whether `(row, col)` is inside the selection (inclusive end).
    pub fn contains(&self, row: u64, col: usize) -> bool {
        let (a, b) = self.ordered();
        match self.mode {
            SelMode::Block => {
                let (c0, c1) = (self.anchor.col.min(self.head.col), self.anchor.col.max(self.head.col));
                row >= a.row && row <= b.row && col >= c0 && col <= c1
            }
            SelMode::Lines => row >= a.row && row <= b.row,
            _ => {
                if row < a.row || row > b.row {
                    return false;
                }
                if row == a.row && col < a.col {
                    return false;
                }
                if row == b.row && col > b.col {
                    return false;
                }
                true
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub row: u64,
    pub start: usize,
    /// Inclusive end column.
    pub end: usize,
}

fn is_word_char(c: char, extra: &str) -> bool {
    c.is_alphanumeric() || c == '_' || extra.contains(c)
}

impl Terminal {
    /// Plain text of a row; returns (text, col_of_each_char).
    pub fn row_text_with_cols(&self, row: &Row) -> (String, Vec<usize>) {
        let mut s = String::with_capacity(row.cells.len());
        let mut cols = Vec::with_capacity(row.cells.len());
        self.fill_text(row, &mut s, &mut cols);
        (s, cols)
    }

    fn fill_text(&self, row: &Row, s: &mut String, cols: &mut Vec<usize>) {
        for (i, c) in row.cells.iter().enumerate() {
            if c.style.attrs.has(Attrs::SPACER) || c.style.attrs.has(Attrs::WRAP_PAD) {
                continue;
            }
            let start = s.len();
            match self.grapheme(c) {
                Some(g) => s.push_str(g),
                None => s.push(if c.ch == '\0' { ' ' } else { c.ch }),
            }
            for _ in start..s.len() {
                cols.push(i);
            }
        }
    }

    pub fn row_text(&self, row: &Row, c0: usize, c1: usize) -> String {
        let mut s = String::new();
        for c in row.cells.iter().take(c1.saturating_add(1)).skip(c0) {
            if c.style.attrs.has(Attrs::SPACER) || c.style.attrs.has(Attrs::WRAP_PAD) {
                continue;
            }
            match self.grapheme(c) {
                Some(g) => s.push_str(g),
                None => s.push(if c.ch == '\0' { ' ' } else { c.ch }),
            }
        }
        s
    }

    pub fn selection_text(&self, sel: &Selection) -> String {
        let (a, b) = sel.ordered();
        let (lo, hi) = self.id_range();
        let mut out = String::new();
        let first = a.row.max(lo);
        let last = b.row.min(hi.saturating_sub(1));
        if first > last {
            return out;
        }
        for id in first..=last {
            let Some(row) = self.row_by_id(id) else { continue };
            let max = row.cells.len() - 1;
            let (c0, c1) = match sel.mode {
                SelMode::Lines => (0, max),
                SelMode::Block => (sel.anchor.col.min(sel.head.col), sel.anchor.col.max(sel.head.col).min(max)),
                _ => {
                    let c0 = if id == a.row { a.col } else { 0 };
                    let c1 = if id == b.row { b.col.min(max) } else { max };
                    (c0, c1)
                }
            };
            let mut line = self.row_text(&row, c0.min(max), c1);
            let full_line = c1 == max;
            if !row.wrapped || !full_line || sel.mode == SelMode::Block {
                // Trim trailing blanks for hard line ends.
                let t = line.trim_end_matches(' ').len();
                line.truncate(t);
            }
            out.push_str(&line);
            if id != last && (!row.wrapped || sel.mode == SelMode::Block) {
                out.push('\n');
            }
        }
        out
    }

    /// Word boundaries around `col` on a row (inclusive).
    pub fn word_bounds(&self, id: u64, col: usize, extra_word_chars: &str) -> (usize, usize) {
        let Some(row) = self.row_by_id(id) else { return (col, col) };
        let n = row.cells.len();
        let col = col.min(n - 1);
        let cls = |i: usize| -> u8 {
            let c = &row.cells[i];
            if c.style.attrs.has(Attrs::SPACER) {
                return 3; // joins with the wide char before it; resolved below
            }
            let ch = c.ch;
            if ch == ' ' || ch == '\0' {
                0
            } else if is_word_char(ch, extra_word_chars) {
                1
            } else {
                2
            }
        };
        let mut c = col;
        if row.cells[c].style.attrs.has(Attrs::SPACER) && c > 0 {
            c -= 1;
        }
        let k = cls(c);
        let mut s = c;
        while s > 0 && (cls(s - 1) == k || (cls(s - 1) == 3 && k != 3)) {
            s -= 1;
        }
        let mut e = c;
        while e + 1 < n && (cls(e + 1) == k || cls(e + 1) == 3) {
            e += 1;
        }
        (s, e)
    }

    /// Detect a URL at the given position. Returns (start_col, end_col, url) on a single row.
    pub fn url_at(&self, id: u64, col: usize) -> Option<(usize, usize, String)> {
        // Explicit hyperlink wins.
        let row = self.row_by_id(id)?;
        if col >= row.cells.len() {
            return None;
        }
        if let Some(h) = self.link_of(&row.cells[col]) {
            let l = row.cells[col].link;
            let mut s = col;
            while s > 0 && row.cells[s - 1].link == l {
                s -= 1;
            }
            let mut e = col;
            while e + 1 < row.cells.len() && row.cells[e + 1].link == l {
                e += 1;
            }
            return Some((s, e, h.uri.clone()));
        }
        let (text, cols) = self.row_text_with_cols(&row);
        // Byte offset of the hovered column.
        let pos = cols.iter().position(|&c| c >= col)?;
        for scheme in ["https://", "http://", "ftp://", "file://", "mailto:"] {
            let mut from = 0;
            while let Some(i) = text[from..].find(scheme) {
                let start = from + i;
                let mut end = start;
                for (j, ch) in text[start..].char_indices() {
                    if ch.is_whitespace() || "<>\"'`{}|\\^".contains(ch) {
                        break;
                    }
                    end = start + j + ch.len_utf8();
                }
                // Trim trailing punctuation, keep balanced brackets.
                let mut url = &text[start..end];
                while let Some(last) = url.chars().last() {
                    let strip = match last {
                        '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' => true,
                        ')' => url.matches(')').count() > url.matches('(').count(),
                        ']' => url.matches(']').count() > url.matches('[').count(),
                        _ => false,
                    };
                    if strip {
                        url = &url[..url.len() - last.len_utf8()];
                    } else {
                        break;
                    }
                }
                let end = start + url.len();
                if pos >= start && pos < end && url.len() > scheme.len() {
                    let s_col = cols[start];
                    let e_col = cols[(end - 1).min(cols.len() - 1)];
                    return Some((s_col, e_col, url.to_string()));
                }
                from = start + scheme.len();
            }
        }
        None
    }

    /// Search all rows for `needle`.
    pub fn find_all(&self, needle: &str, case_sensitive: bool, limit: usize) -> Vec<Match> {
        let mut out = Vec::new();
        self.find_into(needle, case_sensitive, limit, &mut out);
        out
    }

    /// Replace the results in row and column order, keeping the buffer for live search.
    pub fn find_into(&self, needle: &str, case_sensitive: bool, limit: usize, out: &mut Vec<Match>) {
        out.clear();
        if needle.is_empty() || limit == 0 {
            out.shrink_to_fit();
            return;
        }
        let mut text = String::with_capacity(self.cols);
        let mut cols = Vec::with_capacity(self.cols);
        let needle_cmp: String = if case_sensitive { needle.to_string() } else { needle.to_lowercase() };
        let (lo, hi) = self.id_range();
        for id in lo..hi {
            text.clear();
            let ascii = self.grid().ascii_line((id - lo) as usize, &mut text);
            if !ascii {
                let Some(row) = self.row_by_id(id) else { continue };
                cols.clear();
                self.fill_text(&row, &mut text, &mut cols);
            }
            if text.trim().is_empty() {
                continue;
            }
            let hay: String;
            let hay_ref: &str = if !case_sensitive && text.is_ascii() {
                text.make_ascii_lowercase();
                &text
            } else if case_sensitive {
                &text
            } else {
                // to_lowercase can change byte lengths; only use the fast path when lengths agree.
                hay = text.to_lowercase();
                if hay.len() != text.len() {
                    continue;
                }
                &hay
            };
            let mut from = 0;
            while let Some(i) = hay_ref[from..].find(&needle_cmp) {
                let s = from + i;
                let e = s + needle_cmp.len();
                let col = |i: usize| if ascii { i } else { cols[i] };
                out.push(Match { row: id, start: col(s), end: col(e - 1) });
                if out.len() >= limit {
                    return;
                }
                from = s + needle_cmp.chars().next().map_or(1, |c| c.len_utf8());
            }
        }
        if out.capacity() > 4096 && out.len() < out.capacity() / 8 {
            out.shrink_to_fit();
        }
    }
}

#[test]
fn compressed_find_matches_restored_cells() {
    let mut t = Terminal::new(3, 48, 64, crate::Theme::default());
    for i in 0..100 {
        t.advance(format!("\x1b[32mINFO\x1b[0m job {i:06} aaa\r\n\u{754c} e\u{301} INFO\r\n").as_bytes());
    }
    let (lo, hi) = t.id_range();
    let mut hits = Vec::new();
    for query in ["info", "aaa ", "aa", "00009", "e\u{301}", "\u{754c}", "none"] {
        let mut expected = Vec::new();
        for row in lo..hi {
            let (text, cols) = t.row_text_with_cols(&t.row_by_id(row).unwrap());
            let text = text.to_lowercase();
            for (i, _) in text.char_indices() {
                if text[i..].starts_with(query) {
                    expected.push(Match { row, start: cols[i], end: cols[i + query.len() - 1] });
                }
            }
        }
        t.find_into(query, false, 1000, &mut hits);
        assert_eq!(hits, expected);
    }
}
