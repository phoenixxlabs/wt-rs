//! Session library. Drawing, keyboard paging and pointer hit tests share one layout.
use crate::{
    app::{App, Cmd, GroupAction, NameTarget, Overlay},
    render::{color, color_a, Rect, Target},
    ui::Chrome,
};
use wt_term::Rgb;

pub struct Row {
    pub label: String,
    pub detail: String,
    pub badge: &'static str,
    icon: &'static str,
    pub cmd: Cmd,
}
pub struct Panel {
    pub pending_visit: Option<(u32, std::time::Instant)>,
    pub groups: bool,
    recent: bool,
    title: &'static str,
    context: String,
    pub rows: Vec<Row>,
    pub actions: usize,
    pub query: String,
    pub sel: usize,
    first: usize,
}
pub struct Layout {
    pub panel: Rect,
    pub close: Rect,
    pub rows: Vec<(usize, Rect)>,
    pub page: usize,
    pub fixed: usize,
    pub first: usize,
    total: usize,
    list: Rect,
    compact: bool,
}
impl Layout {
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.rows.iter().find(|(_, r)| r.contains(x, y)).map(|&(i, _)| i)
    }
}
impl Panel {
    pub fn groups(context: String) -> Self {
        Self {
            pending_visit: None,
            groups: true,
            recent: false,
            title: "Session groups",
            context,
            rows: vec![],
            actions: 0,
            query: String::new(),
            sel: 0,
            first: 0,
        }
    }
    pub fn recent(deleting: bool) -> Self {
        let context = if deleting {
            "Choose an entry to permanently remove from this device"
        } else {
            "Restore a layout in this window. Closed connections stay disconnected."
        };
        Self {
            groups: false,
            recent: true,
            title: if deleting { "Remove from Recently Closed" } else { "Recently Closed" },
            ..Self::groups(context.into())
        }
    }

