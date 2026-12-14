//! Drawing of the window chrome: tab bar, caption buttons, overlays.

use crate::app::*;
use crate::render::*;
use wt_term::{ProgressState, Rgb};

pub struct Chrome {
    pub base: Rgb,
    pub frame: Rgb,
    pub hover: Rgb,
    pub fg: Rgb,
    pub fg_dim: Rgb,
    pub accent: Rgb,
    pub divider: Rgb,
    pub overlay_bg: Rgb,
    pub border: Rgb,
    /// The scheme's own vivid colours (bright ANSI first), most saturated first; tabs take theirs from here.
    pub hues: Vec<Rgb>,
}

fn chroma(c: Rgb) -> f32 {
    let (hi, lo) = (c.0.max(c.1).max(c.2) as f32, c.0.min(c.1).min(c.2) as f32);
    (hi - lo) / 255.0
}

/// The scheme's vivid colours that read well on `base`, most saturated first. Greys are dropped, and so
/// is anything too close to the background in brightness (it would vanish).
fn vivid_hues(ansi: &[Rgb; 16], base: Rgb) -> Vec<Rgb> {
    let mut v: Vec<(f32, Rgb)> = [9usize, 10, 11, 12, 13, 14, 1, 2, 3, 4, 5, 6]
        .iter()
        .map(|&i| ansi[i])
        .filter(|c| chroma(*c) > 0.25 && (c.luma() - base.luma()).abs() > 0.12)
        .map(|c| (chroma(c), c))
        .collect();
    v.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out: Vec<Rgb> = Vec::new();
    for (_, c) in v {
        // keep the set varied: skip a colour that is nearly one already chosen
        if !out.iter().any(|o| (o.0 as i32 - c.0 as i32).abs() + (o.1 as i32 - c.1 as i32).abs() + (o.2 as i32 - c.2 as i32).abs() < 60) {
            out.push(c);
        }
    }
    if out.is_empty() {
        out.push(Rgb(0x4C, 0xA3, 0xFF));
    }
    out
}

pub struct FindLayout {
    pub frame: Rect,
    pub input: Rect,
    pub count: Rect,
    pub case: Rect,
    pub prev: Rect,
    pub next: Rect,
    pub close: Rect,
}

pub fn filter_items(items: &[(String, Cmd)], query: &str) -> Vec<usize> {
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    let q = query.to_lowercase();
    let mut scored: Vec<(i32, usize)> = Vec::new();
    for (i, (name, _)) in items.iter().enumerate() {
        let n = name.to_lowercase();
        if let Some(p) = n.find(&q) {
            scored.push((p as i32, i));
        } else {
            // Subsequence match.
            let mut it = n.chars();
            if q.chars().all(|c| it.any(|x| x == c)) {
                scored.push((1000, i));
            }
        }
    }
    scored.sort();
    scored.into_iter().map(|(_, i)| i).collect()
}

impl App {
    pub fn chrome(&self) -> Chrome {
        let (base, ansi) = match self.focus_pane() {
            Some(p) => {
                let t = p.term.lock().unwrap();
                (t.palette.default_bg(), t.palette.theme.ansi)
            }
            None => {
                let s = self.settings.scheme(&self.settings.color_scheme);
                let b = s.bg();
                (Rgb(b[0], b[1], b[2]), wt_term::Theme::default().ansi)
            }
        };
        let hues = vivid_hues(&ansi, base);
        let accent = Rgb::from_hex(self.settings.accent_color.trim()).unwrap_or(hues[0]);
        let dark = base.luma() < 0.4;
        let (white, black) = (Rgb(255, 255, 255), Rgb(0, 0, 0));
        // The frame is the scheme's background lifted a little and tinted with its own accent, so
        // every scheme gets a different, matching chrome rather than the same neutral grey.
        let lifted = if dark { base.blend(white, 0.09) } else { base.blend(black, 0.06) };
        let frame =
            Rgb::from_hex(self.settings.titlebar_color.trim()).unwrap_or_else(|| lifted.blend(accent, if dark { 0.10 } else { 0.07 }));
        let dark = frame.luma() < 0.4;
        let fg = if dark { Rgb(0xE6, 0xE6, 0xE6) } else { Rgb(0x1C, 0x1C, 0x1C) };
        Chrome {
            base,
            frame,
            hover: if dark { frame.blend(white, 0.09) } else { frame.blend(black, 0.08) },
            fg,
            fg_dim: fg.blend(frame, 0.45),
            accent,
            divider: (if dark { base.blend(white, 0.22) } else { base.blend(black, 0.2) }).blend(accent, 0.18),
            overlay_bg: (if dark { base.blend(white, 0.12) } else { base.blend(white, 0.6) }).blend(accent, 0.06),
            border: (if dark { base.blend(white, 0.28) } else { base.blend(black, 0.25) }).blend(accent, 0.30),
            hues,
        }
    }

