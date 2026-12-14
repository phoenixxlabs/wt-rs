//! The layout control stays in the caption when the tab strip moves.
use crate::{
    app::{App, Hit, Overlay},
    render::{color, color_a, Rect, Target},
    settings_page::{Page, SettingsUi},
    ui::Chrome,
};
use std::time::{Duration, Instant};
use wt_term::Rgb;

const EDGES: [&str; 4] = ["top", "left", "right", "bottom"];
const LABELS: [&str; 4] = ["Top", "Left", "Right", "Bottom"];
const OPEN: Duration = Duration::from_millis(135);

pub struct RailDrag {
    start_x: f32,
    start_width: f32,
    preview: f32,
    right: bool,
}

impl App {
    // Keep the preferred width when a temporarily small window constrains it.
    fn clamp_rail(&self, width: f32) -> f32 {
        let s = self.scale();
        let min = (96. * s).min(self.width / 2.);
        let max = (self.width - 160. * s).max(min);
        width.clamp(min, max).round()
    }

    pub(crate) fn rail_width(&self) -> f32 {
        self.clamp_rail(self.rail_drag.as_ref().map_or(self.settings.sidebar_width as f32 * self.scale(), |d| d.preview))
    }

    pub(crate) fn rail_grip(&self) -> Option<Rect> {
        if !self.vertical_tabs() {
            return None;
        }
        let c = self.content_rect();
        let left = self.tab_edge() == "left";
        let edge = if left { c.x } else { c.x + c.w };
        let w = (7. * self.scale()).round();
        // Include the precise boundary on either side without covering tab buttons.
        let extra = (2. * self.scale()).round();
        Some(Rect::new(if left { edge - w } else { edge - extra }, c.y, w + extra, c.h))
    }

    pub(crate) fn start_rail_drag(&mut self, x: f32) {
        let width = self.rail_width();
        self.rail_drag = Some(RailDrag { start_x: x, start_width: width, preview: width, right: self.tab_edge() == "right" });
        self.cursor_kind = 3;
        self.invalidate();
    }

    pub(crate) fn resize_rail(&mut self, x: f32) {
        let Some(d) = &self.rail_drag else { return };
        let delta = if d.right { d.start_x - x } else { x - d.start_x };
        let preview = self.clamp_rail(d.start_width + delta);
        if preview != d.preview {
            self.rail_drag.as_mut().unwrap().preview = preview;
            self.relayout();
        }
    }

    pub(crate) fn end_rail_drag(&mut self, save: bool) {
        let Some(d) = self.rail_drag.take() else { return };
        self.cursor_kind = 0;
        if save && d.preview != d.start_width {
            let width = (d.preview / self.scale()).round() as u32;
            self.set_setting(None, "sidebarWidth", &width.max(96).to_string());
        }
        self.relayout();
    }

    pub(crate) fn draw_rail_grip(&self, t: &Target, ch: &Chrome) {
        let Some(r) = self.rail_grip() else { return };
        let hot = self.hover == Hit::RailGrip || self.rail_drag.is_some();
        let s = self.scale();
        let tint = if hot { ch.accent } else { ch.fg };
        let x = r.x + r.w / 2.;
        let h = (40. * s).min(r.h);
        t.fill_rect_a(Rect::new(x, r.y, s, r.h), tint, if hot { 0.6 } else { 0.1 });
        t.rounded(Rect::new(x - s, r.y + (r.h - h) / 2., 3. * s, h), 1.5 * s, color_a(tint, if hot { 1. } else { 0.42 }));
    }

