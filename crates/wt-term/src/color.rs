//! Palette, theme and colour resolution.

use crate::cell::Color;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn from_hex(s: &str) -> Option<Rgb> {
        let s = s.trim().trim_start_matches('#');
        match s.len() {
            6 => {
                let v = u32::from_str_radix(s, 16).ok()?;
                Some(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
            }
            3 => {
                let v = u32::from_str_radix(s, 16).ok()?;
                let r = ((v >> 8) & 0xF) as u8;
                let g = ((v >> 4) & 0xF) as u8;
                let b = (v & 0xF) as u8;
                Some(Rgb(r * 17, g * 17, b * 17))
            }
            _ => None,
        }
    }
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
    /// Relative luminance (0..1), good enough for contrast decisions.
    pub fn luma(self) -> f32 {
        fn lin(c: u8) -> f32 {
            let c = c as f32 / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * lin(self.0) + 0.7152 * lin(self.1) + 0.0722 * lin(self.2)
    }
    pub fn blend(self, other: Rgb, t: f32) -> Rgb {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Theme {
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
    pub selection_bg: Rgb,
    pub ansi: [Rgb; 16],
}

impl Default for Theme {
    fn default() -> Self {
        // Campbell, Windows Terminal's default scheme.
        Theme {
            fg: Rgb(0xCC, 0xCC, 0xCC),
            bg: Rgb(0x0C, 0x0C, 0x0C),
            cursor: Rgb(0xFF, 0xFF, 0xFF),
            selection_bg: Rgb(0xFF, 0xFF, 0xFF),
            ansi: [
                Rgb(0x0C, 0x0C, 0x0C),
                Rgb(0xC5, 0x0F, 0x1F),
                Rgb(0x13, 0xA1, 0x0E),
                Rgb(0xC1, 0x9C, 0x00),
                Rgb(0x00, 0x37, 0xDA),
                Rgb(0x88, 0x17, 0x98),
                Rgb(0x3A, 0x96, 0xDD),
                Rgb(0xCC, 0xCC, 0xCC),
                Rgb(0x76, 0x76, 0x76),
                Rgb(0xE7, 0x48, 0x56),
                Rgb(0x16, 0xC6, 0x0C),
                Rgb(0xF9, 0xF1, 0xA5),
                Rgb(0x3B, 0x78, 0xFF),
                Rgb(0xB4, 0x00, 0x9E),
                Rgb(0x61, 0xD6, 0xD6),
                Rgb(0xF2, 0xF2, 0xF2),
            ],
        }
    }
}

/// Standard xterm 6x6x6 cube + 24 grays for indices 16..=255.
pub fn xterm_256(i: u8) -> Rgb {
    match i {
        16..=231 => {
            let n = i - 16;
            let lvl = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Rgb(lvl(n / 36), lvl((n / 6) % 6), lvl(n % 6))
        }
        232..=255 => {
            let v = 8 + (i - 232) * 10;
            Rgb(v, v, v)
        }
        _ => Rgb(0, 0, 0),
    }
}

/// A live palette: the theme plus any runtime OSC 4/10/11/12 overrides.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Palette {
    pub theme: Theme,
    pub overrides: Vec<Option<Rgb>>, // 256 entries
    pub fg_override: Option<Rgb>,
    pub bg_override: Option<Rgb>,
    pub cursor_override: Option<Rgb>,
}

impl Palette {
    pub fn new(theme: Theme) -> Self {
        Palette { theme, overrides: vec![None; 256], fg_override: None, bg_override: None, cursor_override: None }
    }
    pub fn indexed(&self, i: u8) -> Rgb {
        if let Some(c) = self.overrides[i as usize] {
            return c;
        }
        if i < 16 {
            self.theme.ansi[i as usize]
        } else {
            xterm_256(i)
        }
    }
    pub fn default_fg(&self) -> Rgb {
        self.fg_override.unwrap_or(self.theme.fg)
    }
    pub fn default_bg(&self) -> Rgb {
        self.bg_override.unwrap_or(self.theme.bg)
    }
    pub fn cursor(&self) -> Rgb {
        self.cursor_override.unwrap_or(self.theme.cursor)
    }
    pub fn resolve(&self, c: Color, is_fg: bool) -> Rgb {
        match c {
            Color::Default => {
                if is_fg {
                    self.default_fg()
                } else {
                    self.default_bg()
                }
            }
            Color::Indexed(i) => self.indexed(i),
            Color::Rgb(r, g, b) => Rgb(r, g, b),
        }
    }
    pub fn reset_overrides(&mut self) {
        self.overrides.iter_mut().for_each(|o| *o = None);
        self.fg_override = None;
        self.bg_override = None;
        self.cursor_override = None;
    }
}

/// Parse an X11-style colour spec as used by OSC 4/10/11: `rgb:RR/GG/BB`, `#RRGGBB`.
pub fn parse_x11_color(s: &str) -> Option<Rgb> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("rgb:") {
        let mut it = rest.split('/');
        let mut comp = || -> Option<u8> {
            let p = it.next()?;
            if p.is_empty() || p.len() > 4 {
                return None;
            }
            let v = u32::from_str_radix(p, 16).ok()?;
            let max = (1u32 << (4 * p.len())) - 1;
            Some(((v * 255 + max / 2) / max) as u8)
        };
        let (r, g, b) = (comp()?, comp()?, comp()?);
        return Some(Rgb(r, g, b));
    }
    if let Some(h) = s.strip_prefix('#') {
        if h.len() == 6 || h.len() == 3 {
            return Rgb::from_hex(s);
        }
        if h.len() == 12 {
            let c = |i: usize| u16::from_str_radix(&h[i..i + 4], 16).ok().map(|v| (v >> 8) as u8);
            return Some(Rgb(c(0)?, c(4)?, c(8)?));
        }
    }
    None
}

pub fn format_x11_color(c: Rgb) -> String {
    format!("rgb:{0:02x}{0:02x}/{1:02x}{1:02x}/{2:02x}{2:02x}", c.0, c.1, c.2)
}
