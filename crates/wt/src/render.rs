//! Direct2D / DirectWrite renderer. Works against any `ID2D1RenderTarget`
//! (the window's HWND target, or an offscreen WIC bitmap for screenshots).

use windows::core::Interface;
use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use wt_term::*;

pub fn color(c: Rgb) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.0 as f32 / 255.0, g: c.1 as f32 / 255.0, b: c.2 as f32 / 255.0, a: 1.0 }
}
pub fn color_a(c: Rgb, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.0 as f32 / 255.0, g: c.1 as f32 / 255.0, b: c.2 as f32 / 255.0, a }
}
pub fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    pub fn d2d(&self) -> D2D_RECT_F {
        rect(self.x, self.y, self.w, self.h)
    }
}

/// A render target paired with the one brush we recolour for every draw call.
pub struct Target {
    pub rt: ID2D1RenderTarget,
    pub brush: ID2D1SolidColorBrush,
    /// Opacity of background fills (window/pane backgrounds); 1.0 unless the window is translucent.
    pub alpha: std::cell::Cell<f32>,
}

impl Target {
    pub fn new(rt: ID2D1RenderTarget) -> windows::core::Result<Target> {
        unsafe {
            let brush = rt.CreateSolidColorBrush(&color_a(Rgb(255, 255, 255), 1.0), None)?;
            Ok(Target { rt, brush, alpha: std::cell::Cell::new(1.0) })
        }
    }
    pub fn fill(&self, r: D2D_RECT_F, c: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&c);
            self.rt.FillRectangle(&r, &self.brush);
        }
    }
    pub fn fill_rect(&self, r: Rect, c: Rgb) {
        self.fill(r.d2d(), color(c));
    }
    /// A background fill: honours the window's translucency. When translucent it REPLACES what is
    /// underneath (clip + Clear) instead of blending onto it; blending would stack, so a 70% pane
    /// over a 70% frame would come out ~91% opaque and hide the backdrop.
    pub fn fill_bg(&self, r: Rect, c: Rgb) {
        let a = self.alpha.get();
        if a >= 1.0 {
            self.fill(r.d2d(), color(c));
            return;
        }
        self.push_clip(r);
        unsafe { self.rt.Clear(Some(&color_a(c, a))) };
        self.pop_clip();
    }
    /// `vgradient` for backgrounds: each band replaces the pixels under it (see `fill_bg`).
    pub fn vgradient_bg(&self, r: Rect, top: Rgb, bottom: Rgb) {
        let bands = r.h.round().max(1.0) as i32;
        let bh = r.h / bands as f32;
        for i in 0..bands {
            let k = if bands > 1 { i as f32 / (bands - 1) as f32 } else { 0.0 };
            self.fill_bg(Rect::new(r.x, r.y + bh * i as f32, r.w, bh + 0.5), top.blend(bottom, k));
        }
    }
    pub fn fill_rect_a(&self, r: Rect, c: Rgb, a: f32) {
        self.fill(r.d2d(), color_a(c, a));
    }
    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: D2D1_COLOR_F, width: f32) {
        unsafe {
            self.brush.SetColor(&c);
            self.rt.DrawLine(Vector2 { x: x0, y: y0 }, Vector2 { x: x1, y: y1 }, &self.brush, width, None);
        }
    }
    pub fn rounded(&self, r: Rect, radius: f32, c: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&c);
            let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
            self.rt.FillRoundedRectangle(&rr, &self.brush);
        }
    }
    pub fn stroke_rounded(&self, r: Rect, radius: f32, c: D2D1_COLOR_F, width: f32) {
        unsafe {
            self.brush.SetColor(&c);
            let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
            self.rt.DrawRoundedRectangle(&rr, &self.brush, width, None);
        }
    }
    /// Vertical gradient from `top` to `bottom` (alpha applies to both), drawn as thin bands so it
    /// needs no gradient brush; bands are 1 device pixel high so there is no visible stepping.
    pub fn vgradient(&self, r: Rect, top: Rgb, bottom: Rgb, a: f32) {
        let bands = r.h.round().max(1.0) as i32;
        let bh = r.h / bands as f32;
        for i in 0..bands {
            let k = if bands > 1 { i as f32 / (bands - 1) as f32 } else { 0.0 };
            self.fill(rect(r.x, r.y + bh * i as f32, r.w, bh + 0.5), color_a(top.blend(bottom, k), a));
        }
    }
    /// Soft halo around `r`: `layers` rounded outlines that fade out with distance.
    pub fn glow(&self, r: Rect, radius: f32, c: Rgb, strength: f32, layers: u32) {
        self.glow_dir(r, radius, c, strength, layers, 1.0);
    }
    /// The same halo drawn inward, for a rectangle whose neighbours must not be painted over.
    pub fn glow_in(&self, r: Rect, radius: f32, c: Rgb, strength: f32, layers: u32) {
        self.glow_dir(r, radius, c, strength, layers, -1.0);
    }
    fn glow_dir(&self, r: Rect, radius: f32, c: Rgb, strength: f32, layers: u32, dir: f32) {
        for i in 0..layers {
            let k = i as f32 / layers as f32;
            let grow = (0.5 + i as f32) * dir;
            let (w, h) = (r.w + grow * 2.0, r.h + grow * 2.0);
            if w <= 2.0 || h <= 2.0 {
                break;
            }
            let rr = Rect::new(r.x - grow, r.y - grow, w, h);
            self.stroke_rounded(rr, (radius + grow).max(0.0), color_a(c, strength * (1.0 - k) * (1.0 - k)), 1.0);
        }
    }
    pub fn push_clip(&self, r: Rect) {
        unsafe { self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) }
    }
    pub fn pop_clip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() }
    }
}

pub struct FontMetrics {
    pub cell_w: f32,
    pub cell_h: f32,
    #[allow(dead_code)]
    pub baseline: f32,
}

pub struct Renderer {
    pub d2d: std::rc::Rc<ID2D1Factory>,
    pub dw: IDWriteFactory,
    regular: IDWriteTextFormat,
    bold: IDWriteTextFormat,
    italic: IDWriteTextFormat,
    bold_italic: IDWriteTextFormat,
    pub ui: IDWriteTextFormat,
    pub ui_bold: IDWriteTextFormat,
    pub ui_small: IDWriteTextFormat,
    /// Large and medium semibold headings (the settings page).
    pub ui_title: IDWriteTextFormat,
    pub ui_head: IDWriteTextFormat,
    pub icons: IDWriteTextFormat,
    pub metrics: FontMetrics,
    pub dpi: f32,
    /// Typography with ligature features switched off, when `font.ligatures` is false.
    no_ligatures: Option<IDWriteTypography>,
    /// Decoded background images, per render target (a bitmap belongs to the target that made it).
    bg_cache: std::cell::RefCell<std::collections::HashMap<(usize, String), Option<ID2D1Bitmap>>>,
    /// Sixel pictures as GPU/CPU bitmaps, by (render target, picture id).
    img_cache: std::cell::RefCell<std::collections::HashMap<(usize, u64), CachedPicture>>,
    /// Text layouts for non-ASCII graphemes (CJK, emoji, accents), by (text, style, width). Building a
    /// layout runs font fallback and colour-glyph lookup, far too slow to redo for every cell of every frame.
    ui_layouts: std::cell::RefCell<std::collections::HashMap<UiLayoutKey, IDWriteTextLayout>>,
    layout_cache: std::cell::RefCell<std::collections::HashMap<LayoutKey, IDWriteTextLayout>>,
    /// Colour emoji pre-rendered to bitmaps, by (render target, text, style, width, colour). Direct2D
    /// re-rasterises colour glyphs on every draw, which made a screen of emoji take over a second.
    emoji_cache: std::cell::RefCell<std::collections::HashMap<EmojiKey, ID2D1Bitmap>>,
    /// Glyph-run fast path for plain ASCII (see `GlyphFast`).
    fast: Option<GlyphFast>,
    /// Scratch for one run's glyph indices (reused every call; no per-frame allocation).
    scratch: std::cell::RefCell<Vec<u16>>,
}

/// ASCII drawn straight from cached glyph indices with `DrawGlyphRun`: no DirectWrite layout, shaping or
/// line breaking per run. A few hundred bytes of tables; it is what makes 360 fps frames affordable.
struct GlyphFast {
    faces: [IDWriteFontFace; 4], // regular, bold, italic, bold italic
    idx: [[u16; 95]; 4],         // glyph index of ' '..='~' per face (0 = missing)
    advances: Vec<f32>,          // cell_w, repeated
    em: f32,
    /// The font forms ligatures / contextual forms for symbol sequences, so those runs need real shaping
    /// unless `font.ligatures` is off.
    shapes_symbols: bool,
}