    pub fn saved(deleting: bool, auto: bool) -> Self {
        let context = if deleting {
            "Choose a session to review before deleting"
        } else if auto {
            "Automatic recovery is on for this window"
        } else {
            "Automatic recovery is off for this window"
        };
        Self { groups: false, title: if deleting { "Delete a session" } else { "Saved sessions" }, ..Self::groups(context.into()) }
    }
    pub fn action(&mut self, icon: &'static str, label: impl Into<String>, cmd: Cmd) {
        self.entry(icon, label.into(), String::new(), "", cmd);
        self.actions += 1;
    }
    pub fn tab(&mut self, title: String, group: Option<&str>, badge: &'static str, cmd: Cmd) {
        self.entry("\u{E8A1}", title, group.unwrap_or("Ungrouped").into(), badge, cmd);
    }
    pub fn entry(&mut self, icon: &'static str, label: String, detail: String, badge: &'static str, cmd: Cmd) {
        self.rows.push(Row { icon, label, detail, badge, cmd });
    }
    pub fn open(self) -> Overlay {
        Overlay::Sessions(Box::new(self))
    }
    pub fn reset(&mut self) {
        self.sel = 0;
        self.first = 0;
    }
    pub fn visible(&self, a: &App) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_,r)|a.folded.is_empty() || !q.is_empty() || !matches!(r.cmd,Cmd::Group(id,GroupAction::Visit) if a.tabs.iter().position(|t|t.id==id).is_some_and(|i|a.folded_at(i))))
            .filter(|(_, r)| q.is_empty() || [r.label.as_str(), &r.detail, r.badge].iter().any(|s| s.to_lowercase().contains(&q)))
            .map(|(i, _)| i)
            .collect()
    }
    pub fn layout(&self, a: &App) -> Layout {
        let s = a.scale();
        let w = (724. * s).min((a.width - 16. * s).max(0.));
        // Keep the window stationary while filtering, even for zero matches.
        let desired = if w >= 600. * s {
            (self.actions as f32 * 39.).max((self.rows.len() - self.actions) as f32 * 50.)
        } else {
            self.rows.len() as f32 * 50.
        };
        let h = ((168. + desired).clamp(308., 468.) * s).min((a.height - 16. * s).max(0.));
        let x = (a.width - w) * 0.5;
        let y = (a.height - h) * 0.5;
        let panel = Rect::new(x, y, w, h);
        let compact = h < 230. * s;
        let close = Rect::new(x + w - 46. * s, y + if compact { 6. } else { 18. } * s, 32. * s, 32. * s);
        let top = y + if compact { 50. } else { 148. } * s;
        let avail = (y + h - top - 12. * s).max(0.);
        let fixed =
            if !compact && w >= 600. * s && self.query.is_empty() && avail >= self.actions as f32 * 39. * s { self.actions } else { 0 };
        let split = if fixed > 0 { 224. * s } else { 0. };
        let list = Rect::new(x + 16. * s + split, top, (w - 32. * s - split).max(0.), avail);
        let row_h = (if compact { 40. } else { 50. } * s).min(avail).max(1.);
        let page = ((avail / row_h) as usize).max(1);
        let ids = self.visible(a);
        let total = ids.len() - fixed;
        let mut first = self.first.min(total.saturating_sub(page));
        if let Some(pos) = self.sel.checked_sub(fixed) {
            first = first.clamp((pos + 1).saturating_sub(page), pos);
        }
        let mut rows = Vec::new();
        for i in 0..fixed {
            rows.push((i, Rect::new(x + 16. * s, top + i as f32 * 39. * s, 202. * s, 36. * s)));
        }
        for (n, &i) in ids.iter().skip(fixed + first).take(page).enumerate() {
            rows.push((i, Rect::new(list.x, top + n as f32 * row_h, list.w, (row_h - 3. * s).max(0.))));
        }
        Layout { panel, close, rows, page, fixed, first, total, list, compact }
    }
    // Selection is a filtered index. Pointer hits always identify the original row.
    pub fn reveal(&mut self, l: &Layout) {
        self.first = if self.sel < l.fixed {
            l.first
        } else {
            let pos = self.sel - l.fixed;
            l.first.clamp((pos + 1).saturating_sub(l.page), pos)
        };
    }
    pub fn scroll(&mut self, l: &Layout, steps: i32) {
        self.first = l.first.saturating_add_signed(-steps as isize).min(l.total.saturating_sub(l.page));
        if self.first != l.first {
            self.sel = l.fixed + self.first;
        }
    }
    pub fn draw(&self, a: &App, t: &Target, ch: &Chrome) {
        let l = self.layout(a);
        let s = a.scale();
        let f = &a.renderer;
        let r = l.panel;
        let rect = |x: f32, y: f32, w: f32, h: f32| Rect::new(r.x + x * s, r.y + y * s, w.max(0.) * s, h * s);
        let width = r.w / s;
        t.fill_rect_a(Rect::new(0., 0., a.width, a.height), Rgb(0, 0, 0), 0.46);
        t.glow(r, 15. * s, Rgb(0, 0, 0), 0.4, 12);
        t.rounded(r, 15. * s, color(ch.overlay_bg));
        t.stroke_rounded(r, 15. * s, color(ch.border), s);
        if !l.compact {
            let tile = rect(20., 16., 40., 40.);
            t.rounded(tile, 11. * s, color_a(ch.accent, 0.16));
            f.centered(t, if self.groups { "\u{E8B7}" } else { "\u{E81C}" }, &f.icons, tile, color(ch.accent));
            let title = rect(72., 12., width - 122., 26.);
            f.text(t, &a.fit_text(self.title, &f.ui_head, title.w), &f.ui_head, title, color(ch.fg));
            f.text(t, &a.fit_text(&self.context, &f.ui_small, title.w), &f.ui_small, rect(72., 37., width - 122., 19.), color(ch.fg_dim));
        }
        f.centered(t, "\u{E711}", &f.icons, l.close, color(ch.fg_dim));
        let search = if l.compact { rect(12., 6., width - 64., 32.) } else { rect(18., 70., width - 36., 36.) };
        t.rounded(search, 8. * s, color(ch.base));
        t.stroke_rounded(search, 8. * s, color_a(ch.accent, 0.5), s);
        f.centered(t, "\u{E721}", &f.icons, Rect::new(search.x, search.y, 38. * s, search.h), color(ch.accent));
        let input = Rect::new(search.x + 38. * s, search.y, (search.w - 48. * s).max(0.), search.h);
        let placeholder = if self.groups { "Search groups, tabs or actions" } else { "Search sessions or actions" };
        let (query, ink) = if self.query.is_empty() { (placeholder, ch.fg_dim) } else { (self.query.as_str(), ch.fg) };
        f.text(t, &a.fit_text(query, &f.ui, input.w), &f.ui, input, color(ink));
        if !l.compact {
            if l.fixed > 0 {
                f.text(t, "Actions", &f.ui_bold, rect(26., 112., 180., 34.), color(ch.fg_dim));
                t.fill_rect_a(rect(228., 124., 1., r.h / s - 148.), ch.fg, 0.1);
            }
            let section = if !self.query.is_empty() {
                "Results"
            } else if l.fixed == 0 {
                "All items"
            } else if self.groups {
                "Open tabs & groups"
            } else {
                if self.recent {
                    "Recently closed"
                } else {
                    "Named sessions"
                }
            };
            f.text(
                t,
                &format!("{section}   {}", l.total),
                &f.ui_bold,
                Rect::new(l.list.x + 8. * s, r.y + 112. * s, l.list.w - 8. * s, 34. * s),
                color(ch.fg_dim),
            );
        }
        if l.total == 0 {
            let empty = if !self.query.is_empty() {
                "No matches"
            } else if self.groups {
                "No open terminal tabs"
            } else {
                if self.recent {
                    "No recently closed tabs or windows"
                } else {
                    "Save your first session to see it here"
                }
            };
            f.centered(t, empty, &f.ui, l.list, color(ch.fg_dim));
        }
        let selected = self.visible(a).get(self.sel).copied();
        for &(i, b) in &l.rows {
            let row = &self.rows[i];
            let action = i < self.actions;
            let member = matches!(row.cmd,Cmd::Group(id,GroupAction::Visit) if a.tabs.iter().any(|t|t.id==id && t.group.is_some()))
                && self.query.is_empty();
            let b = if member {
                t.fill_rect_a(Rect::new(b.x + 13. * s, b.y - s, 1.5 * s, b.h + 3. * s), ch.accent, 0.48);
                Rect::new(b.x + 26. * s, b.y, (b.w - 26. * s).max(0.), b.h)
            } else {
                b
            };
            let tint = match &row.cmd {
                Cmd::Group(id, GroupAction::Visit) => a.tabs.iter().position(|t| t.id == *id).map_or(ch.accent, |n| a.tab_hue(ch, n)),
                _ if row.badge == "Delete" || row.icon == "\u{E74D}" => Rgb(230, 100, 104),
                _ => ch.accent,
            };
            if selected == Some(i) {
                t.rounded(b, 8. * s, color_a(tint, 0.16));
                t.stroke_rounded(b, 8. * s, color_a(tint, 0.48), s);
            } else if !action {
                t.rounded(b, 8. * s, color_a(ch.fg, 0.045));
            }
            let tile = Rect::new(b.x + 9. * s, b.y + b.h / 2. - 14. * s, 28. * s, 28. * s);
            if !action {
                t.rounded(tile, 7. * s, color_a(tint, 0.13));
            }
            let header = matches!(row.cmd, Cmd::Group(_, GroupAction::Menu)) && row.badge == "Manage";
            let icon = if header {
                if a.folded.contains(&row.label) {
                    "\u{E76C}"
                } else {
                    "\u{E70D}"
                }
            } else {
                row.icon
            };
            f.centered(t, icon, &f.icons, tile, color(tint));
            let badge = !action && b.w > 255. * s;
            if badge {
                let pill = Rect::new(b.x + b.w - 78. * s, b.y + b.h / 2. - 11. * s, 66. * s, 22. * s);
                t.rounded(pill, 11. * s, color_a(tint, 0.12));
                f.centered(t, row.badge, &f.ui_small, pill, color(tint));
            }
            let w = (b.w - if badge { 128. } else { 54. } * s).max(0.);
            let detail = !action && !member && b.h >= 36. * s;
            let title = Rect::new(b.x + 44. * s, b.y, w, if detail { b.h - 15. * s } else { b.h });
            if let Overlay::InlineEdit(e) = &a.overlay {
                if (header && matches!(&e.target,NameTarget::Group(name) if *name==row.label))
                    || (matches!(e.target, NameTarget::Tab) && matches!(row.cmd,Cmd::Group(id,GroupAction::Visit) if id==e.id))
                {
                    a.draw_inline_edit(t, ch, e, a.group_text_rect(b, true));
                    continue;
                }
            }
            let fmt = if action && selected != Some(i) { &f.ui } else { &f.ui_bold };
            f.text(t, &a.fit_text(&row.label, fmt, w), fmt, title, color(ch.fg));
            if detail {
                f.text(
                    t,
                    &a.fit_text(&row.detail, &f.ui_small, w),
                    &f.ui_small,
                    Rect::new(title.x, b.y + 16. * s, w, title.h),
                    color(ch.fg_dim),
                );
            }
        }
        if l.total > l.page {
            let h = l.list.h * l.page as f32 / l.total as f32;
            let y = l.list.y + (l.list.h - h) * l.first as f32 / (l.total - l.page) as f32;
            t.rounded(Rect::new(r.x + r.w - 10. * s, y, 3. * s, h), 1.5 * s, color_a(ch.fg, 0.32));
        }
    }
}
