//! Small shared helpers.

use wt_config::ColorScheme;
use wt_term::{Rgb, Theme};

pub fn theme_from_scheme(s: &ColorScheme) -> Theme {
    let c = |a: [u8; 3]| Rgb(a[0], a[1], a[2]);
    let ansi = s.ansi();
    let mut t = Theme { fg: c(s.fg()), bg: c(s.bg()), cursor: c(s.cursor()), selection_bg: c(s.selection()), ..Default::default() };
    for (dst, src) in t.ansi.iter_mut().zip(ansi.iter()) {
        *dst = c(*src);
    }
    t
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
