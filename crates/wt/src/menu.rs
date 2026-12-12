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
        self.overlay = Overlay::Menu { items, sel, anchor };
        self.invalidate();
    }

    /// The shortcut currently bound to an action, formatted for display.
    pub fn shortcut_for(&self, action: &wt_config::Action) -> String {
        let mut chords: Vec<String> = self.bindings.iter().filter(|(_, a)| *a == action).map(|(c, _)| c.display()).collect();
        chords.sort_by_key(|c| (c.len(), c.clone()));
        chords.into_iter().next().unwrap_or_default()
    }

    pub fn menu_layout(&self) -> Option<MenuLayout> {
        let Overlay::Menu { items, anchor, .. } = &self.overlay else { return None };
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
        let w = (side * 2.0 + icon_col + label_w + gap + hint_w + 16.0 * s).clamp(220.0 * s, (self.width - 12.0 * s).max(100.0));
        let h = pad * 2.0 + items.iter().map(|i| if i.is_separator() { sep_h } else { row_h }).sum::<f32>();
        let x = anchor.x.min(self.width - w - 6.0 * s).max(6.0 * s);
        let y = (anchor.y + anchor.h + 4.0 * s).min((self.height - h - 6.0 * s).max(0.0));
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
        let Overlay::Menu { items, sel, .. } = &self.overlay else { return };
        let Some(l) = self.menu_layout() else { return };
        let s = self.scale();
        let r = l.panel;
        // soft shadow, hairline border, then the surface
        t.glow(Rect::new(r.x, r.y + 3.0 * s, r.w, r.h), 8.0 * s, Rgb(0, 0, 0), 0.30, 9);
        t.rounded(Rect::new(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0), 9.0 * s, color(ch.border));
        t.rounded(r, 8.0 * s, color(ch.overlay_bg));
        let ui = &self.renderer.ui;
        for (i, it) in items.iter().enumerate() {
            let rr = l.rows[i];
            if it.is_separator() {
                t.fill_rect_a(Rect::new(rr.x + 4.0 * s, rr.y + (rr.h / 2.0).floor(), rr.w - 8.0 * s, 1.0), ch.fg, 0.14);
                continue;
            }
            let selected = i == *sel;
            if selected {
                t.rounded(Rect::new(rr.x, rr.y + 1.0 * s, rr.w, rr.h - 2.0 * s), 5.0 * s, color_a(ch.fg, 0.09));
                // the Fluent selection indicator
                t.rounded(Rect::new(rr.x + 1.0 * s, rr.y + (rr.h - 16.0 * s) / 2.0, 3.0 * s, 16.0 * s), 1.5 * s, color(ch.accent));
            }
            // icon column
            let ic = Rect::new(rr.x + 12.0 * s, rr.y + (rr.h - 20.0 * s) / 2.0, 20.0 * s, 20.0 * s);
            self.draw_menu_icon(t, ic, &it.icon, ch.fg);
            let hint_w = if it.hint.is_empty() { 0.0 } else { self.renderer.text_width(&it.hint, &self.renderer.ui_small) };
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