    fn selected_edge(&self) -> usize {
        EDGES.iter().position(|&e| e == self.settings.tab_position).unwrap_or(0)
    }
    pub fn layout_button(&self) -> Rect {
        let s = self.scale();
        let width = if self.width >= 570. * s { 98. } else { 36. } * s;
        Rect::new(self.width - 3. * (46. * s).round() - width - 4. * s, 0., width, self.caption_h())
    }
    pub fn groups_button(&self) -> Rect {
        let r = self.layout_button();
        Rect::new(r.x - r.w, 0., r.w, r.h)
    }
    pub fn layout_panel(&self) -> Rect {
        let s = self.scale();
        let button = self.layout_button();
        let width = (340. * s).min(self.width - 16. * s).max(1.);
        let x = (button.x + button.w - width).max(8. * s);
        Rect::new(x, self.caption_h() + 4. * s, width, 172. * s)
    }
    pub(crate) fn layout_items(&self) -> [Rect; 6] {
        let s = self.scale();
        let p = self.layout_panel();
        let w = (p.w - 42. * s) / 4.;
        std::array::from_fn(|i| {
            if i < 4 {
                Rect::new(p.x + 12. * s + i as f32 * (w + 6. * s), p.y + 35. * s, w, 60. * s)
            } else {
                Rect::new(p.x + 8. * s, p.y + (103. + 31. * (i - 4) as f32) * s, p.w - 16. * s, 31. * s)
            }
        })
    }
    pub fn layout_item(&self, x: f32, y: f32) -> Option<usize> {
        self.layout_items().iter().position(|r| r.contains(x, y))
    }
    pub fn open_layout(&mut self) {
        self.arm_animation();
        self.dismiss_tab_hint();
        self.overlay = Overlay::Layout { sel: self.selected_edge(), opened: self.settings.animations.then(Instant::now) };
        self.invalidate();
    }
    pub fn tick_layout(&mut self) -> bool {
        let Overlay::Layout { opened, .. } = &mut self.overlay else { return false };
        let Some(at) = opened else { return false };
        // Paint the complete panel once even if a busy shell delayed the timer.
        if at.elapsed() >= OPEN || !self.settings.animations {
            *opened = None;
        }
        true
    }
    pub fn choose_layout(&mut self, index: usize) {
        if index != 4 {
            self.overlay = Overlay::None;
        }
        self.hover = Hit::None;
        match index {
            0..=3 => {
                let edge = EDGES[index];
                if edge != self.settings.tab_position {
                    self.set_setting(None, "tabPosition", &format!("\"{edge}\""));
                }
            }
            4 => self.set_setting(None, "alwaysShowTabs", &(!self.settings.always_show_tabs).to_string()),
            5 => {
                self.open_settings_tab();
                if self.settings_ui.edit.is_none() && self.settings_ui.capture.is_none() {
                    self.settings_ui = SettingsUi { page: Page::Appearance, ..Default::default() };
                }
            }
            _ => {}
        }
        self.invalidate();
    }

