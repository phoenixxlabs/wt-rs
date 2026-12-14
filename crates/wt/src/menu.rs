//! Fluent-style flyout menus (the new-tab dropdown and the tab context menu): icon column, label,
//! right-aligned shortcut hint, separators, soft shadow, hover and keyboard-selection states.

use crate::app::{App, Cmd, Overlay};
use crate::render::*;
use wt_term::Rgb;

#[derive(Clone, Debug)]
pub enum MenuIcon {
    None,
    /// A Segoe Fluent Icons glyph.
    Glyph(&'static str),
    /// A small coloured tile with a short label, used for profiles.
    Tile(Rgb, String),
    /// A profile's own picture (`icon` set to an image file).
    Image(String),
}

#[derive(Clone, Debug)]
pub struct MenuItem {
    pub label: String,
    pub hint: String,
    pub icon: MenuIcon,
    /// None marks a separator.
    pub cmd: Option<Cmd>,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, icon: MenuIcon, cmd: Cmd) -> MenuItem {
        MenuItem { label: label.into(), hint: String::new(), icon, cmd: Some(cmd) }
    }
    pub fn separator() -> MenuItem {
        MenuItem { label: String::new(), hint: String::new(), icon: MenuIcon::None, cmd: None }
    }
    pub fn hint(mut self, h: impl Into<String>) -> MenuItem {
        self.hint = h.into();
        self
    }
    pub fn is_separator(&self) -> bool {
        self.cmd.is_none()
    }
}

/// Move the selection to the next/previous real item (separators are skipped, the list wraps).
pub fn step(items: &[MenuItem], from: usize, dir: i32) -> usize {
    let n = items.len();
    if n == 0 {
        return 0;
    }
    let mut i = from;
    for _ in 0..n {
        i = (i as i32 + dir).rem_euclid(n as i32) as usize;
        if !items[i].is_separator() {
            return i;
        }
    }
    from
}

pub fn first(items: &[MenuItem]) -> usize {
    items.iter().position(|i| !i.is_separator()).unwrap_or(0)
}

pub struct ProfileFlyout {
    pub items: Vec<MenuItem>,
    pub selected: Option<usize>,
    pub first: usize,
    pub leave: Option<std::time::Instant>,
}

impl ProfileFlyout {
    pub fn select(&mut self, index: usize, capacity: usize) {
        self.selected = Some(index);
        self.first = self.first.clamp((index + 1).saturating_sub(capacity), index);
    }
}

pub struct MenuLayout {
    pub panel: Rect,
    pub rows: Vec<Rect>,
}

/// The tile colour and short label that stands in for a profile's icon.
pub fn profile_icon(p: &wt_config::Profile, hue: Rgb) -> MenuIcon {
    let (name, commandline) = (p.name.as_str(), p.commandline.as_str());
    if let Some(icon) = p.icon.as_deref().map(str::trim).filter(|i| !i.is_empty()) {
        let expanded = expand_env(icon);
        let lower = expanded.to_ascii_lowercase();
        let is_image = [".png", ".ico", ".jpg", ".jpeg", ".bmp", ".gif", ".tif", ".tiff"].iter().any(|e| lower.ends_with(e));
        if is_image && std::path::Path::new(&expanded).is_file() {
            return MenuIcon::Image(expanded);
        }
        if !is_image && icon.chars().count() <= 4 {
            // an emoji or a few characters: shown on a tile in the profile's colour
            return MenuIcon::Tile(hue, icon.to_string());
        }
    }
    let n = name.to_lowercase();
    let c = commandline.to_lowercase();
    if n.contains("powershell") || c.contains("pwsh") || c.contains("powershell") {
        MenuIcon::Tile(Rgb(0x25, 0x6B, 0xC4), ">".into())
    } else if n.contains("command prompt") || c.starts_with("cmd") || c.contains("\\cmd.exe") {
        MenuIcon::Tile(Rgb(0x3B, 0x3B, 0x3F), ">_".into())
    } else if n.contains("ubuntu") || n.contains("debian") || c.contains("wsl") {
        MenuIcon::Tile(Rgb(0xE9, 0x54, 0x20), "$".into())
    } else if n.contains("git") {
        MenuIcon::Tile(Rgb(0xF0, 0x50, 0x33), "G".into())
    } else {
        MenuIcon::Tile(hue, name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| ">".into()))
    }
}

fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) => {
                match std::env::var(&after[..j]) {
                    Ok(v) if j > 0 => out.push_str(&v),
                    _ => out.push_str(&rest[i..i + j + 2]),
                }
                rest = &after[j + 1..];
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

impl App {
    /// Draw a menu/sidebar icon into the 20-px square `ic`.
    pub fn draw_menu_icon(&self, t: &Target, ic: Rect, icon: &MenuIcon, fg: Rgb) {
        let s = self.scale();
        match icon {
            MenuIcon::None => {}
            MenuIcon::Glyph(g) => self.renderer.centered(t, g, &self.renderer.icons, ic, color(fg)),
            MenuIcon::Tile(bg, txt) => {
                let tile = Rect::new(ic.x + 1.0 * s, ic.y + 1.0 * s, 18.0 * s, 18.0 * s);
                t.rounded(tile, 4.5 * s, color(*bg));
                t.stroke_rounded(tile, 4.5 * s, color_a(Rgb(255, 255, 255), 0.18), 1.0);
                self.renderer.centered(t, txt, &self.renderer.ui_small, tile, color(Rgb(255, 255, 255)));
            }
            MenuIcon::Image(path) => self.renderer.draw_image(t, path, Rect::new(ic.x + 1.0 * s, ic.y + 1.0 * s, 18.0 * s, 18.0 * s)),
        }
    }

    pub fn open_menu(&mut self, items: Vec<MenuItem>, anchor: Rect) {
        let sel = first(&items);
        self.overlay = Overlay::Menu { profiles: None, tab: None, items, sel, anchor };
        self.invalidate();
    }

    // Keep the whole profile list accessible even at the minimum window height.
    pub fn fit_profile_menu(&mut self) {
        if !matches!(&self.overlay,Overlay::Menu{tab:None,items,..} if items.iter().any(|i|matches!(i.cmd,Some(Cmd::DetectShells)))) {
            return;
        }
        if self.menu_layout().is_none_or(|l| l.panel.h + 12. * self.scale() <= self.height) {
            return;
        }
        let Overlay::Menu { items, .. } = std::mem::replace(&mut self.overlay, Overlay::None) else { return };
        let items = items.into_iter().filter_map(|it| Some((it.label, it.cmd?))).collect();
        self.overlay = Overlay::List {
            title: "Search profiles and actions".into(),
            query: String::new(),
            show_input: true,
            items,
            sel: 0,
            anchor: None,
        };
    }

    /// The shortcut currently bound to an action, formatted for display.
    pub fn shortcut_for(&self, action: &wt_config::Action) -> String {
        let mut chords: Vec<String> = self.bindings.iter().filter(|(_, a)| *a == action).map(|(c, _)| c.display()).collect();
        chords.sort_by_key(|c| (c.len(), c.clone()));
        chords.into_iter().next().unwrap_or_default()
    }

    // The same rectangles drive drawing and input, including the compact two-column layout.
    fn context_layout(&self, items: &[MenuItem], anchor: Rect) -> MenuLayout {
        let s = self.scale();
        let w = (320. * s).min(self.width - 12. * s);
        let x = anchor.x.clamp(6. * s, (self.width - w - 6. * s).max(6. * s));
        let quick = if matches!(items[0].cmd, Some(Cmd::RenameTabAt(_))) { 3 } else { 0 };
        let close = items.iter().position(|it| matches!(it.cmd, Some(Cmd::CloseTabAt(_)))).unwrap_or(items.len());
        let middle = close - quick;
        let compact = self.height < (118. + middle as f32 * 33. + 38.) * s;
        let cols = if compact { 2 } else { 1 };
        let head = if compact { 32. } else { 54. } * s;
        let tiles = if quick == 0 {
            0.
        } else if compact {
            33. * s
        } else {
            60. * s
        };
        let count = middle.div_ceil(cols);
        let row = ((self.height - head - tiles - 32. * s) / (count + 1) as f32).min(33. * s);
        let h = head + tiles + row * (count + 1) as f32 + 18. * s;
        let y = if anchor.y + anchor.h + h + 10. * s <= self.height {
            anchor.y + anchor.h + 4. * s
        } else if anchor.y >= h + 10. * s {
            anchor.y - h - 4. * s
        } else {
            (self.height - h - 6. * s).max(0.)
        };
        let panel = Rect::new(x, y, w, h);
        let cell = |i: usize, n: usize, top: f32, height: f32| {
            let width = (w - 12. * s) / n as f32;
            Rect::new(x + 8. * s + width * (i % n) as f32, top, width - 4. * s, height)
        };
        let mut rows = Vec::new();
        for i in 0..quick {
            rows.push(cell(i, quick, y + head, tiles - 5. * s));
        }
        for i in 0..middle {
            rows.push(cell(i, cols, y + head + tiles + (i / cols) as f32 * row, row));
        }
        for i in 0..items.len() - close {
            rows.push(cell(i, items.len() - close, y + h - row - 8. * s, row));
        }
        MenuLayout { panel, rows }
    }

    fn draw_context(&self, t: &Target, ch: &crate::ui::Chrome, l: &MenuLayout, id: u32, items: &[MenuItem], sel: usize) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else { return };
        let s = self.scale();
        let p = l.panel;
        let hue = self.tab_hue(ch, index);
        let head = l.rows[0].y - p.y;
        let compact = head < 45. * s;
        let text = &self.renderer.ui;
        let small = &self.renderer.ui_small;
        let bold = &self.renderer.ui_bold;
        let danger = if ch.overlay_bg.0 > 150 { Rgb(176, 35, 47) } else { Rgb(255, 145, 144) };
        t.rounded(Rect::new(p.x + 15. * s, p.y + head / 2. - 5. * s, 10. * s, 10. * s), 5. * s, color(hue));
        let title = self.fit_text(&self.tab_title(index), bold, p.w - 55. * s);
        self.renderer.text(
            t,
            &title,
            bold,
            Rect::new(p.x + 35. * s, p.y + if compact { 0. } else { 5. * s }, p.w - 46. * s, if compact { head } else { 24. * s }),
            color(ch.fg),
        );
        if !compact {
            let name = self.tabs[index].group.as_deref().unwrap_or("Ungrouped");
            let sub = format!("Tab {} of {}   /   {}", index + 1, self.tabs.len(), name);
            self.renderer.text(
                t,
                &self.fit_text(&sub, small, p.w - 52. * s),
                small,
                Rect::new(p.x + 35. * s, p.y + 25. * s, p.w - 42. * s, 20. * s),
                color(ch.fg_dim),
            );
        }
        for (i, it) in items.iter().enumerate() {
            let r = l.rows[i];
            let tile = matches!(it.cmd, Some(Cmd::RenameTabAt(_) | Cmd::TabColorMenu(_) | Cmd::DuplicateTabAt(_)));
            let close = matches!(it.cmd, Some(Cmd::CloseTabAt(_) | Cmd::CloseOthersExcept(_) | Cmd::CloseSelected(_)));
            let fg = if close { danger } else { ch.fg };
            if matches!(it.cmd, Some(Cmd::CloseTabAt(_))) {
                t.fill_rect_a(Rect::new(p.x + 14. * s, r.y - 5. * s, p.w - 28. * s, s), ch.fg, 0.13);
            }
            if i == sel || tile {
                let tint = if close { danger } else { ch.accent };
                let bg = if i == sel { ch.overlay_bg.blend(tint, 0.22) } else { ch.overlay_bg.blend(ch.fg, 0.07) };
                t.rounded(Rect::new(r.x, r.y + s, r.w, r.h - 2. * s), 6. * s, color(bg));
                if i == sel {
                    t.stroke_rounded(Rect::new(r.x, r.y + s, r.w, r.h - 2. * s), 6. * s, color_a(tint, 0.55), s);
                }
            }
            if tile && !compact {
                self.draw_menu_icon(t, Rect::new(r.x + r.w / 2. - 10. * s, r.y + 7. * s, 20. * s, 20. * s), &it.icon, hue);
                self.renderer.centered(t, &it.label, text, Rect::new(r.x, r.y + 26. * s, r.w, 25. * s), color(fg));
                continue;
            }
            let icon = Rect::new(r.x + 7. * s, r.y + r.h / 2. - 10. * s, 20. * s, 20. * s);
            self.draw_menu_icon(t, icon, &it.icon, if close { danger } else { ch.fg_dim });
            let hint = if compact { "" } else { &it.hint };
            let hw = self.renderer.text_width(hint, small);
            let font = if compact { small } else { text };
            let label = self.fit_text(&it.label, font, (r.w - 39. * s - hw).max(1.));
            self.renderer.text(t, &label, font, Rect::new(r.x + 32. * s, r.y, r.w - 32. * s, r.h), color(fg));
            if !hint.is_empty() {
                self.renderer.text(t, hint, small, Rect::new(r.x + r.w - hw - 10. * s, r.y, hw + 4. * s, r.h), color(ch.fg_dim));
            }
        }
    }

    pub fn menu_layout(&self) -> Option<MenuLayout> {
        let Overlay::Menu { tab, items, anchor, .. } = &self.overlay else { return None };
        if tab.is_some() {
            return Some(self.context_layout(items, *anchor));
        }
        let s = self.scale();
        let ui = &self.renderer.ui;
        let (row_h, sep_h, pad, side) = ((34.0 * s).round(), (9.0 * s).round(), 4.0 * s, 4.0 * s);
        let icon_col = 40.0 * s;
        let mut label_w = 0.0f32;
        let mut hint_w = 0.0f32;
        for it in items {
            label_w = label_w.max(self.renderer.text_width(&it.label, ui));
            hint_w = hint_w.max(self.renderer.text_width(&it.hint, &self.renderer.ui_small));
        }
        let gap = if hint_w > 0.0 { 36.0 * s } else { 0.0 };
        let w = (side * 2.0 + icon_col + label_w + gap + hint_w + 16.0 * s).max(220.0 * s).min((self.width - 12. * s).max(1.));
        let has_profiles = items.iter().any(|i| matches!(i.cmd, Some(Cmd::ProfilesMenu)));
        // Leave the other actions exposed when the window is narrow.
        let w = if has_profiles && self.width >= 340. * s { w.min((self.width - 12. * s) * 0.55) } else { w };
        let row_h = if has_profiles {
            let rows = items.iter().filter(|i| !i.is_separator()).count();
            let fixed = 2. * pad + 12. * s + (items.len() - rows) as f32 * sep_h;
            row_h.min(((self.height - fixed) / rows as f32).max(1.))
        } else {
            row_h
        };
        let h = pad * 2.0 + items.iter().map(|i| if i.is_separator() { sep_h } else { row_h }).sum::<f32>();
        let mut x = anchor.x.min(self.width - w - 6.0 * s).max(6.0 * s);
        // Reserve the nearer edge for the parent so opening a submenu
        // never moves the hovered row out from under the pointer.
        if has_profiles {
            let reserve = (self.width - w - 12. * s).min(265. * s);
            if reserve >= 145. * s {
                if x + w / 2. <= self.width / 2. {
                    x = x.min(self.width - w - reserve - 6. * s);
                } else {
                    x = x.max(reserve + 6. * s);
                }
            }
        }
        let below = anchor.y + anchor.h + 4. * s;
        let y = if below + h + 6. * s <= self.height {
            below
        } else if anchor.y >= h + 10. * s {
            anchor.y - h - 4. * s
        } else {
            (self.height - h - 6. * s).max(0.)
        };
        let panel = Rect::new(x, y, w, h);
        let mut rows = Vec::with_capacity(items.len());
        let mut cy = y + pad;
        for it in items {
            let hh = if it.is_separator() { sep_h } else { row_h };
            rows.push(Rect::new(x + side, cy, w - side * 2.0, hh));
            cy += hh;
        }
        Some(MenuLayout { panel, rows })
    }

    pub fn menu_item_at(&self, x: f32, y: f32) -> Option<usize> {
        let Overlay::Menu { items, .. } = &self.overlay else { return None };
        let l = self.menu_layout()?;
        l.rows.iter().enumerate().find(|(i, r)| !items[*i].is_separator() && r.contains(x, y)).map(|(i, _)| i)
    }

    pub fn draw_menu(&self, t: &Target, ch: &crate::ui::Chrome) {
        let Overlay::Menu { tab, items, sel, .. } = &self.overlay else { return };
        let Some(l) = self.menu_layout() else { return };
        self.draw_menu_panel(t, ch, l.panel);
        if let Some(id) = tab {
            return self.draw_context(t, ch, &l, *id, items, *sel);
        }
        self.draw_menu_rows(t, ch, &l, items, Some(*sel));
        if let (Overlay::Menu { profiles: Some(p), .. }, Some((sub, first))) = (&self.overlay, self.profile_layout()) {
            self.draw_menu_panel(t, ch, sub.panel);
            self.draw_menu_rows(t, ch, &sub, &p.items[first..first + sub.rows.len()], p.selected.and_then(|i| i.checked_sub(first)));
            if sub.rows.len() < p.items.len() {
                let track = sub.panel.h - 8. * self.scale();
                let unit = track / p.items.len() as f32;
                t.fill_rect_a(
                    Rect::new(
                        sub.panel.x + sub.panel.w - 4. * self.scale(),
                        sub.panel.y + 4. * self.scale() + first as f32 * unit,
                        2. * self.scale(),
                        unit * sub.rows.len() as f32,
                    ),
                    ch.fg,
                    0.55,
                );
            }
        }
    }

    fn draw_menu_panel(&self, t: &Target, ch: &crate::ui::Chrome, r: Rect) {
        let s = self.scale();
        // soft shadow, hairline border, then the surface
        t.glow(Rect::new(r.x, r.y + 3.0 * s, r.w, r.h), 8.0 * s, Rgb(0, 0, 0), 0.30, 9);
        t.rounded(Rect::new(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0), 9.0 * s, color(ch.border));
        t.rounded(r, 8.0 * s, color(ch.overlay_bg));
    }

    fn draw_menu_rows(&self, t: &Target, ch: &crate::ui::Chrome, l: &MenuLayout, items: &[MenuItem], sel: Option<usize>) {
        let s = self.scale();
        let ui = &self.renderer.ui;
        for (i, it) in items.iter().enumerate() {
            let rr = l.rows[i];
            if it.is_separator() {
                t.fill_rect_a(Rect::new(rr.x + 4.0 * s, rr.y + (rr.h / 2.0).floor(), rr.w - 8.0 * s, 1.0), ch.fg, 0.14);
                continue;
            }
            let selected = Some(i) == sel;
            if selected {
                t.rounded(Rect::new(rr.x, rr.y + 1.0 * s, rr.w, rr.h - 2.0 * s), 5.0 * s, color_a(ch.fg, 0.09));
                // the Fluent selection indicator
                t.rounded(Rect::new(rr.x + 1.0 * s, rr.y + (rr.h - 16.0 * s) / 2.0, 3.0 * s, 16.0 * s), 1.5 * s, color(ch.accent));
            }
            // icon column
            let ic = Rect::new(rr.x + 12.0 * s, rr.y + (rr.h - 20.0 * s) / 2.0, 20.0 * s, 20.0 * s);
            self.draw_menu_icon(t, ic, &it.icon, ch.fg);
            let hint_w = if it.hint.is_empty() || (rr.w < 230. * s && it.hint.chars().count() > 1) {
                0.0
            } else {
                self.renderer.text_width(&it.hint, &self.renderer.ui_small)
            };
            let lx = rr.x + 44.0 * s;
            let max_w = (rr.w - 44.0 * s - hint_w - 22.0 * s).max(10.0);
            self.renderer.text(t, &self.fit_text(&it.label, ui, max_w), ui, Rect::new(lx, rr.y, max_w + 4.0, rr.h), color(ch.fg));
            if hint_w > 0.0 {
                self.renderer.text(
                    t,
                    &it.hint,
                    &self.renderer.ui_small,
                    Rect::new(rr.x + rr.w - hint_w - 12.0 * s, rr.y, hint_w + 4.0, rr.h),
                    color(ch.fg_dim),
                );
            }
        }
    }
}