    /// A tab keeps its colour for life (chosen from its id, not its position), so dragging tabs
    /// around or closing one never recolours the others.
    pub(crate) fn tab_hue(&self, ch: &Chrome, i: usize) -> Rgb {
        if let Some(c) = self.tabs.get(i).and_then(|t| t.color) {
            return c;
        }
        match self.settings.tab_colors.as_str() {
            "accent" => return ch.accent,
            "none" => return ch.fg.blend(ch.frame, 0.55),
            _ => {}
        }
        let id = self.tabs.get(i).map_or(i as u32, |t| {
            t.group.as_ref().map_or(t.id, |name| name.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)))
        });
        ch.hues[id as usize % ch.hues.len()]
    }

    pub(crate) fn fit_text(&self, s: &str, fmt: &windows::Win32::Graphics::DirectWrite::IDWriteTextFormat, max_w: f32) -> String {
        if self.renderer.text_width(s, fmt) <= max_w {
            return s.to_string();
        }
        // A shell can send a very long title. Measure only logarithmically many
        // prefixes while keeping the cuts on UTF-8 boundaries.
        let mut lo = 0;
        let mut hi = s.len();
        let mut best = String::new();
        while lo < hi {
            let mid = s.floor_char_boundary(lo + (hi - lo) / 2);
            let candidate = format!("{}\u{2026}", &s[..mid]);
            if self.renderer.text_width(&candidate, fmt) <= max_w {
                best = candidate;
                lo = s.ceil_char_boundary(mid + 1);
            } else {
                hi = mid;
            }
        }
        best
    }

    pub fn draw_all(&self, t: &Target) {
        let frame_start = std::time::Instant::now();
        self.renderer.prune_pictures();
        let ch = self.chrome();
        let alpha = self.settings.bg_alpha(self.settings.window_opacity);
        t.alpha.set(alpha);
        unsafe {
            // ClearType needs an opaque background; translucent windows use greyscale smoothing.
            t.rt.SetTextAntialiasMode(if alpha < 1.0 {
                windows::Win32::Graphics::Direct2D::D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE
            } else {
                windows::Win32::Graphics::Direct2D::D2D1_TEXT_ANTIALIAS_MODE_DEFAULT
            });
            t.rt.Clear(Some(&color_a(ch.frame, alpha)));
        }
        if !self.fullscreen {
            self.draw_titlebar(t, &ch);
        }
        let panes_start = std::time::Instant::now();
        if let Some(tab) = self.tabs.get(self.active) {
            let multi = self.rects.len() > 1;
            for (id, r) in &self.rects {
                let Some(p) = self.panes.get(id) else { continue };
                let term = p.term.lock().unwrap();
                let is_focus = *id == tab.focus;
                let find = if is_focus { p.find.as_ref() } else { None };
                let opts = DrawOpts {
                    bg_image: p
                        .eff
                        .profile
                        .background_image
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(|s| (s, p.eff.profile.background_image_opacity.unwrap_or(1.0))),
                    bg_fit: (
                        p.eff.profile.background_image_stretch_mode.as_deref().unwrap_or(""),
                        p.eff.profile.background_image_alignment.as_deref().unwrap_or(""),
                    ),
                    selection: p.selection.as_ref(),
                    matches: find.map(|f| &f.matches[..]).unwrap_or(&[]),
                    current_match: find.and_then(|f| f.current.and_then(|i| f.matches.get(i).copied())),
                    hover: p.hover,
                    focused: self.focused && is_focus,
                    cursor_on: self.blink_on || !term.modes.cursor_blink,
                    text_blink_on: self.blink_on,
                    link_underline: false,
                    scrollbar_hot: false,
                };
                t.alpha.set(self.settings.bg_alpha(p.eff.opacity));
                self.renderer.draw_terminal(t, &term, *r, self.pane_pad(p), &opts);
                t.alpha.set(alpha);
                if multi && !is_focus {
                    t.fill_rect_a(*r, term.palette.default_bg(), self.settings.inactive_pane_dim.clamp(0.0, 0.9));
                }
            }
            if multi {
                for d in &self.dividers {
                    let gap = match d.axis {
                        crate::layout::Axis::Horizontal => Rect::new(d.hit.x + 3.0, d.hit.y, d.hit.w - 6.0, d.hit.h),
                        crate::layout::Axis::Vertical => Rect::new(d.hit.x, d.hit.y + 3.0, d.hit.w, d.hit.h - 6.0),
                    };
                    t.fill_rect(gap, ch.divider);
                }
                // The focused pane glows in the tab's colour so the active split is unmistakable.
                if self.focused {
                    if let Some((_, r)) = self.rects.iter().find(|(id, _)| *id == tab.focus) {
                        let hue = self.tab_hue(&ch, self.active);
                        let s = self.scale();
                        t.glow_in(*r, 2.0 * s, hue, 0.40, 6);
                        t.stroke_rounded(Rect::new(r.x + 0.5, r.y + 0.5, r.w - 1.0, r.h - 1.0), 1.0, color_a(hue, 0.85), 1.0);
                    }
                }
                if tab.broadcast {
                    if let Some((_, r)) = self.rects.iter().find(|(id, _)| *id == tab.focus) {
                        t.fill_rect(Rect::new(r.x, r.y, r.w, 2.0), Rgb(0xE8, 0xA0, 0x30));
                    }
                }
            }
        }
        crate::wnd::DRAW_STAGES.set(((panes_start - frame_start).as_micros(), panes_start.elapsed().as_micros()));
        if self.active_is_settings() {
            self.draw_settings_page(t, &ch);
        }
        self.draw_rail_grip(t, &ch);
        self.draw_overlays(t, &ch);
        self.draw_group_targets(t, &ch);
        if !matches!(self.overlay, Overlay::Layout { .. } | Overlay::Menu { .. } | Overlay::Sessions(_)) {
            self.draw_toast(t, &ch);
        }
        if let Some((index, title)) = self.visible_tab_hint() {
            let tab = self.tab_layout().tabs[index];
            self.renderer.tab_hint(t, &title, tab, self, &ch);
        }
        if self.settings.show_fps {
            let s = self.scale();
            let msg = format!("{} fps", self.fps.get().1);
            let w = 78.0 * s;
            let r = Rect::new(self.width - w - 12.0 * s, self.height - 30.0 * s, w, 22.0 * s);
            t.rounded(r, 6.0 * s, color_a(ch.overlay_bg, 0.9));
            self.renderer.centered(t, &msg, &self.renderer.ui_small, r, color(ch.fg));
        }
    }

    pub fn find_layout(&self) -> Option<FindLayout> {
        let p = self.focus_pane()?;
        let f = p.find.as_ref()?;
        let s = self.scale();
        let w = (440.0 * s).min(p.rect.w - 24.0 * s).max(200.0 * s);
        let h = (40.0 * s).round();
        let frame = Rect::new(p.rect.x + p.rect.w - w - 14.0 * s, p.rect.y + 10.0 * s, w, h);
        let count_txt = if f.query.is_empty() {
            String::new()
        } else if f.matches.is_empty() {
            "No results".to_string()
        } else {
            format!("{} of {}", f.current.map_or(0, |i| i + 1), f.matches.len())
        };
        let cw = self.renderer.text_width(&count_txt, &self.renderer.ui_small) + 12.0 * s;
        let btn = 30.0 * s;
        let input = Rect::new(frame.x + 12.0 * s, frame.y, frame.w - cw - btn * 3.0 - 20.0 * s, frame.h);
        let count = Rect::new(input.x + input.w, frame.y, cw, frame.h);
        let bx = frame.x + frame.w - btn * 3.0 - 6.0 * s;
        Some(FindLayout {
            frame,
            input,
            count,
            case: Rect::new(bx, frame.y + 5.0 * s, btn, frame.h - 10.0 * s),
            prev: Rect::new(bx + btn, frame.y, btn * 0.8, frame.h),
            next: Rect::new(bx + btn * 1.8, frame.y, btn * 0.8, frame.h),
            close: Rect::new(bx + btn * 2.5, frame.y, btn * 0.8, frame.h),
        })
    }

    fn glyph(&self, t: &Target, g: &str, r: Rect, c: Rgb) {
        self.renderer.centered(t, g, &self.renderer.icons, r, color(c));
    }

    fn draw_titlebar(&self, t: &Target, ch: &Chrome) {
        let s = self.scale();
        let tb = self.titlebar_h();
        let l = self.tab_layout();
        // Slightly lighter at the top, melting into the frame colour: gives the bar depth.
        let dark = ch.base.luma() < 0.4;
        let lead = ch.hues.first().copied().unwrap_or(ch.frame);
        let top = if dark {
            ch.frame.blend(lead, 0.16).blend(Rgb(255, 255, 255), 0.04)
        } else {
            ch.frame.blend(lead, 0.14).blend(Rgb(255, 255, 255), 0.30)
        };
        t.vgradient_bg(Rect::new(0.0, 0.0, self.width, tb), top, ch.frame);
        if self.tab_edge() != "top" {
            let c = self.content_rect();
            let strip = match self.tab_edge() {
                "left" => Rect::new(0., c.y, c.x, c.h),
                "right" => Rect::new(c.w, c.y, self.width - c.w, c.h),
                _ => Rect::new(0., c.y + c.h, c.w, self.tab_row_h() + self.header_height()),
            };
            t.vgradient_bg(strip, top, ch.frame);
        }
        let radius = 8.0 * s;
        let hidden = self.tabs_hidden();
        for &(i, r) in &l.headers {
            let Some(name) = &self.tabs[i].group else { continue };
            let hue = self.tab_hue(ch, i);
            let target = self.drag_tab.is_some_and(|d| d.target == Some(GroupDrop::On(self.tabs[i].id)));
            let count = self.tabs.iter().filter(|tab| tab.group.as_ref() == Some(name)).count();
            let bg = if target {
                0.38
            } else if self.hover == Hit::GroupHeader(i) {
                0.25
            } else {
                0.13
            };
            t.rounded(Rect::new(r.x, r.y + 2. * s, (r.w - 2. * s).max(0.), r.h - 4. * s), 6. * s, color_a(hue, bg));
            let folded = self.folded_at(i);
            let wide = r.w >= 116. * s;
            if folded && self.tabs[self.active].group.as_ref() == Some(name) {
                t.rounded(Rect::new(r.x + 4. * s, r.y + r.h - 4. * s, (r.w - 10. * s).max(1.), 2. * s), s, color(hue));
            }
            let arrow = if folded { "\u{E76C}" } else { "\u{E70D}" };
            self.glyph(t, arrow, Rect::new(r.x, r.y, 20. * s, r.h), hue);
            if wide {
                self.glyph(t, "\u{E8B7}", Rect::new(r.x + 17. * s, r.y, 22. * s, r.h), hue);
                self.renderer.centered(
                    t,
                    &count.to_string(),
                    &self.renderer.ui_small,
                    Rect::new(r.x + r.w - 33. * s, r.y, 30. * s, r.h),
                    color(ch.fg),
                );
            }
            let label = self.group_text_rect(r, false);
            if let Overlay::InlineEdit(e) = &self.overlay {
                if e.panel.is_none() && matches!(&e.target,NameTarget::Group(old) if old==name) {
                    self.draw_inline_edit(t, ch, e, label);
                    continue;
                }
            }
            self.renderer.text(t, &self.fit_text(name, &self.renderer.ui_bold, label.w), &self.renderer.ui_bold, label, color(ch.fg));
        }
        for (i, r) in l.tabs.iter().enumerate().filter(|(_, r)| !hidden && r.w > 0.) {
            let active = i == self.active;
            let hovered = matches!(self.hover, Hit::Tab(j) | Hit::TabClose(j) if j == i);
            let hue = self.tab_hue(ch, i);
            if active {
                t.rounded(
                    Rect::new(r.x, r.y, r.w, if self.tab_edge() == "top" { r.h + radius } else { r.h }),
                    radius,
                    color_a(ch.base, t.alpha.get()),
                );
                // the tab's own colour washes down from the top edge, then a bright cap with a halo
                if self.settings.tab_glow {
                    t.push_clip(Rect::new(r.x, r.y, r.w, r.h));
                    t.vgradient(Rect::new(r.x, r.y, r.w, r.h * 0.95), hue, ch.base, 0.42);
                    t.pop_clip();
                    t.glow(Rect::new(r.x + radius, r.y, r.w - radius * 2.0, 2.0 * s), s, hue, 0.45, 7);
                }
                t.rounded(Rect::new(r.x + radius, r.y, r.w - radius * 2.0, 2.5 * s), 1.2 * s, color(hue));
            } else {
                if hovered {
                    t.rounded(Rect::new(r.x + 2.0, r.y + 2.0, r.w - 4.0, r.h - 4.0), 6.0 * s, color(ch.hover));
                }
                // a quiet sliver of the tab's colour so tabs stay tellable apart at a glance
                let a = if hovered { 0.9 } else { 0.6 };
                t.rounded(Rect::new(r.x + r.w * 0.28, r.y + 1.0, r.w * 0.44, 2.0 * s), s, color_a(hue, a));
            }
            let target = self.drag_tab.is_some_and(|d| d.target == Some(GroupDrop::On(self.tabs[i].id)));
            if target || self.marked.contains(&self.tabs[i].id) {
                let accent = if target { ch.accent } else { ch.fg };
                t.rounded(*r, 6. * s, color_a(accent, if target { 0.32 } else { 0.14 }));
                t.rounded(Rect::new(r.x + 4. * s, r.y + 6. * s, 4. * s, (r.h - 12. * s).max(1.)), 2. * s, color(accent));
            }
            let show_close = active || hovered;
            let right_pad = if show_close { l.closes[i].w + 10.0 * s } else { 10.0 * s };
            let mut title = self.tab_title(i);
            if title.is_empty() {
                title = "Terminal".into();
            }
            if self.tabs[i].broadcast {
                title = format!("⦿ {title}");
            }
            let start = r.x + 14. * s;
            let max_w = (r.w - 14. * s - right_pad).max(0.);
            let text_y = r.y;
            if self.vertical_tabs() && self.tabs[i].group.is_some() {
                t.fill_rect_a(Rect::new(l.plus.x + 3. * s, r.y - 2. * s, 1.5 * s, r.h + 2. * s), hue, 0.52);
            }
            if let Overlay::InlineEdit(e) = &self.overlay {
                if e.panel.is_none() && e.id == self.tabs[i].id && matches!(e.target, NameTarget::Tab) {
                    self.draw_inline_edit(t, ch, e, self.tab_edit_rect(*r));
                    continue;
                }
            }
            let fitted = self.fit_text(&title, &self.renderer.ui, max_w);
            let any_bell = self.tab_panes(i).iter().any(|id| self.panes.get(id).is_some_and(|p| p.bell));
            let col = if active || target || self.marked.contains(&self.tabs[i].id) { ch.fg } else { ch.fg_dim };
            self.renderer.text(t, &fitted, &self.renderer.ui, Rect::new(start, text_y, max_w + 4.0, r.h - (text_y - r.y)), color(col));
            if any_bell && !active {
                t.rounded(Rect::new(r.x + 5.0 * s, r.y + r.h / 2.0 - 2.5 * s, 5.0 * s, 5.0 * s), 2.5 * s, color(Rgb(0xE8, 0xA0, 0x30)));
            }
            if show_close {
                let cr = l.closes[i];
                if matches!(self.hover, Hit::TabClose(j) if j == i) {
                    t.rounded(cr, 4.0 * s, color(ch.hover.blend(ch.fg, 0.12)));
                }
                self.glyph(t, "\u{E711}", cr, col);
            }
            // Progress (OSC 9;4).
            let mut best: Option<(ProgressState, u8)> = None;
            for id in self.tab_panes(i) {
                if let Some(p) = self.panes.get(&id) {
                    let pr = p.term.lock().unwrap().progress;
                    if pr.0 != ProgressState::None {
                        best = Some(pr);
                    }
                }
            }
            if let Some((state, val)) = best {
                let c = match state {
                    ProgressState::Error => Rgb(0xE0, 0x4A, 0x4A),
                    ProgressState::Warning => Rgb(0xE8, 0xB0, 0x30),
                    _ => ch.accent,
                };
                let bar = Rect::new(r.x + 6.0 * s, r.y + r.h - 3.0 * s, r.w - 12.0 * s, 2.0 * s);
                t.rounded(bar, s, color_a(c, 0.25));
                let frac = if state == ProgressState::Indeterminate { 0.3 } else { val as f32 / 100.0 };
                let w = bar.w * frac.max(0.02);
                let off = if state == ProgressState::Indeterminate && !self.settings.animations {
                    (bar.w - w) / 2.0
                } else if state == ProgressState::Indeterminate {
                    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0) as f32;
                    ((ms / 1400.0).fract()) * (bar.w - w)
                } else {
                    0.0
                };
                t.rounded(Rect::new(bar.x + off, bar.y, w, bar.h), s, color(c));
            }
        }
        if let Some(at) = self.drop_hint.or_else(|| self.drag_tab.and_then(|d| d.slot)) {
            let x = match l.tabs.get(at) {
                Some(r) if !hidden => r.x,
                _ if hidden => 8.0 * s,
                _ => l.tabs.last().map_or(8.0 * s, |r| r.x + r.w),
            };
            let (y, h) = l.tabs.iter().find(|r| r.w > 0.).map_or((4.0 * s, tb - 8.0 * s), |r| (r.y + 3.0 * s, r.h - 6.0 * s));
            let mark = Rgb::from_hex(self.settings.drop_marker_color.trim()).unwrap_or(ch.accent);
            let bar = if self.vertical_tabs() {
                let y = l.tabs.get(at).map_or_else(|| l.tabs.last().map_or(l.plus.y + l.plus.h, |r| r.y + r.h), |r| r.y);
                Rect::new(l.plus.x, y - 1.5 * s, self.width - self.content_rect().w - 16. * s, 3. * s)
            } else {
                Rect::new(x - 1.5 * s, y, 3.0 * s, h)
            };
            if self.settings.tab_glow {
                t.glow(bar, s, mark, 0.5, 7);
            }
            t.rounded(bar, 1.5 * s, color(mark));
        }
        if hidden || self.separate_tab_row() || self.tab_edge() != "top" {
            // the title sits in the caption row when the tabs are not there
            let title = self.tab_title(self.active);
            let title = if title.is_empty() { "wt-rs".to_string() } else { title };
            let w = self.groups_button().x - 28.0 * s;
            self.renderer.text(
                t,
                &self.fit_text(&title, &self.renderer.ui, w),
                &self.renderer.ui,
                Rect::new(14.0 * s, 0.0, w, self.caption_h()),
                color(ch.fg_dim),
            );
        }
        if self.separate_tab_row() {
            t.fill_rect_a(Rect::new(0.0, self.caption_h(), self.width, 1.0), ch.fg, 0.06);
        }
        for (rect, glyph, hit) in
            [(l.plus, "\u{E710}", Hit::NewTab), (l.dropdown, "\u{E70D}", Hit::Dropdown)].into_iter().filter(|_| !hidden)
        {
            if self.hover == hit {
                t.rounded(Rect::new(rect.x + 1.0, rect.y + 2.0, rect.w - 2.0, rect.h - 4.0), 6.0 * s, color(ch.hover));
            }
            self.glyph(t, glyph, rect, ch.fg);
        }
        self.draw_layout_button(t, ch);
        // Caption buttons.
        let maxg = if self.maximized { "\u{E923}" } else { "\u{E922}" };
        for (rect, glyph, hit) in [(l.min, "\u{E921}", Hit::Min), (l.max, maxg, Hit::Max), (l.close, "\u{E8BB}", Hit::Close)] {
            let hot = self.hover == hit;
            let pressed = self.pressed == hit && hot;
            let mut fg = ch.fg;
            if hot {
                if hit == Hit::Close {
                    t.fill_rect(rect, if pressed { Rgb(0xB0, 0x2A, 0x1C) } else { Rgb(0xC4, 0x2B, 0x1C) });
                    fg = Rgb(255, 255, 255);
                } else {
                    t.fill_rect(rect, if pressed { ch.hover.blend(ch.fg, 0.1) } else { ch.hover });
                }
            }
            self.glyph(t, glyph, rect, fg);
        }
    }

    pub fn list_visible(&self) -> Vec<usize> {
        if let Overlay::List { items, query, .. } = &self.overlay {
            filter_items(items, query)
        } else {
            vec![]
        }
    }

    pub(crate) fn group_text_rect(&self, r: Rect, directory: bool) -> Rect {
        let s = self.scale();
        let (left, right) = if directory {
            (44., if r.w > 255. * s { 84. } else { 10. })
        } else if r.w >= 116. * s {
            (41., 32.)
        } else {
            (20., 5.)
        };
        Rect::new(r.x + left * s, r.y, (r.w - (left + right) * s).max(0.), r.h)
    }
    fn tab_edit_rect(&self, r: Rect) -> Rect {
        let pad = 6. * self.scale();
        Rect::new(r.x + pad, r.y, (r.w - 2. * pad).max(0.), r.h)
    }
    pub(crate) fn edit_location(&self, e: &crate::groups::InlineEdit) -> Option<Rect> {
        let tab = matches!(e.target, NameTarget::Tab);
        if let Some(p) = &e.panel {
            let layout = p.layout(self);
            let (_, mut r) = *layout.rows.iter().find(|(i, _)| match p.rows[*i].cmd {
                Cmd::Group(id, GroupAction::Visit) => tab && id == e.id,
                Cmd::Group(id, GroupAction::Menu) => !tab && id == e.id,
                _ => false,
            })?;
            if tab && p.query.is_empty() && self.tabs.iter().any(|t| t.id == e.id && t.group.is_some()) {
                r.x += 26. * self.scale();
                r.w = (r.w - 26. * self.scale()).max(0.);
            }
            Some(self.group_text_rect(r, true))
        } else if tab {
            let i = self.tabs.iter().position(|t| t.id == e.id)?;
            Some(self.tab_edit_rect(self.tab_layout().tabs[i]))
        } else {
            self.tab_layout()
                .headers
                .iter()
                .find(|(i, _)| matches!(&e.target,NameTarget::Group(name) if self.tabs[*i].group.as_ref()==Some(name)))
                .map(|(_, r)| self.group_text_rect(*r, false))
        }
    }
    pub(crate) fn draw_inline_edit(&self, t: &Target, ch: &Chrome, e: &crate::groups::InlineEdit, label: Rect) {
        let s = self.scale();
        let h = label.h.min(26. * s);
        let r = Rect::new(label.x - 2. * s, label.y + (label.h - h) / 2., label.w + 4. * s, h);
        t.rounded(r, 4. * s, color(ch.base));
        t.stroke_rounded(r, 4. * s, color(ch.accent), s);
        let f = &self.renderer;
        let fmt = &f.ui_bold;
        let caret = f.text_width(&e.text[..e.cursor], fmt);
        let width = f.text_width(&e.text, fmt);
        let dx = if e.selected { 0. } else { (caret + 6. * s - label.w).max(0.) };
        t.push_clip(label);
        if e.selected {
            t.fill_rect_a(Rect::new(label.x, label.y + (label.h - h) / 2. + 2. * s, width + 3. * s, h - 4. * s), ch.accent, 0.45);
        }
        f.text(t, &e.text, fmt, Rect::new(label.x + 2. * s - dx, label.y, width + 5. * s, label.h), color(ch.fg));
        if !e.selected {
            t.fill_rect(Rect::new(label.x + 2. * s + caret - dx, label.y + (label.h - 15. * s) / 2., 1.5 * s, 15. * s), ch.fg);
        }
        t.pop_clip();
    }

    fn draw_overlays(&self, t: &Target, ch: &Chrome) {
        let s = self.scale();
        let fmt = &self.renderer.ui;
        match &self.overlay {
            Overlay::None => {}
            Overlay::Sessions(p) => p.draw(self, t, ch),
            Overlay::InlineEdit(e) => {
                if let Some(p) = &e.panel {
                    p.draw(self, t, ch);
                }
            }
            Overlay::Layout { sel, opened } => self.draw_layout(t, ch, *sel, *opened),
            Overlay::Find => {
                let Some(l) = self.find_layout() else { return };
                let Some(f) = self.focus_pane().and_then(|p| p.find.as_ref()) else { return };
                let r = l.frame;
                t.rounded(Rect::new(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0), 8.0 * s, color(ch.border));
                t.rounded(r, 8.0 * s, color(ch.overlay_bg));
                let count = if f.query.is_empty() {
                    String::new()
                } else if f.matches.is_empty() {
                    "No results".to_string()
                } else {
                    format!("{} of {}", f.current.map_or(0, |i| i + 1), f.matches.len())
                };
                let shown = if f.query.is_empty() { "Find".to_string() } else { f.query.clone() };
                let tc = if f.query.is_empty() { ch.fg_dim } else { ch.fg };
                self.renderer.text(t, &shown, fmt, l.input, color(tc));
                if self.blink_on {
                    let cx = l.input.x + if f.query.is_empty() { 0.0 } else { self.renderer.text_width(&f.query, fmt) };
                    t.fill_rect(Rect::new(cx, r.y + 9.0 * s, 1.5 * s, r.h - 18.0 * s), ch.fg);
                }
                self.renderer.text(t, &count, &self.renderer.ui_small, l.count, color(ch.fg_dim));
                if f.case_sensitive {
                    t.rounded(l.case, 4.0 * s, color_a(ch.accent, 0.35));
                }
                self.renderer.centered(t, "Aa", &self.renderer.ui_small, l.case, color(ch.fg));
                self.glyph(t, "\u{E70E}", l.prev, ch.fg);
                self.glyph(t, "\u{E70D}", l.next, ch.fg);
                self.glyph(t, "\u{E711}", l.close, ch.fg);
            }
            Overlay::Rename { text, target, selected, .. } => {
                let w = (420.0 * s).min(self.width - 20.0);
                let r = Rect::new((self.width - w) / 2.0, self.titlebar_h() + 18.0 * s, w, 44.0 * s);
                t.rounded(Rect::new(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0), 8.0 * s, color(ch.border));
                t.rounded(r, 8.0 * s, color(ch.overlay_bg));
                let label = match target {
                    NameTarget::Session => "Save session",
                    NameTarget::Tab => "Tab name",

                    NameTarget::Group(_) => "Group name",
                };
                let lw = self.renderer.text_width(label, &self.renderer.ui_bold) + 10.0 * s;
                self.renderer.text(t, label, &self.renderer.ui_bold, Rect::new(r.x + 14.0 * s, r.y, lw, r.h), color(ch.fg_dim));
                let tx = r.x + 14.0 * s + lw;
                let width = (r.w - lw - 28. * s).max(0.);
                if *selected {
                    t.rounded(
                        Rect::new(tx, r.y + 10. * s, self.renderer.text_width(text, fmt).min(width), 24. * s),
                        3. * s,
                        color_a(ch.accent, 0.4),
                    );
                }
                self.renderer.text(t, text, fmt, Rect::new(tx, r.y, width, r.h), color(ch.fg));
                if self.blink_on && !selected {
                    let cx = tx + self.renderer.text_width(text, fmt);
                    t.fill_rect(Rect::new(cx, r.y + 12.0 * s, 1.5 * s, r.h - 24.0 * s), ch.fg);
                }
            }
            Overlay::Confirm { message, .. } => {
                t.fill_rect_a(Rect::new(0.0, 0.0, self.width, self.height), Rgb(0, 0, 0), 0.35);
                let w = (520.0 * s).min(self.width - 30.0);
                let h = 110.0 * s;
                let r = Rect::new((self.width - w) / 2.0, (self.height - h) / 2.0, w, h);
                t.rounded(Rect::new(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0), 10.0 * s, color(ch.border));
                t.rounded(r, 10.0 * s, color(ch.overlay_bg));
                self.renderer.text(
                    t,
                    message,
                    &self.renderer.ui_bold,
                    Rect::new(r.x + 22.0 * s, r.y + 14.0 * s, r.w - 44.0 * s, 44.0 * s),
                    color(ch.fg),
                );
                self.renderer.text(
                    t,
                    "Enter  confirm        Esc  cancel",
                    &self.renderer.ui_small,
                    Rect::new(r.x + 22.0 * s, r.y + 62.0 * s, r.w - 44.0 * s, 32.0 * s),
                    color(ch.fg_dim),
                );
            }
            Overlay::Menu { .. } => self.draw_menu(t, ch),
            Overlay::List { title, query, show_input, items, sel, anchor } => {
                let visible = filter_items(items, query);
                let row_h = (32.0 * s).round();
                let max_rows = self.list_rows(*show_input, *anchor);
                let shown = visible.len().min(max_rows);
                let input_h = if *show_input { 48.0 * s } else { 0.0 };
                let w = if anchor.is_some() { (260.0 * s).min(self.width - 10.0) } else { (600.0 * s).min(self.width - 30.0) };
                let h = input_h + shown.max(1) as f32 * row_h + 12.0 * s;
                let (x, y) = match anchor {
                    Some(a) => ((a.x.min(self.width - w - 6.0 * s)).max(6.0 * s), a.y + 2.0 * s),
                    None => ((self.width - w) / 2.0, self.titlebar_h() + 14.0 * s),
                };
                let r = Rect::new(x, y, w, h);
                t.fill_rect_a(Rect::new(r.x - 8.0, r.y - 4.0, r.w + 16.0, r.h + 20.0), Rgb(0, 0, 0), 0.0);
                t.rounded(Rect::new(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0), 10.0 * s, color(ch.border));
                t.rounded(r, 10.0 * s, color(ch.overlay_bg));
                if *show_input {
                    let shown_q = if query.is_empty() { title.clone() + "…" } else { query.clone() };
                    let tc = if query.is_empty() { ch.fg_dim } else { ch.fg };
                    self.renderer.text(t, &shown_q, fmt, Rect::new(r.x + 16.0 * s, r.y, r.w - 32.0 * s, input_h), color(tc));
                    if self.blink_on {
                        let cx = r.x + 16.0 * s + if query.is_empty() { 0.0 } else { self.renderer.text_width(query, fmt) };
                        t.fill_rect(Rect::new(cx, r.y + 12.0 * s, 1.5 * s, input_h - 24.0 * s), ch.fg);
                    }
                    t.fill_rect(Rect::new(r.x + 8.0 * s, r.y + input_h - 1.0, r.w - 16.0 * s, 1.0), ch.border);
                }
                let start = if *sel >= max_rows { sel + 1 - max_rows } else { 0 };
                for (row, vi) in visible.iter().skip(start).take(max_rows).enumerate() {
                    let rr = Rect::new(r.x + 6.0 * s, r.y + input_h + 6.0 * s + row as f32 * row_h, r.w - 12.0 * s, row_h);
                    let selected = start + row == *sel;
                    if selected {
                        t.rounded(rr, 6.0 * s, color_a(ch.accent, 0.30));
                    }
                    // colour entries get a swatch (the tab picker), so the choice is seen, not just read
                    let swatch = match &items[*vi].1 {
                        Cmd::Group(id, GroupAction::Visit) => self.tabs.iter().position(|t| t.id == *id).map(|i| self.tab_hue(ch, i)),
                        Cmd::SetTabColor(ti, c) => {
                            Some(c.unwrap_or_else(|| ch.hues[self.tabs.get(*ti).map_or(0, |t| t.id) as usize % ch.hues.len()]))
                        }
                        _ => None,
                    };
                    let mut tx = rr.x + 10.0 * s;
                    if let Some(c) = swatch {
                        let d = 14.0 * s;
                        let dot = Rect::new(rr.x + 12.0 * s, rr.y + (rr.h - d) / 2.0, d, d);
                        t.glow(dot, d / 2.0, c, 0.35, 3);
                        t.rounded(dot, d / 2.0, color(c));
                        tx += 26.0 * s;
                    }
                    self.renderer.text(t, &items[*vi].0, fmt, Rect::new(tx, rr.y, rr.w - (tx - rr.x) - 10.0 * s, rr.h), color(ch.fg));
                }
                if visible.is_empty() {
                    self.renderer.text(
                        t,
                        "No matches",
                        fmt,
                        Rect::new(r.x + 16.0 * s, r.y + input_h + 6.0 * s, r.w - 32.0 * s, row_h),
                        color(ch.fg_dim),
                    );
                }
            }
        }
    }

    pub fn dismiss_tab_hint(&mut self) {
        if matches!(self.tab_hint.take(), Some((_, _, true))) {
            self.invalidate();
        }
    }

    pub fn tick_tab_hint(&mut self) {
        if let Some((_, since, shown)) = &mut self.tab_hint {
            if !*shown && since.elapsed() >= std::time::Duration::from_millis(450) {
                *shown = true;
                self.invalidate();
            }
        }
    }

    pub fn visible_tab_hint(&self) -> Option<(usize, String)> {
        let (i, _, true) = self.tab_hint? else { return None };
        if self.tabs_hidden()
            || self.drag_tab.is_some()
            || self.mouse_buttons_down != 0
            || !matches!(self.overlay, Overlay::None | Overlay::Find)
            || i >= self.tabs.len()
            || self.hit_test(self.mouse_pos.0, self.mouse_pos.1) != Hit::Tab(i)
        {
            return None;
        }
        let title = self.tab_title(i);
        let title = if let Some(group) = &self.tabs[i].group { format!("{group}\n{title}") } else { title };
        (!title.is_empty()).then_some((i, title))
    }

    fn draw_toast(&self, t: &Target, ch: &Chrome) {
        let Some((msg, at)) = &self.toast else { return };
        let s = self.scale();
        let el = at.elapsed().as_millis() as f32;
        let fade_from = self.toast_ms() as f32 - 400.0;
        let alpha = if self.settings.animations && el > fade_from { (1.0 - (el - fade_from) / 400.0).clamp(0.0, 1.0) } else { 1.0 };
        let tw = self.renderer.text_width(msg, &self.renderer.ui) + 36.0 * s;
        let w = tw.min(self.width - 20.0);
        let h = 38.0 * s;
        let r = Rect::new((self.width - w) / 2.0, self.height - h - 28.0 * s, w, h);
        t.rounded(r, 8.0 * s, color_a(ch.overlay_bg, 0.97 * alpha));
        t.stroke_rounded(r, 8.0 * s, color_a(ch.border, alpha), 1.0);
        self.renderer.centered(t, msg, &self.renderer.ui, r, color_a(ch.fg, alpha));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_scheme_yields_visible_varied_accents() {
        for s in wt_config::schemes::builtin() {
            let theme = crate::util::theme_from_scheme(&s);
            let hues = vivid_hues(&theme.ansi, theme.bg);
            assert!(!hues.is_empty(), "{}: no accent", s.name);
            for h in &hues {
                assert!((h.luma() - theme.bg.luma()).abs() > 0.12 || hues.len() == 1, "{}: {h:?} would vanish on the background", s.name);
            }
            // the accent is the most saturated colour
            assert!(hues.iter().all(|h| chroma(*h) <= chroma(hues[0]) + 1e-6), "{}: accent not first", s.name);
        }
    }

    #[test]
    fn vivid_schemes_give_several_distinct_tab_colours() {
        let s = wt_config::schemes::builtin().into_iter().find(|s| s.name == "Tokyo Night").unwrap();
        let theme = crate::util::theme_from_scheme(&s);
        let hues = vivid_hues(&theme.ansi, theme.bg);
        assert!(hues.len() >= 4, "only {} distinct colours", hues.len());
    }

    #[test]
    fn a_grey_scheme_falls_back_to_a_default_accent() {
        let grey = [Rgb(128, 128, 128); 16];
        assert_eq!(vivid_hues(&grey, Rgb(0, 0, 0)), vec![Rgb(0x4C, 0xA3, 0xFF)]);
    }
}