    pub fn draw_layout_button(&self, t: &Target, ch: &Chrome) {
        let s = self.scale();
        let g = self.groups_button();
        let groups_open = matches!(&self.overlay, Overlay::Sessions(p) if p.groups);
        let tint = if groups_open || !self.marked.is_empty() {
            ch.frame.blend(ch.accent, 0.26)
        } else if self.hover == Hit::Groups {
            ch.hover
        } else {
            ch.frame.blend(ch.fg, 0.075)
        };
        t.rounded(Rect::new(g.x + 2. * s, 5. * s, g.w - 4. * s, g.h - 10. * s), 6. * s, color(tint));
        self.renderer.centered(t, "\u{E8B7}", &self.renderer.icons, Rect::new(g.x, 0., 36. * s, g.h), color(ch.fg));
        if g.w > 40. * s {
            let label = if self.marked.is_empty() { "Groups".to_owned() } else { format!("{} selected", self.marked.len()) };
            self.renderer.text(t, &label, &self.renderer.ui, Rect::new(g.x + 33. * s, 0., 60. * s, g.h), color(ch.fg));
        }
        let r = self.layout_button();
        let open = matches!(self.overlay, Overlay::Layout { .. });
        let bg = Rect::new(r.x + 2. * s, r.y + 5. * s, r.w - 4. * s, r.h - 10. * s);
        t.rounded(
            bg,
            6. * s,
            color(if open {
                ch.frame.blend(ch.accent, 0.26)
            } else if self.hover == Hit::Layout {
                ch.hover
            } else {
                ch.frame.blend(ch.fg, 0.075)
            }),
        );
        let icon = Rect::new(r.x + 10. * s, (r.h - 12. * s) / 2., 16. * s, 12. * s);
        diagram(t, icon, s, self.selected_edge(), ch.fg, ch.fg);
        if r.w > 40. * s {
            self.renderer.text(t, "Layout", &self.renderer.ui, Rect::new(r.x + 32. * s, 0., 46. * s, r.h), color(ch.fg));
            self.renderer.centered(
                t,
                if open { "\u{E70E}" } else { "\u{E70D}" },
                &self.renderer.icons,
                Rect::new(r.x + r.w - 23. * s, 0., 18. * s, r.h),
                color(ch.fg_dim),
            );
        }
    }
    pub fn draw_layout(&self, t: &Target, ch: &Chrome, sel: usize, opened: Option<Instant>) {
        let s = self.scale();
        let p = self.layout_panel();
        let active = self.selected_edge();
        let progress = opened.map_or(1., |at| (at.elapsed().as_secs_f32() / OPEN.as_secs_f32()).min(1.));
        // Reveal the surface without moving hit targets or resizing running shells.
        let reveal = 1. - (1. - progress).powi(3);
        t.push_clip(Rect::new(p.x - 10. * s, p.y - 5. * s, p.w + 20. * s, (110. + 80. * reveal) * s));
        for i in 1..=6 {
            let d = i as f32 * s;
            t.rounded(Rect::new(p.x - d, p.y + 4. * s - d, p.w + 2. * d, p.h + 2. * d), 10. * s + d, color_a(Rgb(0, 0, 0), 0.055));
        }
        t.rounded(p, 10. * s, color(ch.overlay_bg));
        t.stroke_rounded(p, 10. * s, color(ch.border), s);
        self.renderer.text(t, "Tab position", &self.renderer.ui_bold, Rect::new(p.x + 15. * s, p.y, 135. * s, 35. * s), color(ch.fg));
        let key = self.shortcut_for(&wt_config::Action::TabPosition);
        let key_w = self.renderer.text_width(&key, &self.renderer.ui_small);
        if key_w < p.w - 160. * s {
            self.renderer.text(
                t,
                &key,
                &self.renderer.ui_small,
                Rect::new(p.x + p.w - key_w - 15. * s, p.y, key_w + 3. * s, 35. * s),
                color(ch.fg_dim),
            );
        }
        let items = self.layout_items();
        for (i, &r) in items.iter().take(4).enumerate() {
            let chosen = i == active;
            let base = if chosen { ch.overlay_bg.blend(ch.accent, 0.20) } else { ch.overlay_bg.blend(ch.fg, 0.055) };
            let bg = if i == sel { base.blend(ch.fg, 0.08) } else { base };
            t.rounded(r, 7. * s, color(bg));
            if chosen || i == sel {
                t.stroke_rounded(r, 7. * s, color(if chosen { ch.accent } else { ch.fg_dim }), s);
            }
            let icon = Rect::new(r.x + r.w * 0.5 - 16. * s, r.y + 9. * s, 32. * s, 22. * s);
            diagram(t, icon, s, i, ch.fg_dim, if chosen { ch.accent } else { ch.fg });
            if chosen {
                self.renderer.centered(
                    t,
                    "\u{E73E}",
                    &self.renderer.icons,
                    Rect::new(r.x + r.w - 18. * s, r.y + 2. * s, 16. * s, 16. * s),
                    color(ch.fg),
                );
            }
            self.renderer.centered(t, LABELS[i], &self.renderer.ui, Rect::new(r.x, r.y + 32. * s, r.w, 25. * s), color(ch.fg));
        }
        t.fill_rect_a(Rect::new(p.x + 14. * s, p.y + 100. * s, p.w - 28. * s, s), ch.fg, 0.12);
        for (i, label) in [(4, "Always show tabs"), (5, "Appearance settings")] {
            let r = items[i];
            if i == sel {
                t.rounded(r, 5. * s, color(ch.hover));
            }
            self.renderer.text(t, label, &self.renderer.ui, Rect::new(r.x + 8. * s, r.y, r.w - 60. * s, r.h), color(ch.fg));
            if i == 4 {
                let on = self.settings.always_show_tabs;
                let switch = Rect::new(r.x + r.w - 42. * s, r.y + 7. * s, 34. * s, 17. * s);
                t.rounded(switch, 8.5 * s, color(if on { ch.accent } else { ch.border }));
                let knob = Rect::new(switch.x + if on { 20. * s } else { 3. * s }, switch.y + 3. * s, 11. * s, 11. * s);
                t.rounded(knob, 5.5 * s, color(if on { ch.overlay_bg } else { ch.fg }));
            } else {
                self.renderer.centered(
                    t,
                    "\u{E76C}",
                    &self.renderer.icons,
                    Rect::new(r.x + r.w - 29. * s, r.y, 24. * s, r.h),
                    color(ch.fg_dim),
                );
            }
        }
        t.pop_clip();
    }
}

fn diagram(t: &Target, r: Rect, s: f32, edge: usize, outline: Rgb, accent: Rgb) {
    t.stroke_rounded(r, 2. * s, color(outline), s);
    let pad = 2. * s;
    let bar = if edge == 1 || edge == 2 {
        let w = (r.w * 0.2).round();
        Rect::new(if edge == 1 { r.x + pad } else { r.x + r.w - pad - w }, r.y + pad, w, r.h - 2. * pad)
    } else {
        let h = (r.h * 0.2).round();
        Rect::new(r.x + pad, if edge == 0 { r.y + pad } else { r.y + r.h - pad - h }, r.w - 2. * pad, h)
    };
    t.rounded(bar, s, color(accent));
}
