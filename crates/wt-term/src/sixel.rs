//! Sixel graphics: decoding a DCS `q` stream into an RGBA bitmap.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A decoded picture (straight RGBA, row by row).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Image {
    pub id: u64,
    pub width: usize,
    pub height: usize,
    pub rgba: Arc<Vec<u8>>,
}

/// Largest picture we accept, per side and in total pixels.
pub const MAX_SIDE: usize = 4096;
pub const MAX_PIXELS: usize = 4096 * 2048;

struct Canvas {
    w: usize,
    h: usize,
    data: Vec<u8>, // RGBA, stride = w
}

impl Canvas {
    fn grow(&mut self, nw: usize, nh: usize) -> bool {
        let (nw, nh) = (nw.max(self.w), nh.max(self.h));
        if nw > MAX_SIDE || nh > MAX_SIDE || nw * nh > MAX_PIXELS {
            return false;
        }
        if nw == self.w && nh == self.h {
            return true;
        }
        let mut d = vec![0u8; nw * nh * 4];
        for y in 0..self.h {
            d[y * nw * 4..y * nw * 4 + self.w * 4].copy_from_slice(&self.data[y * self.w * 4..(y + 1) * self.w * 4]);
        }
        self.data = d;
        self.w = nw;
        self.h = nh;
        true
    }
}

/// The VT340 power-on palette, in percent.
const DEFAULT_PALETTE: [(u8, u8, u8); 16] = [
    (0, 0, 0),
    (20, 20, 80),
    (80, 13, 13),
    (20, 80, 20),
    (80, 20, 80),
    (20, 80, 80),
    (80, 80, 20),
    (53, 53, 53),
    (26, 26, 26),
    (33, 33, 60),
    (60, 26, 26),
    (33, 60, 33),
    (60, 33, 60),
    (33, 60, 60),
    (60, 60, 33),
    (80, 80, 80),
];

fn pct(v: u32) -> u8 {
    ((v.min(100) * 255 + 50) / 100) as u8
}

/// DEC's HLS (hue 0 = blue, in degrees; lightness and saturation in percent) to RGB.
fn hls(h: u32, l: u32, s: u32) -> [u8; 3] {
    let h = ((h % 360) + 240) % 360;
    let (l, s) = (l.min(100) as f32 / 100.0, s.min(100) as f32 / 100.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h as f32 / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [((r + m) * 255.0).round() as u8, ((g + m) * 255.0).round() as u8, ((b + m) * 255.0).round() as u8]
}

fn number(data: &[u8], i: &mut usize) -> Option<u32> {
    let start = *i;
    let mut v: u32 = 0;
    while *i < data.len() && data[*i].is_ascii_digit() {
        v = v.saturating_mul(10).saturating_add((data[*i] - b'0') as u32);
        *i += 1;
    }
    if *i == start {
        None
    } else {
        Some(v)
    }
}

/// Decode the data of a sixel DCS (everything after the `q`). Returns None for an empty or
/// oversized picture.
pub fn decode(data: &[u8]) -> Option<Image> {
    let mut palette = [[0u8; 3]; 256];
    for (i, p) in DEFAULT_PALETTE.iter().enumerate() {
        palette[i] = [pct(p.0 as u32), pct(p.1 as u32), pct(p.2 as u32)];
    }
    let mut cv = Canvas { w: 0, h: 0, data: Vec::new() };
    let (mut x, mut y) = (0usize, 0usize);
    let mut cur = 0usize;
    let mut i = 0;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    while i < data.len() {
        let b = data[i];
        match b {
            b'"' => {
                i += 1;
                let _pan = number(data, &mut i);
                let mut vals = [0u32; 3];
                for v in vals.iter_mut() {
                    if i < data.len() && data[i] == b';' {
                        i += 1;
                        *v = number(data, &mut i).unwrap_or(0);
                    }
                }
                let (ph, pv) = (vals[1] as usize, vals[2] as usize);
                if ph > 0 && pv > 0 && !cv.grow(ph, pv) {
                    return None;
                }
            }
            b'#' => {
                i += 1;
                let idx = number(data, &mut i).unwrap_or(0) as usize % 256;
                if i < data.len() && data[i] == b';' {
                    i += 1;
                    let pu = number(data, &mut i).unwrap_or(0);
                    let mut c = [0u32; 3];
                    for v in c.iter_mut() {
                        if i < data.len() && data[i] == b';' {
                            i += 1;
                            *v = number(data, &mut i).unwrap_or(0);
                        }
                    }
                    palette[idx] = if pu == 1 { hls(c[0], c[1], c[2]) } else { [pct(c[0]), pct(c[1]), pct(c[2])] };
                }
                cur = idx;
            }
            b'!' => {
                i += 1;
                let n = number(data, &mut i).unwrap_or(1).max(1) as usize;
                if i < data.len() && (b'?'..=b'~').contains(&data[i]) {
                    let bits = data[i] - b'?';
                    i += 1;
                    if !paint(&mut cv, &palette[cur], x, y, n, bits) {
                        return None;
                    }
                    x += n;
                    max_x = max_x.max(x);
                    max_y = max_y.max(y + 6);
                }
            }
            b'$' => {
                x = 0;
                i += 1;
            }
            b'-' => {
                x = 0;
                y += 6;
                i += 1;
            }
            b'?'..=b'~' => {
                if !paint(&mut cv, &palette[cur], x, y, 1, b - b'?') {
                    return None;
                }
                x += 1;
                max_x = max_x.max(x);
                max_y = max_y.max(y + 6);
                i += 1;
            }
            _ => i += 1,
        }
    }
    let (w, h) = (max_x.max(cv.w.min(max_x.max(1))), max_y.max(1));
    let (w, h) = (w.max(max_x), h.max(max_y));
    if max_x == 0 || max_y == 0 || !cv.grow(w, h) {
        return None;
    }
    // crop to what was painted
    let mut out = vec![0u8; max_x * max_y * 4];
    for row in 0..max_y.min(cv.h) {
        let n = max_x.min(cv.w);
        out[row * max_x * 4..row * max_x * 4 + n * 4].copy_from_slice(&cv.data[row * cv.w * 4..row * cv.w * 4 + n * 4]);
    }
    Some(Image { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), width: max_x, height: max_y, rgba: Arc::new(out) })
}

