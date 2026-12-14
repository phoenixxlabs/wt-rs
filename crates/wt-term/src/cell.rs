//! Cells, styles and rows.

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Attrs(pub u16);

impl Attrs {
    pub const BOLD: u16 = 1 << 0;
    pub const DIM: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const UNDERLINE: u16 = 1 << 3;
    pub const DOUBLE_UL: u16 = 1 << 4;
    pub const CURLY_UL: u16 = 1 << 5;
    pub const DOTTED_UL: u16 = 1 << 6;
    pub const DASHED_UL: u16 = 1 << 7;
    pub const BLINK: u16 = 1 << 8;
    pub const INVERSE: u16 = 1 << 9;
    pub const HIDDEN: u16 = 1 << 10;
    pub const STRIKE: u16 = 1 << 11;
    pub const OVERLINE: u16 = 1 << 12;
    /// First half of a double-width character.
    pub const WIDE: u16 = 1 << 13;
    /// Second half of a double-width character (holds no glyph).
    pub const SPACER: u16 = 1 << 14;
    /// Blank cell left at the end of a soft-wrapped row because a wide char didn't fit.
    pub const WRAP_PAD: u16 = 1 << 15;

    pub const ANY_UNDERLINE: u16 = Self::UNDERLINE | Self::DOUBLE_UL | Self::CURLY_UL | Self::DOTTED_UL | Self::DASHED_UL;

    #[inline]
    pub fn has(self, f: u16) -> bool {
        self.0 & f != 0
    }
    #[inline]
    pub fn set(&mut self, f: u16, on: bool) {
        if on {
            self.0 |= f
        } else {
            self.0 &= !f
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub ul: Color,
    pub attrs: Attrs,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub struct Cell {
    pub ch: char,
    /// Index+1 into the terminal's grapheme table (extra combining scalars); 0 = none.
    pub comb: u32,
    /// Index+1 into the terminal's hyperlink table; 0 = none.
    pub link: u32,
    pub style: Style,
}

impl Default for Cell {
    fn default() -> Self {
        Cell { ch: ' ', comb: 0, link: 0, style: Style::default() }
    }
}

impl Cell {
    #[inline]
    pub fn blank(style: Style) -> Cell {
        Cell { ch: ' ', comb: 0, link: 0, style: Style { fg: Color::Default, bg: style.bg, ul: Color::Default, attrs: Attrs(0) } }
    }
    #[inline]
    pub fn is_blank(&self) -> bool {
        self.ch == ' ' && self.comb == 0 && self.link == 0 && self.style == Style::default()
    }
    /// Blank with no visible content (may have a background colour).
    #[inline]
    pub fn is_empty_glyph(&self) -> bool {
        (self.ch == ' ' || self.ch == '\0') && self.comb == 0
    }
    #[inline]
    pub fn width(&self) -> usize {
        if self.style.attrs.has(Attrs::WIDE) {
            2
        } else {
            1
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// True when this row soft-wraps into the next one.
    pub wrapped: bool,
}

impl Row {
    pub fn new(cols: usize) -> Row {
        Row { cells: vec![Cell::default(); cols], wrapped: false }
    }
    pub fn blank_with(cols: usize, style: Style) -> Row {
        Row { cells: vec![Cell::blank(style); cols], wrapped: false }
    }
    pub fn is_blank(&self) -> bool {
        !self.wrapped && self.cells.iter().all(|c| c.is_blank())
    }
    pub fn resize_plain(&mut self, cols: usize) {
        self.cells.resize(cols, Cell::default());
    }
}