impl App {
    pub(crate) fn show_profile_flyout(&mut self, keyboard: bool) {
        let Overlay::Menu { items, sel, profiles, .. } = &mut self.overlay else { return };
        let Some(index) = items.iter().position(|it| matches!(it.cmd, Some(Cmd::ProfilesMenu))) else { return };
        *sel = index;
        if let Some(p) = profiles {
            p.leave = None;
            if keyboard && p.selected.is_none() {
                p.selected = Some(p.first);
                self.invalidate();
            }
            return;
        }
        let items = self.profile_menu_items();
        if items.is_empty() {
            self.toast("No visible profiles");
            return;
        }
        if let Overlay::Menu { profiles, .. } = &mut self.overlay {
            *profiles = Some(ProfileFlyout { items, selected: keyboard.then_some(0), first: 0, leave: None });
        }
        self.invalidate();
    }

    pub(crate) fn profile_capacity(&self) -> usize {
        (((self.height - 20. * self.scale()) / (34. * self.scale()).round()).floor() as usize).max(1)
    }

    pub(crate) fn profile_layout(&self) -> Option<(MenuLayout, usize)> {
        let Overlay::Menu { profiles: Some(p), sel, .. } = &self.overlay else { return None };
        let parent = self.menu_layout()?;
        let row = parent.rows[*sel];
        let s = self.scale();
        let pad = 4. * s;
        let margin = 6. * s;
        let rh = (34. * s).round();
        let left = parent.panel.x - margin;
        let right = self.width - margin - parent.panel.x - parent.panel.w;
        let inline = left.max(right) >= 145. * s;
        let mut count = self.profile_capacity().min(p.items.len());
        let (x, y, w) = if inline {
            let w = left.max(right).min(265. * s);
            let x = if right >= left { parent.panel.x + parent.panel.w } else { parent.panel.x - w };
            let y = (row.y - pad).min(self.height - margin - 2. * pad - count as f32 * rh).max(margin);
            (x, y, w)
        } else {
            // Short, narrow windows can stack the list beneath the trigger.
            let below = self.height - margin - row.y - row.h;
            let above = row.y - margin;
            count = count.min((((below.max(above) - 2. * pad) / rh) as usize).max(1));
            let h = 2. * pad + count as f32 * rh;
            let y = if below >= above { row.y + row.h } else { row.y - h };
            (parent.panel.x, y.max(margin), parent.panel.w)
        };
        let first = p.first.min(p.items.len() - count);
        let panel = Rect::new(x, y, w, count as f32 * rh + 2. * pad);
        let rows = (0..count).map(|i| Rect::new(x + pad, y + pad + i as f32 * rh, w - 2. * pad, rh)).collect();
        Some((MenuLayout { panel, rows }, first))
    }