const MAX_FAST_RUN: usize = 1024;

fn needs_shaping(c: u16) -> bool {
    // characters that take part in programming ligatures (-> => == != <= >= :: // /* ++ www 0x ...)
    matches!(
        c as u8 as char,
        '-' | '='
            | '<'
            | '>'
            | '!'
            | '/'
            | '*'
            | ':'
            | '+'
            | '&'
            | '|'
            | '~'
            | '#'
            | '.'
            | '%'
            | '^'
            | '$'
            | '@'
            | '\\'
            | '_'
            | '?'
            | ';'
            | ','
            | 'w'
            | 'x'
            | '{'
            | '}'
            | '['
            | ']'
            | '('
            | ')'
    )
}

struct CachedPicture {
    bitmap: ID2D1Bitmap,
    source: std::sync::Weak<Vec<u8>>,
}

/// (UTF-16 text, style bits, width bits)
type UiLayoutKey = (String, usize, i32, u32, u32);
type LayoutKey = (Vec<u16>, u8, u32);
/// (render target, UTF-16 text, style bits, width bits, foreground RGB)
type EmojiKey = (usize, Vec<u16>, u8, u32, u32);

/// Graphemes drawn from colour fonts: pictographs (U+1F000 and up, as surrogate pairs), regional
/// indicators, and anything with the emoji presentation selector U+FE0F.
fn is_emoji(text: &[u16]) -> bool {
    text.iter().any(|&u| (0xD83C..=0xD83E).contains(&u) || u == 0xFE0F)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn text_format(
    dw: &IDWriteFactory,
    face: &str,
    size_px: f32,
    weight: DWRITE_FONT_WEIGHT,
    style: DWRITE_FONT_STYLE,
) -> windows::core::Result<IDWriteTextFormat> {
    unsafe {
        let name = wide(face);
        let f = dw.CreateTextFormat(PCWSTR(name.as_ptr()), None, weight, style, DWRITE_FONT_STRETCH_NORMAL, size_px, w!("en-us"))?;
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(f)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontSpec {
    pub ligatures: bool,
    pub face: String,
    pub size_pt: f32,
    #[allow(dead_code)]
    pub bold_weight: bool,
    pub line_height: f32,
}

// HWND targets on the same UI thread can share one Direct3D device. A
// dormant window must not keep the driver alive after the last active target.
thread_local! {
    static ACTIVE_FACTORY: std::cell::RefCell<std::rc::Weak<ID2D1Factory>> = const { std::cell::RefCell::new(std::rc::Weak::new()) };
}

impl Renderer {
    pub fn share_window_factory(&mut self) {
        ACTIVE_FACTORY.with(|slot| {
            let mut weak = slot.borrow_mut();
            if let Some(active) = weak.upgrade() {
                self.d2d = active;
            } else {
                *weak = std::rc::Rc::downgrade(&self.d2d);
            }
        });
    }

    pub fn new(dpi: f32, font: &FontSpec) -> windows::core::Result<Renderer> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let scale = dpi / 96.0;
            let (regular, bold, italic, bold_italic, metrics) = Self::make_fonts(&dw, font, dpi)?;
            let ui = text_format(&dw, "Segoe UI Variable Text", 12.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                .or_else(|_| text_format(&dw, "Segoe UI", 12.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL))?;
            let ui_bold = text_format(&dw, "Segoe UI", 12.0 * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL)?;
            let ui_small = text_format(&dw, "Segoe UI", 11.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)?;
            let icons = text_format(&dw, "Segoe Fluent Icons", 10.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                .or_else(|_| text_format(&dw, "Segoe MDL2 Assets", 10.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL))?;
            let heading = |px: f32| {
                text_format(&dw, "Segoe UI Variable Display", px * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL)
                    .or_else(|_| text_format(&dw, "Segoe UI", px * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL))
            };
            let ui_title = heading(28.0)?;
            let ui_head = heading(17.0)?;
            for f in [&ui, &ui_bold, &ui_small, &ui_title, &ui_head, &icons] {
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            }
            let no_ligatures = Self::typography(&dw, font.ligatures);
            let fast = Self::build_fast(&dw, font, dpi, &metrics);
            Ok(Renderer {
                d2d: std::rc::Rc::new(d2d),
                dw,
                regular,
                bold,
                italic,
                bold_italic,
                ui,
                ui_bold,
                ui_small,
                ui_title,
                ui_head,
                icons,
                metrics,
                dpi,
                no_ligatures,
                bg_cache: Default::default(),
                img_cache: Default::default(),
                ui_layouts: Default::default(),
                layout_cache: Default::default(),
                emoji_cache: Default::default(),
                fast,
                scratch: Default::default(),
            })
        }
    }

    #[allow(clippy::type_complexity)]
    fn make_fonts(
        dw: &IDWriteFactory,
        font: &FontSpec,
        dpi: f32,
    ) -> windows::core::Result<(IDWriteTextFormat, IDWriteTextFormat, IDWriteTextFormat, IDWriteTextFormat, FontMetrics)> {
        unsafe {
            let size_px = font.size_pt * dpi / 72.0;
            let face = if font.face.is_empty() { "Cascadia Mono" } else { &font.face };
            let mk = |w, s| -> windows::core::Result<IDWriteTextFormat> {
                text_format(dw, face, size_px, w, s).or_else(|_| text_format(dw, "Consolas", size_px, w, s))
            };
            let regular = mk(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)?;
            // Measure a reference glyph run to derive the cell grid.
            let sample: Vec<u16> = "0123456789".encode_utf16().collect();
            let layout = dw.CreateTextLayout(&sample, &regular, 10000.0, 10000.0)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut m)?;
            let mut lines = [DWRITE_LINE_METRICS::default(); 1];
            let mut n = 0u32;
            layout.GetLineMetrics(Some(&mut lines), &mut n)?;
            let cell_w = m.widthIncludingTrailingWhitespace / 10.0;
            let natural_h = lines[0].height;
            let cell_h = (natural_h * font.line_height.max(0.5)).ceil();
            let baseline = lines[0].baseline + (cell_h - natural_h) / 2.0;
            let bold = mk(DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL)?;
            let italic = mk(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_ITALIC)?;
            let bold_italic = mk(DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_ITALIC)?;
            for f in [&regular, &bold, &italic, &bold_italic] {
                // Uniform line spacing keeps rows on the grid even when fallback fonts kick in.
                let _ = f.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, cell_h, baseline);
            }
            Ok((regular, bold, italic, bold_italic, FontMetrics { cell_w, cell_h, baseline }))
        }
    }

    /// A typography object that disables standard/contextual ligatures and contextual alternates
    /// (how fonts like Cascadia Code build => != -> ...), or None when ligatures are wanted.
    fn typography(dw: &IDWriteFactory, ligatures: bool) -> Option<IDWriteTypography> {
        if ligatures {
            return None;
        }
        unsafe {
            let t = dw.CreateTypography().ok()?;
            for tag in [
                DWRITE_FONT_FEATURE_TAG_STANDARD_LIGATURES,
                DWRITE_FONT_FEATURE_TAG_CONTEXTUAL_LIGATURES,
                DWRITE_FONT_FEATURE_TAG_CONTEXTUAL_ALTERNATES,
            ] {
                t.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: tag, parameter: 0 }).ok()?;
            }
            Some(t)
        }
    }

    pub fn set_font(&mut self, font: &FontSpec) -> windows::core::Result<()> {
        self.ui_layouts.borrow_mut().clear();
        self.layout_cache.borrow_mut().clear();
        self.emoji_cache.borrow_mut().clear();
        self.no_ligatures = Self::typography(&self.dw, font.ligatures);
        let (r, b, i, bi, m) = Self::make_fonts(&self.dw, font, self.dpi)?;
        self.regular = r;
        self.bold = b;
        self.italic = i;
        self.bold_italic = bi;
        self.metrics = m;
        self.fast = Self::build_fast(&self.dw, font, self.dpi, &self.metrics);
        Ok(())
    }

    /// Resolve the four font faces and the ASCII glyph tables. None when anything is unusual (then
    /// every run simply takes the ordinary DirectWrite path).
    fn build_fast(dw: &IDWriteFactory, font: &FontSpec, dpi: f32, m: &FontMetrics) -> Option<GlyphFast> {
        unsafe {
            let wanted = if font.face.is_empty() { "Cascadia Mono" } else { &font.face };
            let mut coll = None;
            dw.GetSystemFontCollection(&mut coll, false).ok()?;
            let coll = coll?;
            let find = |name: &str| -> Option<IDWriteFontFamily> {
                let n = wide(name);
                let (mut i, mut exists) = (0u32, windows::core::BOOL(0));
                coll.FindFamilyName(PCWSTR(n.as_ptr()), &mut i, &mut exists).ok()?;
                if exists.as_bool() {
                    coll.GetFontFamily(i).ok()
                } else {
                    None
                }
            };
            // the same fallback the text formats use: the wanted family, else Consolas
            let fam = find(wanted).or_else(|| find("Consolas"))?;
            let mk = |w: DWRITE_FONT_WEIGHT, st: DWRITE_FONT_STYLE| {
                fam.GetFirstMatchingFont(w, DWRITE_FONT_STRETCH_NORMAL, st).ok()?.CreateFontFace().ok()
            };
            let faces = [
                mk(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)?,
                mk(DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL)?,
                mk(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_ITALIC)?,
                mk(DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_ITALIC)?,
            ];
            let mut idx = [[0u16; 95]; 4];
            let cps: Vec<u32> = (32u32..=126).collect();
            for (k, f) in faces.iter().enumerate() {
                f.GetGlyphIndices(cps.as_ptr(), cps.len() as u32, idx[k].as_mut_ptr()).ok()?;
            }
            // Does this font substitute glyphs for symbol sequences (ligatures / contextual alternates)?
            // Shape a sample with OpenType defaults and compare against the plain character->glyph map.
            let sample: Vec<u16> = "-> => == != <= >= :: // /* ++ www 0x1 ;; || <> .. </ /> ~> |> ## ::: ===".encode_utf16().collect();
            let mut shapes_symbols = true; // assume the worst if the probe cannot run
            if let Ok(an) = dw.CreateTextAnalyzer() {
                let n = sample.len();
                let (mut cmap, mut tprops, mut gidx, mut gprops) = (
                    vec![0u16; n],
                    vec![DWRITE_SHAPING_TEXT_PROPERTIES::default(); n],
                    vec![0u16; n * 3 / 2 + 16],
                    vec![DWRITE_SHAPING_GLYPH_PROPERTIES::default(); n * 3 / 2 + 16],
                );
                let mut count = 0u32;
                let an_script = DWRITE_SCRIPT_ANALYSIS { script: 0, shapes: DWRITE_SCRIPT_SHAPES_DEFAULT };
                let ok = an
                    .GetGlyphs(
                        PCWSTR(sample.as_ptr()),
                        n as u32,
                        &faces[0],
                        false,
                        false,
                        &an_script,
                        w!("en-us"),
                        None::<&IDWriteNumberSubstitution>,
                        None,
                        None,
                        0,
                        gidx.len() as u32,
                        cmap.as_mut_ptr(),
                        tprops.as_mut_ptr(),
                        gidx.as_mut_ptr(),
                        gprops.as_mut_ptr(),
                        &mut count,
                    )
                    .is_ok();
                if ok && count as usize == n {
                    let direct: Vec<u16> = sample.iter().map(|&c| idx[0][(c as usize).wrapping_sub(32).min(94)]).collect();
                    shapes_symbols = gidx[..n] != direct[..];
                }
            }
            Some(GlyphFast { faces, idx, advances: vec![m.cell_w; MAX_FAST_RUN], em: font.size_pt * dpi / 72.0, shapes_symbols })
        }
    }

    /// Draw an ASCII run through the glyph tables. False when the run must take the ordinary path.
    fn draw_ascii_fast(&self, t: &Target, text: &[u16], fmt_key: (bool, bool), x: f32, y: f32) -> bool {
        let Some(f) = &self.fast else { return false };
        if text.is_empty() || text.len() > MAX_FAST_RUN {
            return false;
        }
        if f.shapes_symbols && self.no_ligatures.is_none() && text.iter().any(|&c| needs_shaping(c)) {
            return false;
        }
        let k = match fmt_key {
            (false, false) => 0,
            (true, false) => 1,
            (false, true) => 2,
            (true, true) => 3,
        };
        let mut g = self.scratch.borrow_mut();
        g.clear();
        for &c in text {
            let gi = f.idx[k][(c as usize).wrapping_sub(32).min(94)];
            if gi == 0 {
                return false; // the font has no glyph for it: let DirectWrite fall back
            }
            g.push(gi);
        }
        unsafe {
            let run = DWRITE_GLYPH_RUN {
                fontFace: std::mem::ManuallyDrop::new(Some(f.faces[k].clone())),
                fontEmSize: f.em,
                glyphCount: g.len() as u32,
                glyphIndices: g.as_ptr(),
                glyphAdvances: f.advances.as_ptr(),
                glyphOffsets: std::ptr::null(),
                isSideways: false.into(),
                bidiLevel: 0,
            };
            t.rt.DrawGlyphRun(Vector2 { x, y: y + self.metrics.baseline }, &run, &t.brush, DWRITE_MEASURING_MODE_NATURAL);
            drop(std::mem::ManuallyDrop::into_inner(run.fontFace));
        }
        true
    }

    pub fn set_dpi(&mut self, dpi: f32, font: &FontSpec) -> windows::core::Result<()> {
        self.ui_layouts.borrow_mut().clear();
        self.dpi = dpi;
        let scale = dpi / 96.0;
        unsafe {
            self.ui = text_format(&self.dw, "Segoe UI Variable Text", 12.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                .or_else(|_| text_format(&self.dw, "Segoe UI", 12.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL))?;
            self.ui_bold = text_format(&self.dw, "Segoe UI", 12.0 * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL)?;
            self.ui_small = text_format(&self.dw, "Segoe UI", 11.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)?;
            self.icons = text_format(&self.dw, "Segoe Fluent Icons", 10.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                .or_else(|_| {
                    text_format(&self.dw, "Segoe MDL2 Assets", 10.0 * scale, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                })?;
            let heading = |px: f32| {
                text_format(&self.dw, "Segoe UI Variable Display", px * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL)
                    .or_else(|_| text_format(&self.dw, "Segoe UI", px * scale, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL))
            };
            self.ui_title = heading(28.0)?;
            self.ui_head = heading(17.0)?;
            for f in [&self.ui, &self.ui_bold, &self.ui_small, &self.ui_title, &self.ui_head, &self.icons] {
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            }
        }
        self.set_font(font)
    }

    /// Draw UI text inside `r`, vertically centred. Returns nothing; clip is the caller's job.
    // Tab captions, their fitted prefixes and the button glyphs recur
    // on every frame. Layouts belong to the font and DPI, not the target.
    fn ui_layout(&self, s: &str, fmt: &IDWriteTextFormat, width: f32, height: f32) -> Option<IDWriteTextLayout> {
        let make = || unsafe { self.dw.CreateTextLayout(&s.encode_utf16().collect::<Vec<_>>(), fmt, width, height).ok() };
        if s.len() > 256 {
            return make();
        }
        let key = (s.to_owned(), fmt.as_raw() as usize, unsafe { fmt.GetTextAlignment().0 }, width.to_bits(), height.to_bits());
        if let Some(layout) = self.ui_layouts.borrow().get(&key) {
            return Some(layout.clone());
        }
        let layout = make()?;
        let mut cache = self.ui_layouts.borrow_mut();
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(key, layout.clone());
        Some(layout)
    }

    pub fn text(&self, t: &Target, s: &str, fmt: &IDWriteTextFormat, r: Rect, c: D2D1_COLOR_F) {
        let Some(layout) = self.ui_layout(s, fmt, r.w, r.h) else { return };
        unsafe {
            t.brush.SetColor(&c);
            t.rt.DrawTextLayout(
                Vector2 { x: r.x, y: r.y },
                &layout,
                &t.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    /// Use a separate layout so wrapping never changes the tab strip's text format.
    pub fn tab_hint(&self, t: &Target, title: &str, tab: Rect, app: &crate::app::App, ch: &crate::ui::Chrome) {
        let s = app.scale();
        let below = tab.y + tab.h + 4.0 * s;
        let top = 4. * s;
        let available = app.width - 36.0 * s;
        if available < 1.0 || app.height - top < 20.0 * s {
            return;
        }
        let units: Vec<u16> = title.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dw.CreateTextLayout(&units, &self.ui, available.min(520.0 * s), app.height - top) else { return };
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK);
            let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_err() {
                return;
            }
            if m.height + 18.0 * s > app.height - top {
                let _ = layout.SetMaxWidth(available);
                if layout.GetMetrics(&mut m).is_err() {
                    return;
                }
            }
            let width = m.widthIncludingTrailingWhitespace.ceil().min(available) + 20.0 * s;
            let x = match app.tab_edge() {
                "left" => tab.x + tab.w + 12. * s,
                "right" => tab.x - width - 12. * s,
                _ => tab.x,
            }
            .min(app.width - width - 8. * s)
            .max(8. * s);
            let top = if app.vertical_tabs() {
                tab.y.min((app.height - m.height - 18. * s).max(top))
            } else if below + m.height + 18. * s <= app.height {
                below
            } else {
                (tab.y - m.height - 18. * s).max(top).min((app.height - m.height - 18. * s).max(top))
            };
            let r = Rect::new(x, top, width, (m.height.ceil() + 14.0 * s).min(app.height - top - 4.0 * s));
            t.rounded(Rect::new(x, top + 3.0 * s, width, r.h), 6.0 * s, color_a(Rgb(0, 0, 0), 0.25));
            t.rounded(r, 6.0 * s, color(ch.overlay_bg));
            t.stroke_rounded(r, 6.0 * s, color(ch.border), 1.0);
            t.brush.SetColor(&color(ch.fg));
            t.push_clip(r);
            t.rt.DrawTextLayout(Vector2 { x: x + 10.0 * s, y: top + 7.0 * s }, &layout, &t.brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            t.pop_clip();
        }
    }

    pub fn text_width(&self, s: &str, fmt: &IDWriteTextFormat) -> f32 {
        unsafe {
            if let Some(l) = self.ui_layout(s, fmt, 10000.0, 1000.0) {
                let mut m = DWRITE_TEXT_METRICS::default();
                if l.GetMetrics(&mut m).is_ok() {
                    return m.widthIncludingTrailingWhitespace;
                }
            }
        }
        s.chars().count() as f32 * 7.0
    }

    pub fn centered(&self, t: &Target, s: &str, fmt: &IDWriteTextFormat, r: Rect, c: D2D1_COLOR_F) {
        unsafe {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            self.text(t, s, fmt, r, c);
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        }
    }

    // ------------------------------------------------------------------ background image

    fn load_bitmap(&self, rt: &ID2D1RenderTarget, path: &str) -> Option<ID2D1Bitmap> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); // a no-op if this thread already has COM
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let wpath = wide(path);
            let dec = wic
                .CreateDecoderFromFilename(
                    PCWSTR(wpath.as_ptr()),
                    None,
                    windows::Win32::Foundation::GENERIC_READ,
                    WICDecodeMetadataCacheOnDemand,
                )
                .ok()?;
            let frame = dec.GetFrame(0).ok()?;
            let conv = wic.CreateFormatConverter().ok()?;
            conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)
                .ok()?;
            rt.CreateBitmapFromWicBitmap(&conv, None).ok()
        }
    }

    /// True if the image at `path` can be decoded (and is now cached for `t`).
    pub fn background_available(&self, t: &Target, path: &str) -> bool {
        let key = (t.rt.as_raw() as usize, path.to_string());
        let mut cache = self.bg_cache.borrow_mut();
        let entry = cache.entry(key).or_insert_with(|| self.load_bitmap(&t.rt, path));
        entry.is_some()
    }

    /// Draw an image file scaled to fit `dest` (aspect kept, centred). Silent if it cannot be read.
    pub fn draw_image(&self, t: &Target, path: &str, dest: Rect) {
        if !self.background_available(t, path) {
            return;
        }
        let cache = self.bg_cache.borrow();
        let Some(Some(bmp)) = cache.get(&(t.rt.as_raw() as usize, path.to_string())) else { return };
        unsafe {
            let sz = bmp.GetSize();
            if sz.width <= 0.0 || sz.height <= 0.0 {
                return;
            }
            let k = (dest.w / sz.width).min(dest.h / sz.height);
            let (w, h) = (sz.width * k, sz.height * k);
            let d = rect(dest.x + (dest.w - w) / 2.0, dest.y + (dest.h - h) / 2.0, w, h);
            t.rt.DrawBitmap(bmp, Some(&d), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
        }
    }

    // Run even on the frame after the last picture or its entire pane is deleted.
    pub fn prune_pictures(&self) {
        self.img_cache.borrow_mut().retain(|_, image| image.source.strong_count() != 0);
    }

    /// Sixel pictures that are on screen, at their cells.
    fn draw_images(&self, t: &Target, term: &Terminal, ox: f32, oy: f32) {
        let m = &self.metrics;
        let top = term.view_row_id(0) as i64;
        let mut cache = self.img_cache.borrow_mut();
        if cache.len() > 48 {
            cache.clear(); // pictures are cheap to rebuild; this only bounds memory
        }
        for pi in term.images.iter().filter(|i| i.alt == term.in_alt) {
            let frame = term.frame_image(pi);
            let img = &frame;
            let ry = pi.row_id as i64 - top;
            let rows = match pi.cells {
                Some((_, r)) => r as i64,
                None => (pi.crop.map_or(img.height as u32, |c| c.3) as f32 / m.cell_h).ceil() as i64,
            };
            if ry + rows <= 0 || ry >= term.rows as i64 {
                continue;
            }
            let key = (t.rt.as_raw() as usize, img.id);
            if let std::collections::hash_map::Entry::Vacant(e) = cache.entry(key) {
                // straight RGBA -> premultiplied BGRA
                let mut px = Vec::with_capacity(img.rgba.len());
                for c in img.rgba.as_chunks::<4>().0 {
                    let a = c[3] as u32;
                    px.extend_from_slice(&[
                        ((c[2] as u32 * a + 127) / 255) as u8,
                        ((c[1] as u32 * a + 127) / 255) as u8,
                        ((c[0] as u32 * a + 127) / 255) as u8,
                        c[3],
                    ]);
                }
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                };
                let bmp = unsafe {
                    t.rt.CreateBitmap(
                        D2D_SIZE_U { width: img.width as u32, height: img.height as u32 },
                        Some(px.as_ptr() as *const std::ffi::c_void),
                        (img.width * 4) as u32,
                        &props,
                    )
                };
                match bmp {
                    Ok(b) => {
                        e.insert(CachedPicture { bitmap: b, source: std::sync::Arc::downgrade(&img.rgba) });
                    }
                    Err(_) => continue,
                }
            }
            let Some(CachedPicture { bitmap: bmp, .. }) = cache.get(&key) else { continue };
            let x = (ox + pi.col as f32 * m.cell_w).round();
            let y = (oy + ry as f32 * m.cell_h).round();
            let (sw, sh) = pi.crop.map_or((img.width as f32, img.height as f32), |c| (c.2 as f32, c.3 as f32));
            let (dw, dh) = match pi.cells {
                Some((c, r)) => (c as f32 * m.cell_w, r as f32 * m.cell_h),
                None => (sw, sh),
            };
            let dest = rect(x, y, dw, dh);
            let src = pi.crop.map(|c| rect(c.0 as f32, c.1 as f32, c.2 as f32, c.3 as f32));
            let mode =
                if pi.cells.is_some() { D2D1_BITMAP_INTERPOLATION_MODE_LINEAR } else { D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR };
            unsafe { t.rt.DrawBitmap(bmp, Some(&dest), 1.0, mode, src.as_ref().map(|r| r as *const _)) };
        }
    }

    /// These bitmaps belong to a particular Direct2D target. Keeping them
    /// across recreation pins the previous target and can reuse stale handles.
    pub fn release_idle_layouts(&self) {
        self.layout_cache.take();
        self.ui_layouts.take();
    }

    pub fn clear_target_caches(&self) {
        self.bg_cache.borrow_mut().clear();
        self.img_cache.borrow_mut().clear();
        self.emoji_cache.borrow_mut().clear();
    }

    /// Draw the image so it covers `area` completely (uniform scale, centred, cropped).
    fn draw_background(&self, t: &Target, area: Rect, path: &str, opacity: f32, fit: (&str, &str)) {
        if !self.background_available(t, path) {
            return;
        }
        let cache = self.bg_cache.borrow();
        let Some(Some(bmp)) = cache.get(&(t.rt.as_raw() as usize, path.to_string())) else { return };
        unsafe {
            let sz = bmp.GetSize();
            if sz.width <= 0.0 || sz.height <= 0.0 {
                return;
            }
            let (x, y, w, h) = place_picture((sz.width, sz.height), (area.w, area.h), fit.0, fit.1);
            let dest = rect(area.x + x, area.y + y, w, h);
            t.push_clip(area);
            t.rt.DrawBitmap(bmp, Some(&dest), opacity.clamp(0.0, 1.0), D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            t.pop_clip();
        }
    }

    // ------------------------------------------------------------------ terminal drawing

    /// Draw a terminal into `area` (pixel coordinates). `pad` is inner padding.
    pub fn draw_terminal(&self, t: &Target, term: &Terminal, area: Rect, pad: f32, o: &DrawOpts) {
        let m = &self.metrics;
        let pal = &term.palette;
        let default_bg = if term.modes.reverse_video { pal.default_fg() } else { pal.default_bg() };
        let default_fg = if term.modes.reverse_video { pal.default_bg() } else { pal.default_fg() };
        t.fill_bg(area, default_bg);
        if let Some((path, op)) = o.bg_image {
            self.draw_background(t, area, path, op, o.bg_fit);
        }
        let ox = (area.x + pad).round();
        let oy = (area.y + pad).round();
        t.push_clip(area);
        unsafe { t.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED) };

        let sel_bg = Rgb(pal.theme.selection_bg.0, pal.theme.selection_bg.1, pal.theme.selection_bg.2);
        let cursor_pos = if term.display_offset == 0 && term.modes.cursor_visible { Some((term.cx, term.cy)) } else { None };
        let mut run: Vec<u16> = Vec::with_capacity(term.cols + 8);
        let mut info = Vec::with_capacity(term.cols);

        for y in 0..term.rows {
            let row = term.view_row(y);
            let row_id = term.view_row_id(y);
            let py = (oy + y as f32 * m.cell_h).round();
            let ncols = term.cols.min(row.cells.len());

            // Resolve per-cell colours once.
            info.clear();
            let mut matches = &o.matches[o.matches.partition_point(|m| m.row < row_id)..];
            for (x, cell) in row.cells.iter().take(ncols).enumerate() {
                let (mut fg, mut bg, mut bg_def) = self.resolve(term, cell, default_fg, default_bg);
                let selected = o.selection.is_some_and(|s| s.contains(row_id, x));
                let matched = highlight_at(&mut matches, row_id, x);
                if matched {
                    let cur = o.current_match.is_some_and(|mm| mm.row == row_id && x >= mm.start && x <= mm.end);
                    bg = if cur { Rgb(0xFF, 0x99, 0x00) } else { Rgb(0xE5, 0xC0, 0x7B) };
                    fg = Rgb(0x10, 0x10, 0x10);
                    bg_def = false;
                }
                if selected {
                    bg = sel_bg;
                    bg_def = false;
                    fg = contrast_fg(sel_bg, fg, default_bg);
                }
                if let Some((cx, cy)) = cursor_pos {
                    if o.focused && o.cursor_on && cy == y && cx == x && matches!(term.cursor_shape, CursorShape::Block) {
                        let cc = pal.cursor();
                        bg = cc;
                        bg_def = false;
                        fg = contrast_fg(cc, default_bg, default_fg);
                    }
                }
                info.push((fg, bg, bg_def));
            }

            // Background runs.
            let mut x = 0;
            while x < ncols {
                if info[x].2 {
                    x += 1;
                    continue;
                }
                let bg = info[x].1;
                let start = x;
                while x < ncols && !info[x].2 && info[x].1 == bg {
                    x += 1;
                }
                let x0 = (ox + start as f32 * m.cell_w).round();
                let x1 = (ox + x as f32 * m.cell_w).round();
                t.fill(rect(x0, py, x1 - x0, m.cell_h), color(bg));
            }

            // Text.
            unsafe { t.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            let mut x = 0;
            while x < ncols {
                let cell = &row.cells[x];
                let a = cell.style.attrs;
                if a.has(Attrs::SPACER) || a.has(Attrs::WRAP_PAD) {
                    x += 1;
                    continue;
                }
                let hidden = a.has(Attrs::HIDDEN) || (a.has(Attrs::BLINK) && !o.text_blink_on);
                if cell.is_empty_glyph() || hidden {
                    x += 1;
                    continue;
                }
                let cell_x = ox + x as f32 * m.cell_w;
                if cell.comb == 0
                    && self.draw_special(
                        t,
                        cell.ch,
                        rect(cell_x.round(), py, ((ox + (x + cell.width()) as f32 * m.cell_w).round() - cell_x.round()).max(1.0), m.cell_h),
                        info[x].0,
                        info[x].1,
                    )
                {
                    x += cell.width();
                    continue;
                }
                let ascii_run = cell.comb == 0 && !a.has(Attrs::WIDE) && (' '..='~').contains(&cell.ch);
                let (fg, _, _) = info[x];
                let fmt_key = (a.has(Attrs::BOLD) && !is_bright_mapped(cell), a.has(Attrs::ITALIC));
                if ascii_run {
                    run.clear();
                    let start = x;
                    let mut end = x;
                    let mut last_non_space = x;
                    while end < ncols {
                        let c2 = &row.cells[end];
                        let a2 = c2.style.attrs;
                        if c2.comb != 0 || a2.has(Attrs::WIDE) || a2.has(Attrs::SPACER) || !(' '..='~').contains(&c2.ch) {
                            break;
                        }
                        if info[end].0 != fg || (a2.has(Attrs::BOLD) && !is_bright_mapped(c2), a2.has(Attrs::ITALIC)) != fmt_key {
                            break;
                        }
                        if a2.has(Attrs::HIDDEN) || (a2.has(Attrs::BLINK) && !o.text_blink_on) {
                            break;
                        }
                        run.push(c2.ch as u16);
                        if c2.ch != ' ' {
                            last_non_space = end;
                        }
                        end += 1;
                    }
                    run.truncate(last_non_space - start + 1);
                    self.draw_text_run(t, &run, fmt_key, fg, cell_x, py, run.len() as f32 * m.cell_w + m.cell_w);
                    x = end.max(last_non_space + 1);
                } else {
                    let s: String = match term.grapheme(cell) {
                        Some(g) => g.to_string(),
                        None => cell.ch.to_string(),
                    };
                    let w: Vec<u16> = s.encode_utf16().collect();
                    let wcells = cell.width();
                    self.draw_text_run(t, &w, fmt_key, fg, cell_x, py, wcells as f32 * m.cell_w + m.cell_w);
                    x += wcells;
                }
            }
            unsafe { t.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED) };

            // Decorations (underline, strike, overline, hyperlinks).
            let mut x = 0;
            while x < ncols {
                let cell = &row.cells[x];
                let a = cell.style.attrs;
                let hovered = o.hover.is_some_and(|h| h.row == row_id && x >= h.start && x <= h.end);
                let has_link = cell.link != 0;
                let ul = a.0 & Attrs::ANY_UNDERLINE != 0 || hovered || (has_link && o.link_underline);
                if !(ul || a.has(Attrs::STRIKE) || a.has(Attrs::OVERLINE)) {
                    x += 1;
                    continue;
                }
                let start = x;
                let key = (a.0 & (Attrs::ANY_UNDERLINE | Attrs::STRIKE | Attrs::OVERLINE), cell.style.ul, info[x].0, hovered, has_link);
                x += 1;
                while x < ncols {
                    let c2 = &row.cells[x];
                    let h2 = o.hover.is_some_and(|h| h.row == row_id && x >= h.start && x <= h.end);
                    let k2 = (
                        c2.style.attrs.0 & (Attrs::ANY_UNDERLINE | Attrs::STRIKE | Attrs::OVERLINE),
                        c2.style.ul,
                        info[x].0,
                        h2,
                        c2.link != 0,
                    );
                    if k2 != key {
                        break;
                    }
                    x += 1;
                }
                let x0 = ox + start as f32 * m.cell_w;
                let x1 = ox + x as f32 * m.cell_w;
                let col = if cell.style.ul != Color::Default { pal.resolve(cell.style.ul, true) } else { info[start].0 };
                let th = (m.cell_h / 16.0).round().max(1.0);
                let ul_y = (py + m.cell_h - th - (m.cell_h * 0.08).round()).round();
                if hovered {
                    t.fill(rect(x0.round(), ul_y, (x1 - x0).round(), th), color(Rgb(0x4F, 0xA8, 0xFF)));
                } else if a.has(Attrs::UNDERLINE) || (has_link && o.link_underline) {
                    t.fill(rect(x0.round(), ul_y, (x1 - x0).round(), th), color(col));
                } else if a.has(Attrs::DOUBLE_UL) {
                    t.fill(rect(x0.round(), ul_y, (x1 - x0).round(), th), color(col));
                    t.fill(rect(x0.round(), ul_y - 2.0 * th, (x1 - x0).round(), th), color(col));
                } else if a.has(Attrs::CURLY_UL) {
                    let amp = (m.cell_h / 14.0).max(1.0);
                    let mut px = x0;
                    unsafe { t.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
                    while px < x1 {
                        let nx = (px + 1.0).min(x1);
                        let ph = |xx: f32| ul_y - amp + amp * ((xx - x0) / m.cell_w * std::f32::consts::TAU).sin();
                        t.line(px, ph(px) + amp, nx, ph(nx) + amp, color(col), th);
                        px = nx;
                    }
                    unsafe { t.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED) };
                } else if a.has(Attrs::DOTTED_UL) || a.has(Attrs::DASHED_UL) {
                    let (on, off) = if a.has(Attrs::DOTTED_UL) { (th, th) } else { (th * 3.0, th * 2.0) };
                    let mut px = x0;
                    while px < x1 {
                        t.fill(rect(px.round(), ul_y, on.min(x1 - px), th), color(col));
                        px += on + off;
                    }
                }
                if a.has(Attrs::STRIKE) {
                    t.fill(rect(x0.round(), (py + m.cell_h * 0.52).round(), (x1 - x0).round(), th), color(info[start].0));
                }
                if a.has(Attrs::OVERLINE) {
                    t.fill(rect(x0.round(), py, (x1 - x0).round(), th), color(info[start].0));
                }
            }
        }

        if !term.images.is_empty() {
            self.draw_images(t, term, ox, oy);
        }

        // Non-block cursor shapes (and the hollow block when unfocused).
        if let Some((cx, cy)) = cursor_pos {
            let cc = pal.cursor();
            let px = (ox + cx as f32 * m.cell_w).round();
            let py = (oy + cy as f32 * m.cell_h).round();
            let wcells = term.view_row(cy).cells.get(cx).map_or(1, |c| c.width()) as f32;
            let cw = (m.cell_w * wcells).round();
            let th = (m.cell_h / 12.0).round().clamp(1.0, 3.0);
            let is_block = matches!(term.cursor_shape, CursorShape::Block);
            if !o.focused {
                // Hollow box when the pane isn't focused.
                let r = Rect::new(px, py, cw, m.cell_h);
                t.fill(rect(r.x, r.y, r.w, 1.0), color(cc));
                t.fill(rect(r.x, r.y + r.h - 1.0, r.w, 1.0), color(cc));
                t.fill(rect(r.x, r.y, 1.0, r.h), color(cc));
                t.fill(rect(r.x + r.w - 1.0, r.y, 1.0, r.h), color(cc));
            } else if o.cursor_on && !is_block {
                match term.cursor_shape {
                    CursorShape::Bar => t.fill(rect(px, py, th.max(2.0 * self.dpi / 96.0).round(), m.cell_h), color(cc)),
                    CursorShape::Underline => t.fill(rect(px, py + m.cell_h - th, cw, th), color(cc)),
                    CursorShape::EmptyBlock => {
                        let r = Rect::new(px, py, cw, m.cell_h);
                        t.fill(rect(r.x, r.y, r.w, 1.0), color(cc));
                        t.fill(rect(r.x, r.y + r.h - 1.0, r.w, 1.0), color(cc));
                        t.fill(rect(r.x, r.y, 1.0, r.h), color(cc));
                        t.fill(rect(r.x + r.w - 1.0, r.y, 1.0, r.h), color(cc));
                    }
                    CursorShape::Block => {}
                }
            }
        }

        // Scrollbar.
        let sb = term.scrollback_len();
        if sb > 0 && !term.in_alt {
            let total = (sb + term.rows) as f32;
            let track_h = area.h - 8.0;
            let thumb_h = (term.rows as f32 / total * track_h).max(24.0 * self.dpi / 96.0).min(track_h);
            let pos = (sb - term.display_offset.min(sb)) as f32 / sb as f32;
            let thumb_y = area.y + 4.0 + pos * (track_h - thumb_h);
            let bw = 6.0 * self.dpi / 96.0;
            let alpha = if term.display_offset > 0 || o.scrollbar_hot { 0.55 } else { 0.22 };
            let inv = if default_bg.luma() > 0.5 { Rgb(0, 0, 0) } else { Rgb(255, 255, 255) };
            unsafe { t.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            t.rounded(Rect::new(area.x + area.w - bw - 2.0, thumb_y, bw, thumb_h), bw / 2.0, color_a(inv, alpha));
        }

        unsafe { t.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        t.pop_clip();
    }

    fn resolve(&self, term: &Terminal, cell: &Cell, default_fg: Rgb, default_bg: Rgb) -> (Rgb, Rgb, bool) {
        let pal = &term.palette;
        let a = cell.style.attrs;
        let mut fg_c = cell.style.fg;
        // "Bold as bright" for the first eight indexed colours.
        if a.has(Attrs::BOLD) {
            if let Color::Indexed(i) = fg_c {
                if i < 8 {
                    fg_c = Color::Indexed(i + 8);
                }
            }
        }
        let mut fg = match fg_c {
            Color::Default => default_fg,
            c => pal.resolve(c, true),
        };
        let mut bg = match cell.style.bg {
            Color::Default => default_bg,
            c => pal.resolve(c, false),
        };
        let mut bg_def = cell.style.bg == Color::Default;
        if a.has(Attrs::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
            bg_def = false;
        }
        if a.has(Attrs::DIM) {
            fg = fg.blend(bg, 0.45);
        }
        (fg, bg, bg_def)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_run(&self, t: &Target, text: &[u16], fmt_key: (bool, bool), fg: Rgb, x: f32, y: f32, max_w: f32) {
        let fmt = match fmt_key {
            (false, false) => &self.regular,
            (true, false) => &self.bold,
            (false, true) => &self.italic,
            (true, true) => &self.bold_italic,
        };
        unsafe {
            t.brush.SetColor(&color(fg));
            if text.iter().all(|&c| (32..=126).contains(&c)) && self.draw_ascii_fast(t, text, fmt_key, x, y) {
                return;
            }
            let r = rect(x, y, max_w + 4.0, self.metrics.cell_h);
            // Short runs (one grapheme: the usual non-ASCII case) reuse a cached layout.
            if text.len() <= 16 {
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                let style = fmt_key.0 as u8 | (fmt_key.1 as u8) << 1;
                let Some(layout) = self.cached_layout(text, fmt, style, w, h) else { return };
                if is_emoji(text) {
                    if let Some(bmp) = self.emoji_bitmap(t, text, style, &layout, w, h, fg) {
                        t.rt.DrawBitmap(&bmp, Some(&r), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                        return;
                    }
                }
                t.rt.DrawTextLayout(
                    Vector2 { x: r.left, y: r.top },
                    &layout,
                    &t.brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_NO_SNAP,
                );
                return;
            }
            if let Some(typo) = &self.no_ligatures {
                if let Ok(layout) = self.dw.CreateTextLayout(text, fmt, r.right - r.left, r.bottom - r.top) {
                    let _ = layout.SetTypography(typo, DWRITE_TEXT_RANGE { startPosition: 0, length: text.len() as u32 });
                    t.rt.DrawTextLayout(
                        Vector2 { x: r.left, y: r.top },
                        &layout,
                        &t.brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_NO_SNAP,
                    );
                    return;
                }
            }
            t.rt.DrawText(
                text,
                fmt,
                &r,
                &t.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_NO_SNAP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn cached_layout(&self, text: &[u16], fmt: &IDWriteTextFormat, style: u8, w: f32, h: f32) -> Option<IDWriteTextLayout> {
        let key = (text.to_vec(), style, w.to_bits());
        let mut cache = self.layout_cache.borrow_mut();
        if let Some(l) = cache.get(&key) {
            return Some(l.clone());
        }
        if cache.len() >= 2048 {
            cache.clear(); // bounded: a few MB at most
        }
        let layout = unsafe { self.dw.CreateTextLayout(text, fmt, w, h) }.ok()?;
        if let Some(typo) = &self.no_ligatures {
            unsafe {
                let _ = layout.SetTypography(typo, DWRITE_TEXT_RANGE { startPosition: 0, length: text.len() as u32 });
            }
        }
        cache.insert(key, layout.clone());
        Some(layout)
    }

    /// Render a colour glyph once into a bitmap the size of its cells, then reuse it.
    #[allow(clippy::too_many_arguments)]
    fn emoji_bitmap(
        &self,
        t: &Target,
        text: &[u16],
        style: u8,
        layout: &IDWriteTextLayout,
        w: f32,
        h: f32,
        fg: Rgb,
    ) -> Option<ID2D1Bitmap> {
        let key = (t.rt.as_raw() as usize, text.to_vec(), style, w.to_bits(), (fg.0 as u32) << 16 | (fg.1 as u32) << 8 | fg.2 as u32);
        let mut cache = self.emoji_cache.borrow_mut();
        if let Some(b) = cache.get(&key) {
            return Some(b.clone());
        }
        if cache.len() >= 1024 {
            cache.clear();
        }
        unsafe {
            let size = D2D_SIZE_F { width: w.ceil(), height: h.ceil() };
            let brt = t.rt.CreateCompatibleRenderTarget(Some(&size), None, None, D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE).ok()?;
            brt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE); // transparent target: no ClearType
            let brush = brt.CreateSolidColorBrush(&color(fg), None).ok()?;
            brt.BeginDraw();
            brt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            brt.DrawTextLayout(
                Vector2 { x: 0.0, y: 0.0 },
                layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_NO_SNAP,
            );
            brt.EndDraw(None, None).ok()?;
            let bmp = brt.GetBitmap().ok()?;
            cache.insert(key, bmp.clone());
            Some(bmp)
        }
    }

    /// Procedurally draw box-drawing and block-element characters so they tile
    /// seamlessly regardless of font. Returns true if handled.
    fn draw_special(&self, t: &Target, ch: char, r: D2D_RECT_F, fg: Rgb, bg: Rgb) -> bool {
        let cp = ch as u32;
        let (x, y, w, h) = (r.left, r.top, r.right - r.left, r.bottom - r.top);
        let fgc = color(fg);
        match cp {
            0x2580..=0x259F => {
                let fill = |l: f32, tp: f32, rr: f32, b: f32| {
                    let x0 = (x + w * l).round();
                    let x1 = (x + w * rr).round();
                    let y0 = (y + h * tp).round();
                    let y1 = (y + h * b).round();
                    t.fill(rect(x0, y0, x1 - x0, y1 - y0), fgc);
                };
                match cp {
                    0x2580 => fill(0.0, 0.0, 1.0, 0.5),
                    0x2581..=0x2588 => {
                        let n = (cp - 0x2580) as f32 / 8.0;
                        fill(0.0, 1.0 - n, 1.0, 1.0)
                    }
                    0x2589..=0x258F => {
                        let n = (0x2590 - cp) as f32 / 8.0;
                        fill(0.0, 0.0, n, 1.0)
                    }
                    0x2590 => fill(0.5, 0.0, 1.0, 1.0),
                    0x2591..=0x2593 => {
                        let a = (cp - 0x2590) as f32 * 0.25;
                        t.fill(rect(x, y, w, h), color(bg.blend(fg, a)));
                    }
                    0x2594 => fill(0.0, 0.0, 1.0, 0.125),
                    0x2595 => fill(0.875, 0.0, 1.0, 1.0),
                    0x2596 => fill(0.0, 0.5, 0.5, 1.0),
                    0x2597 => fill(0.5, 0.5, 1.0, 1.0),
                    0x2598 => fill(0.0, 0.0, 0.5, 0.5),
                    0x2599 => {
                        fill(0.0, 0.0, 0.5, 0.5);
                        fill(0.0, 0.5, 1.0, 1.0)
                    }
                    0x259A => {
                        fill(0.0, 0.0, 0.5, 0.5);
                        fill(0.5, 0.5, 1.0, 1.0)
                    }
                    0x259B => {
                        fill(0.0, 0.0, 1.0, 0.5);
                        fill(0.0, 0.5, 0.5, 1.0)
                    }
                    0x259C => {
                        fill(0.0, 0.0, 1.0, 0.5);
                        fill(0.5, 0.5, 1.0, 1.0)
                    }
                    0x259D => fill(0.5, 0.0, 1.0, 0.5),
                    0x259E => {
                        fill(0.5, 0.0, 1.0, 0.5);
                        fill(0.0, 0.5, 0.5, 1.0)
                    }
                    0x259F => {
                        fill(0.5, 0.0, 1.0, 0.5);
                        fill(0.0, 0.5, 1.0, 1.0)
                    }
                    _ => return false,
                }
                true
            }
            0x2500..=0x257F => {
                let Some((l, rr, u, d)) = box_arms(cp) else { return false };
                let t1 = (h / 14.0).round().max(1.0);
                let t2 = (t1 * 2.0).max(t1 + 1.0);
                let thick = |k: u8| match k {
                    1 => t1,
                    2 => t2,
                    _ => t1,
                };
                let cx = x + (w / 2.0).floor();
                let cy = y + (h / 2.0).floor();
                // Half-extent of the perpendicular strokes: arms must reach across them.
                let half = |k: u8| match k {
                    0 => 0.0,
                    3 => t1 + t1 / 2.0 + 1.0,
                    k => thick(k) / 2.0,
                };
                let hx = half(u).max(half(d)); // vertical strokes' half width
                let hy = half(l).max(half(rr)); // horizontal strokes' half height
                let hline = |k: u8, x0: f32, x1: f32| {
                    if k == 0 {
                        return;
                    }
                    if k == 3 {
                        let off = t1 + 0.5;
                        t.fill(rect(x0.round(), (cy - off).round(), (x1 - x0).round(), t1), fgc);
                        t.fill(rect(x0.round(), (cy + off - t1 + 1.0).round(), (x1 - x0).round(), t1), fgc);
                    } else {
                        let th = thick(k);
                        t.fill(rect(x0.round(), (cy - th / 2.0 + 0.5).round(), (x1 - x0).round(), th), fgc);
                    }
                };
                let vline = |k: u8, y0: f32, y1: f32| {
                    if k == 0 {
                        return;
                    }
                    if k == 3 {
                        let off = t1 + 0.5;
                        t.fill(rect((cx - off).round(), y0.round(), t1, (y1 - y0).round()), fgc);
                        t.fill(rect((cx + off - t1 + 1.0).round(), y0.round(), t1, (y1 - y0).round()), fgc);
                    } else {
                        let th = thick(k);
                        t.fill(rect((cx - th / 2.0 + 0.5).round(), y0.round(), th, (y1 - y0).round()), fgc);
                    }
                };
                hline(l, x, cx + hx);
                hline(rr, cx - hx, x + w);
                vline(u, y, cy + hy);
                vline(d, cy - hy, y + h);
                true
            }
            _ => false,
        }
    }
}

fn is_bright_mapped(cell: &Cell) -> bool {
    matches!(cell.style.fg, Color::Indexed(i) if i < 8)
}

fn contrast_fg(bg: Rgb, preferred: Rgb, alt: Rgb) -> Rgb {
    let ratio = |a: Rgb, b: Rgb| {
        let (la, lb) = (a.luma() + 0.05, b.luma() + 0.05);
        if la > lb {
            la / lb
        } else {
            lb / la
        }
    };
    if ratio(bg, preferred) >= 3.0 {
        preferred
    } else if ratio(bg, alt) >= 3.0 {
        alt
    } else if bg.luma() > 0.4 {
        Rgb(0, 0, 0)
    } else {
        Rgb(255, 255, 255)
    }
}

/// (left, right, up, down): 0 none, 1 light, 2 heavy, 3 double.
fn box_arms(cp: u32) -> Option<(u8, u8, u8, u8)> {
    Some(match cp {
        0x2500 | 0x2504 | 0x2508 | 0x254C => (1, 1, 0, 0),
        0x2501 | 0x2505 | 0x2509 | 0x254D => (2, 2, 0, 0),
        0x2502 | 0x2506 | 0x250A | 0x254E => (0, 0, 1, 1),
        0x2503 | 0x2507 | 0x250B | 0x254F => (0, 0, 2, 2),
        0x250C => (0, 1, 0, 1),
        0x250D => (0, 2, 0, 1),
        0x250E => (0, 1, 0, 2),
        0x250F => (0, 2, 0, 2),
        0x2510 => (1, 0, 0, 1),
        0x2511 => (2, 0, 0, 1),
        0x2512 => (1, 0, 0, 2),
        0x2513 => (2, 0, 0, 2),
        0x2514 => (0, 1, 1, 0),
        0x2515 => (0, 2, 1, 0),
        0x2516 => (0, 1, 2, 0),
        0x2517 => (0, 2, 2, 0),
        0x2518 => (1, 0, 1, 0),
        0x2519 => (2, 0, 1, 0),
        0x251A => (1, 0, 2, 0),
        0x251B => (2, 0, 2, 0),
        0x251C => (0, 1, 1, 1),
        0x251D => (0, 2, 1, 1),
        0x251E => (0, 1, 2, 1),
        0x251F => (0, 1, 1, 2),
        0x2520 => (0, 1, 2, 2),
        0x2521 => (0, 2, 2, 1),
        0x2522 => (0, 2, 1, 2),
        0x2523 => (0, 2, 2, 2),
        0x2524 => (1, 0, 1, 1),
        0x2525 => (2, 0, 1, 1),
        0x2526 => (1, 0, 2, 1),
        0x2527 => (1, 0, 1, 2),
        0x2528 => (1, 0, 2, 2),
        0x2529 => (2, 0, 2, 1),
        0x252A => (2, 0, 1, 2),
        0x252B => (2, 0, 2, 2),
        0x252C => (1, 1, 0, 1),
        0x252D => (2, 1, 0, 1),
        0x252E => (1, 2, 0, 1),
        0x252F => (2, 2, 0, 1),
        0x2530 => (1, 1, 0, 2),
        0x2531 => (2, 1, 0, 2),
        0x2532 => (1, 2, 0, 2),
        0x2533 => (2, 2, 0, 2),
        0x2534 => (1, 1, 1, 0),
        0x2535 => (2, 1, 1, 0),
        0x2536 => (1, 2, 1, 0),
        0x2537 => (2, 2, 1, 0),
        0x2538 => (1, 1, 2, 0),
        0x2539 => (2, 1, 2, 0),
        0x253A => (1, 2, 2, 0),
        0x253B => (2, 2, 2, 0),
        0x253C => (1, 1, 1, 1),
        0x253D => (2, 1, 1, 1),
        0x253E => (1, 2, 1, 1),
        0x253F => (2, 2, 1, 1),
        0x2540 => (1, 1, 2, 1),
        0x2541 => (1, 1, 1, 2),
        0x2542 => (1, 1, 2, 2),
        0x2543 => (2, 1, 2, 1),
        0x2544 => (1, 2, 2, 1),
        0x2545 => (2, 1, 1, 2),
        0x2546 => (1, 2, 1, 2),
        0x2547 => (2, 2, 2, 1),
        0x2548 => (2, 2, 1, 2),
        0x2549 => (2, 1, 2, 2),
        0x254A => (1, 2, 2, 2),
        0x254B => (2, 2, 2, 2),
        0x2550 => (3, 3, 0, 0),
        0x2551 => (0, 0, 3, 3),
        0x2552 => (0, 3, 0, 1),
        0x2553 => (0, 1, 0, 3),
        0x2554 => (0, 3, 0, 3),
        0x2555 => (3, 0, 0, 1),
        0x2556 => (1, 0, 0, 3),
        0x2557 => (3, 0, 0, 3),
        0x2558 => (0, 3, 1, 0),
        0x2559 => (0, 1, 3, 0),
        0x255A => (0, 3, 3, 0),
        0x255B => (3, 0, 1, 0),
        0x255C => (1, 0, 3, 0),
        0x255D => (3, 0, 3, 0),
        0x255E => (0, 3, 1, 1),
        0x255F => (0, 1, 3, 3),
        0x2560 => (0, 3, 3, 3),
        0x2561 => (3, 0, 1, 1),
        0x2562 => (1, 0, 3, 3),
        0x2563 => (3, 0, 3, 3),
        0x2564 => (3, 3, 0, 1),
        0x2565 => (1, 1, 0, 3),
        0x2566 => (3, 3, 0, 3),
        0x2567 => (3, 3, 1, 0),
        0x2568 => (1, 1, 3, 0),
        0x2569 => (3, 3, 3, 0),
        0x256A => (3, 3, 1, 1),
        0x256B => (1, 1, 3, 3),
        0x256C => (3, 3, 3, 3),
        0x256D => (0, 1, 0, 1),
        0x256E => (1, 0, 0, 1),
        0x256F => (1, 0, 1, 0),
        0x2570 => (0, 1, 1, 0),
        0x2574 => (1, 0, 0, 0),
        0x2575 => (0, 0, 1, 0),
        0x2576 => (0, 1, 0, 0),
        0x2577 => (0, 0, 0, 1),
        0x2578 => (2, 0, 0, 0),
        0x2579 => (0, 0, 2, 0),
        0x257A => (0, 2, 0, 0),
        0x257B => (0, 0, 0, 2),
        0x257C => (1, 2, 0, 0),
        0x257D => (0, 0, 1, 2),
        0x257E => (2, 1, 0, 0),
        0x257F => (0, 0, 2, 1),
        _ => return None,
    })
}

pub struct DrawOpts<'a> {
    /// Background image (path, opacity 0..1) drawn behind the text, uniform-to-fill.
    pub bg_image: Option<(&'a str, f32)>,
    /// How the picture is sized and where it sits: stretch mode, alignment (Windows Terminal's words).
    pub bg_fit: (&'a str, &'a str),
    pub selection: Option<&'a Selection>,
    pub matches: &'a [Match],
    pub current_match: Option<Match>,
    pub hover: Option<Match>,
    pub focused: bool,
    pub cursor_on: bool,
    pub text_blink_on: bool,
    pub link_underline: bool,
    pub scrollbar_hot: bool,
}

/// Where a picture of `pic` size goes in an area of `area` size: (x, y, w, h) within the area.
/// `stretch`: "none" (its own size), "fill" (the area's, whatever its shape), "uniform" (all of it
/// visible), anything else "uniformToFill" (the area covered). `align`: "center", an edge or a corner.
pub fn place_picture(pic: (f32, f32), area: (f32, f32), stretch: &str, align: &str) -> (f32, f32, f32, f32) {
    let (w, h) = match stretch {
        "none" => pic,
        "fill" => area,
        "uniform" => {
            let k = (area.0 / pic.0).min(area.1 / pic.1);
            (pic.0 * k, pic.1 * k)
        }
        _ => {
            let k = (area.0 / pic.0).max(area.1 / pic.1);
            (pic.0 * k, pic.1 * k)
        }
    };
    let a = align.to_ascii_lowercase();
    let x = if a.contains("left") {
        0.0
    } else if a.contains("right") {
        area.0 - w
    } else {
        (area.0 - w) / 2.0
    };
    let y = if a.contains("top") {
        0.0
    } else if a.contains("bottom") {
        area.1 - h
    } else {
        (area.1 - h) / 2.0
    };
    (x, y, w, h)
}

#[cfg(test)]
mod picture_tests {
    use super::place_picture;

    #[test]
    fn a_picture_is_sized_and_placed_as_windows_terminal_would() {
        // the default covers the area, centred
        assert_eq!(place_picture((100.0, 50.0), (400.0, 400.0), "uniformToFill", "center"), (-200.0, 0.0, 800.0, 400.0));
        assert_eq!(place_picture((100.0, 50.0), (400.0, 400.0), "", ""), (-200.0, 0.0, 800.0, 400.0));
        // uniform shows all of it
        assert_eq!(place_picture((100.0, 50.0), (400.0, 400.0), "uniform", "center"), (0.0, 100.0, 400.0, 200.0));
        assert_eq!(place_picture((100.0, 50.0), (400.0, 400.0), "uniform", "bottomRight"), (0.0, 200.0, 400.0, 200.0));
        assert_eq!(place_picture((100.0, 50.0), (400.0, 400.0), "uniform", "top"), (0.0, 0.0, 400.0, 200.0));
        // none keeps its size
        assert_eq!(place_picture((100.0, 50.0), (400.0, 400.0), "none", "bottomRight"), (300.0, 350.0, 100.0, 50.0));
        assert_eq!(place_picture((100.0, 50.0), (400.0, 400.0), "none", "topLeft"), (0.0, 0.0, 100.0, 50.0));
        assert_eq!(place_picture((100.0, 50.0), (400.0, 400.0), "none", "left"), (0.0, 175.0, 100.0, 50.0));
        // fill takes the area's shape
        assert_eq!(place_picture((100.0, 50.0), (400.0, 300.0), "fill", "bottomRight"), (0.0, 0.0, 400.0, 300.0));
    }
}

// Find results are ordered by row then start column. Advance once per
// expired interval, including when successive matches overlap.
fn highlight_at(matches: &mut &[Match], row: u64, x: usize) -> bool {
    while matches.first().is_some_and(|m| m.row == row && m.end < x) {
        *matches = &matches[1..];
    }
    matches.first().is_some_and(|m| m.row == row && m.start <= x)
}

#[test]
fn ui_layout_reuses_matching_geometry_and_resets_on_dpi_change() {
    let font = crate::app::font_spec(&wt_config::Settings::default(), 0.);
    let mut r = Renderer::new(96., &font).unwrap();
    let first = r.ui_layout("tab", &r.ui, 120., 20.).unwrap();
    assert_eq!(first, r.ui_layout("tab", &r.ui, 120., 20.).unwrap());
    assert_ne!(first, r.ui_layout("tab", &r.ui, 110., 20.).unwrap());
    unsafe {
        r.ui.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER).unwrap();
    }
    assert_ne!(first, r.ui_layout("tab", &r.ui, 120., 20.).unwrap());
    for i in 0..300 {
        r.ui_layout(&format!("tab {i}"), &r.ui, 120., 20.).unwrap();
    }
    assert!(r.ui_layouts.borrow().len() <= 256);
    r.set_dpi(144., &font).unwrap();
    assert!(r.ui_layouts.borrow().is_empty());
}

#[test]
fn search_sweep_matches_linear_scan() {
    let hits = [(1, 2, 4), (1, 3, 6), (1, 8, 8), (3, 0, 9), (3, 4, 6)].map(|(row, start, end)| Match { row, start, end });
    for row in 0..5 {
        let mut rest = &hits[hits.partition_point(|m| m.row < row)..];
        for x in 0..12 {
            assert_eq!(highlight_at(&mut rest, row, x), hits.iter().any(|m| m.row == row && (m.start..=m.end).contains(&x)));
        }
    }
}