fn paint(cv: &mut Canvas, rgb: &[u8; 3], x: usize, y: usize, n: usize, bits: u8) -> bool {
    if bits == 0 {
        // nothing to draw, but the canvas still has to cover the column
        return cv.grow(x + n, y + 6);
    }
    if !cv.grow(x + n, y + 6) {
        return false;
    }
    for bit in 0..6 {
        if bits & (1 << bit) != 0 {
            let row = y + bit;
            for col in x..x + n {
                let o = (row * cv.w + col) * 4;
                cv.data[o] = rgb[0];
                cv.data[o + 1] = rgb[1];
                cv.data[o + 2] = rgb[2];
                cv.data[o + 3] = 255;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(img: &Image, x: usize, y: usize) -> [u8; 4] {
        let o = (y * img.width + x) * 4;
        [img.rgba[o], img.rgba[o + 1], img.rgba[o + 2], img.rgba[o + 3]]
    }

    #[test]
    fn decodes_a_two_colour_picture() {
        // #1 red, #2 green; "~" = all six bits; "!3~" repeats; "-" starts the next band of six
        let img = decode(b"#1;2;100;0;0#2;2;0;100;0#1~~#2!2~-#1~").unwrap();
        assert_eq!((img.width, img.height), (4, 12));
        assert_eq!(px(&img, 0, 0), [255, 0, 0, 255]);
        assert_eq!(px(&img, 1, 5), [255, 0, 0, 255]);
        assert_eq!(px(&img, 2, 0), [0, 255, 0, 255]);
        assert_eq!(px(&img, 3, 5), [0, 255, 0, 255]);
        assert_eq!(px(&img, 0, 6), [255, 0, 0, 255]);
        assert_eq!(px(&img, 3, 6)[3], 0, "unpainted pixels are transparent");
    }

    #[test]
    fn single_bits_land_on_the_right_row() {
        // 'A' = value 2 = bit 1 only (the second row of the band)
        let img = decode(b"#0A").unwrap();
        assert_eq!((img.width, img.height), (1, 6));
        assert_eq!(px(&img, 0, 0)[3], 0);
        assert_eq!(px(&img, 0, 1)[3], 255);
    }

    #[test]
    fn dollar_returns_to_the_left_and_overpaints_with_another_colour() {
        let img = decode(b"#1;2;100;0;0#2;2;0;0;100#1!4~$#2!2~").unwrap();
        assert_eq!(img.width, 4);
        assert_eq!(px(&img, 0, 0), [0, 0, 255, 255]);
        assert_eq!(px(&img, 3, 0), [255, 0, 0, 255]);
    }

    #[test]
    fn raster_attributes_set_the_minimum_size() {
        let img = decode(b"\"1;1;10;12#0~").unwrap();
        assert_eq!((img.width, img.height), (1, 6), "the picture is cropped to what was painted");
        assert!(decode(b"").is_none());
    }

    #[test]
    fn hls_colours_follow_dec_hue_order() {
        // DEC: hue 0 is blue, 120 is red, 240 is green
        assert_eq!(hls(0, 50, 100), [0, 0, 255]);
        assert_eq!(hls(120, 50, 100), [255, 0, 0]);
        assert_eq!(hls(240, 50, 100), [0, 255, 0]);
    }

    #[test]
    fn absurd_sizes_are_refused() {
        assert!(decode(b"\"1;1;100000;100000#0~").is_none());
        assert!(decode(b"!99999999~").is_none());
    }
}