    pub(crate) fn close_profiles(&mut self) {
        if let Overlay::Menu { profiles, .. } = &mut self.overlay {
            if profiles.take().is_some() {
                self.invalidate();
            }
        }
    }

    pub(crate) fn hover_profiles(&mut self, x: f32, y: f32) -> bool {
        let mut crossing = false;
        if let Some((sub, first)) = self.profile_layout() {
            if sub.panel.contains(x, y) {
                let index = sub.rows.iter().position(|r| r.contains(x, y)).map(|i| i + first);
                if let Overlay::Menu { profiles: Some(p), .. } = &mut self.overlay {
                    p.leave = None;
                    if p.selected != index {
                        p.selected = index;
                        self.invalidate();
                    }
                }
                return true;
            }
            // Keep only the seam forgiving. Moving over another label must
            // switch rows in this mouse event, even when WM_TIMER is starved.
            let gap = 10. * self.scale();
            crossing = y >= sub.panel.y
                && y < sub.panel.y + sub.panel.h
                && ((x - sub.panel.x).abs() < gap || (x - sub.panel.x - sub.panel.w).abs() < gap);
        }
        if !matches!(&self.overlay,Overlay::Menu{items,..} if items.iter().any(|it|matches!(it.cmd,Some(Cmd::ProfilesMenu)))) {
            return false;
        }
        let row = self.menu_item_at(x, y);
        let Overlay::Menu { items, profiles, .. } = &mut self.overlay else { return false };
        if row.is_some_and(|i| matches!(items[i].cmd, Some(Cmd::ProfilesMenu))) {
            self.show_profile_flyout(false);
            return true;
        }
        if let Some(p) = profiles {
            if crossing {
                p.leave.get_or_insert_with(std::time::Instant::now);
                return true;
            }
            self.close_profiles();
        }
        false
    }

    pub(crate) fn tick_profiles(&mut self) {
        if matches!(&self.overlay,Overlay::Menu{profiles:Some(p),..} if p.leave.is_some_and(|t|t.elapsed().as_millis()>=140)) {
            let (x, y) = self.mouse_pos;
            let row = self.menu_item_at(x, y);
            if let Overlay::Menu { profiles, sel, .. } = &mut self.overlay {
                *profiles = None;
                if let Some(i) = row {
                    *sel = i;
                }
            }
            self.invalidate();
        }
    }
}
