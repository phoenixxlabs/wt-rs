//! Tab selection is window-local. Membership lives only on the tabs so an
//! empty group cannot survive a close, a move, or a session restore.
use crate::app::*;
use crate::render::{color, Rect, Target};
use crate::ui::Chrome;

pub(crate) struct InlineEdit {
    pub id: u32,
    pub target: NameTarget,
    pub text: String,
    pub cursor: usize,
    pub selected: bool,
    pub panel: Option<Box<crate::sessions_ui::Panel>>,
}
impl InlineEdit {
    pub fn insert(&mut self, text: &str) {
        if self.selected {
            self.text.clear();
            self.cursor = 0;
            self.selected = false;
        }
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }
    pub fn prev(&self) -> usize {
        self.text[..self.cursor].char_indices().next_back().map_or(0, |(n, _)| n)
    }
    pub fn next(&self) -> usize {
        self.cursor + self.text[self.cursor..].chars().next().map_or(0, char::len_utf8)
    }
}

impl App {
    pub(crate) fn folded_at(&self, i: usize) -> bool {
        !self.folded.is_empty() && self.tabs[i].group.as_ref().is_some_and(|name| self.folded.contains(name))
    }
    pub(crate) fn start_group_edit(&mut self, id: u32, old: String) {
        self.start_inline_edit(id, NameTarget::Group(old.clone()), old);
    }
    pub(crate) fn start_inline_edit(&mut self, id: u32, target: NameTarget, text: String) {
        self.pending_fold = None;
        let panel = match std::mem::replace(&mut self.overlay, Overlay::None) {
            Overlay::Sessions(p) => Some(p),
            _ => None,
        };
        self.overlay = Overlay::InlineEdit(InlineEdit { id, cursor: text.len(), text, target, selected: true, panel });
        self.invalidate();
    }
    pub(crate) fn finish_inline_edit(&mut self, e: &mut InlineEdit, save: bool) {
        if save && (matches!(e.target, NameTarget::Tab) || !e.text.trim().is_empty()) {
            self.commit_name(e.id, &e.target, &e.text);
        }
        if let Some(mut p) = e.panel.take() {
            if matches!(e.target, NameTarget::Tab) {
                if let Some(i) = self.tabs.iter().position(|t| t.id == e.id) {
                    if let Some(row) = p.rows.iter_mut().find(|row| matches!(row.cmd,Cmd::Group(id,GroupAction::Visit) if id==e.id)) {
                        row.label = self.tab_title(i);
                    }
                }
                p.reset();
                self.overlay = Overlay::Sessions(p);
            } else if save {
                self.run_cmd(Cmd::Group(e.id, GroupAction::Menu));
            } else {
                self.overlay = Overlay::Sessions(p);
            }
        }
        self.invalidate();
    }
    // Wait for Windows' double-click interval before changing geometry under the pointer.
    pub(crate) fn queue_fold(&mut self, id: u32) {
        let ms = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
        self.pending_fold = Some((id, std::time::Instant::now() + std::time::Duration::from_millis(ms.into())));
    }
    pub(crate) fn tick_fold(&mut self, now: std::time::Instant) {
        if let Overlay::Sessions(p) = &self.overlay {
            if let Some((id, deadline)) = p.pending_visit {
                if now >= deadline {
                    self.overlay = Overlay::None;
                    self.run_cmd(Cmd::Group(id, GroupAction::Visit));
                }
            }
        }
        if self.pending_fold.is_some_and(|(_, deadline)| now >= deadline) {
            self.flush_fold();
        }
    }
    pub(crate) fn flush_fold(&mut self) {
        let Some((id, _)) = self.pending_fold.take() else { return };
        let Some(name) = self.tabs.iter().find(|t| t.id == id).and_then(|t| t.group.as_ref()) else { return };
        if !self.folded.remove(name) {
            self.folded.insert(name.clone());
            self.marked.retain(|id| !self.tabs.iter().any(|t| t.id == *id && t.group.as_ref() == Some(name)));
        }
        self.hover = Hit::None;
        self.dismiss_tab_hint();
        self.invalidate();
    }

    pub(crate) fn selected_ids(&self, id: u32) -> Vec<u32> {
        if self.marked.contains(&id) {
            self.marked.iter().copied().collect()
        } else {
            vec![id]
        }
    }

    pub(crate) fn create_group(&mut self, ids: &[u32]) {
        // Group names are also membership keys, including after session restore.
        let mut name = "New Group".to_owned();
        let mut n = 2;
        while self.tabs.iter().filter_map(|t| t.group.as_ref()).any(|g| g.eq_ignore_ascii_case(&name)) {
            name = format!("New Group {n}");
            n += 1;
        }
        self.assign_group(ids, Some(name));
        self.update_window_title();
    }

    pub(crate) fn open_group_menu(&mut self, id: u32, x: f32, y: f32) {
        use crate::menu::{MenuIcon::Glyph, MenuItem};
        let action = |a| Cmd::Group(id, a);
        let items = vec![
            MenuItem::new("Rename group", Glyph("\u{E8AC}"), action(GroupAction::Rename)).hint("Double-click"),
            MenuItem::new("Add open tabs", Glyph("\u{E8A1}"), action(GroupAction::AddTabs)),
            MenuItem::new("New tab in group", Glyph("\u{E710}"), action(GroupAction::NewTab)),
            MenuItem::new("Move group", Glyph("\u{E8F1}"), Cmd::ChoosePosition(id, true)).hint("Shift + drag"),
            MenuItem::new("Ungroup all tabs", Glyph("\u{E738}"), action(GroupAction::Ungroup)),
        ];
        self.dismiss_tab_hint();
        self.overlay = Overlay::Menu { profiles: None, tab: Some(id), items, sel: 0, anchor: Rect::new(x, y, 0., 0.) };
        self.invalidate();
    }

    pub(crate) fn assign_group(&mut self, ids: &[u32], name: Option<String>) {
        let ids: std::collections::BTreeSet<_> = ids.iter().copied().collect();
        // Keep the destination where it is when earlier tabs join it.
        // Only incoming members move, in their original strip order.
        if let Some(group) = &name {
            if let Some(at) = self.tabs.iter().rposition(|t| t.group.as_ref() == Some(group)) {
                self.place_block(|t| ids.contains(&t.id) && t.kind == TabKind::Terminal && t.group.as_ref() != Some(group), at + 1);
            }
        }
        for t in &mut self.tabs {
            if t.kind == TabKind::Terminal && ids.contains(&t.id) {
                t.group = name.clone();
            }
        }
        self.marked.clear();
        if let Some(name) = name {
            self.collect_group(&name);
        }
        self.pack_groups();
        self.dismiss_tab_hint();
        self.relayout();
    }

    pub(crate) fn begin_tab_drag(&mut self, i: usize, ctrl: bool, shift: bool, start: (f32, f32)) {
        let id = self.tabs[i].id;
        self.dismiss_tab_hint();
        let ctrl_click = ctrl && self.can_detach(i);
        if ctrl_click {
            if self.marked.is_empty() && self.can_detach(self.active) && i != self.active {
                self.marked.insert(self.tabs[self.active].id);
            }
            // Defer toggling an existing member until release so Ctrl can
            // stay down when starting a drag on any marked tab.
            let was_marked = !self.marked.insert(id);
            self.drag_tab = Some(TabDrag {
                id,
                group: false,
                start,
                slot: None,
                target: None,
                moved: false,
                first_visible: None,
                ctrl_click: Some(was_marked),
            });
            self.pressed = Hit::Tab(i);
            self.invalidate();
            return;
        }
        let group = shift && self.tabs[i].group.is_some();
        if group || !self.marked.contains(&id) {
            self.marked.clear();
        }
        self.switch_tab(i);
        self.drag_tab = Some(TabDrag { id, group, start, slot: None, target: None, moved: false, first_visible: None, ctrl_click: None });
        self.pressed = Hit::Tab(i);
        self.invalidate();
    }

    // Keep both actions within the strip's tear-off threshold on every edge.
    pub(crate) fn group_buttons(&self, d: TabDrag) -> [Rect; 2] {
        let c = self.content_rect();
        let s = self.scale();
        let width = (300. * s).min((c.w - 12. * s).max(0.));
        let h = (36. * s).min((c.h - 12. * s).max(0.));
        let x = match self.tab_edge() {
            "left" => c.x + 6. * s,
            "right" => c.x + c.w - width - 6. * s,
            _ => (d.start.0 - width / 2.).max(c.x + 6. * s).min(c.x + c.w - width - 6. * s),
        };
        let y = match self.tab_edge() {
            "bottom" => c.y + c.h - h - 6. * s,
            "left" | "right" => (d.start.1 - h / 2.).max(c.y + 6. * s).min(c.y + c.h - h - 6. * s),
            _ => c.y + 6. * s,
        };
        let w = (width - 4. * s).max(0.) / 2.;
        [Rect::new(x, y, w, h), Rect::new(x + w + 4. * s, y, w, h)]
    }

    pub(crate) fn over_group_panel(&self, d: TabDrag, x: f32, y: f32) -> bool {
        let [a, b] = self.group_buttons(d);
        let pad = 12. * self.scale();
        Rect::new(a.x - pad, a.y - pad, b.x + b.w - a.x + 2. * pad, a.h + 2. * pad).contains(x, y)
    }

    pub(crate) fn group_target(&self, d: TabDrag, layout: &TabLayout, x: f32, y: f32) -> Option<GroupDrop> {
        if d.group || !self.tabs.iter().any(|t| t.id == d.id && t.kind == TabKind::Terminal) {
            return None;
        }
        let [new, remove] = self.group_buttons(d);
        if new.contains(x, y) {
            return Some(GroupDrop::New);
        }
        if remove.contains(x, y) {
            return Some(GroupDrop::Remove);
        }
        if let Some(&(i, _)) = layout.headers.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(GroupDrop::On(self.tabs[i].id));
        }
        let i = layout.tabs.iter().position(|r| r.w > 0. && r.contains(x, y))?;
        let dest = &self.tabs[i];
        if dest.id == d.id || self.marked.contains(&dest.id) || dest.kind != TabKind::Terminal {
            return None;
        }
        let r = layout.tabs[i];
        let fraction = if self.vertical_tabs() { (y - r.y) / r.h } else { (x - r.x) / r.w };
        (0.25..=0.75).contains(&fraction).then_some(GroupDrop::On(dest.id))
    }

    pub(crate) fn finish_tab_drag(&mut self, d: TabDrag, x: f32, y: f32) {
        if !d.moved {
            match d.ctrl_click {
                Some(true) => {
                    self.marked.remove(&d.id);
                }
                Some(false) => (),
                None => self.marked.clear(),
            }
            return;
        }
        let Some(source) = self.tabs.iter().find(|t| t.id == d.id) else { return };
        if d.group || source.kind != TabKind::Terminal {
            if self.over_tab_strip(x, y) {
                self.place_tabs(d.id, d.group, self.drop_index(x, y));
            }
            return;
        }
        let mut ids = self.selected_ids(d.id);
        match self.group_target(d, &self.tab_layout(), x, y) {
            Some(GroupDrop::Remove) => self.assign_group(&ids, None),
            Some(target) => {
                if let GroupDrop::On(id) = target {
                    let Some(dest) = self.tabs.iter().find(|t| t.id == id) else { return };
                    if let Some(name) = dest.group.clone() {
                        self.assign_group(&ids, Some(name));
                        return;
                    }
                    ids.push(id);
                }
                self.create_group(&ids);
            }
            None if self.over_tab_strip(x, y) => {
                let at = self.drop_index(x, y);
                let marked = std::mem::take(&mut self.marked);
                self.place_block(|t| t.id == d.id || marked.contains(&t.id), at);
                self.pack_groups();
            }
            None => (),
        }
    }

    pub(crate) fn draw_group_targets(&self, t: &Target, ch: &Chrome) {
        let Some(d) = self.drag_tab.filter(|d| d.moved && !d.group) else { return };
        if !self.tabs.iter().any(|tab| tab.id == d.id && tab.kind == TabKind::Terminal) {
            return;
        }
        let count = self.marked.len().max(1);
        let mut create = format!("+ New group ({count})");
        if let Some(tab) = self.tabs.iter().find(|tab| d.target == Some(GroupDrop::On(tab.id))) {
            create = tab.group.as_ref().map_or_else(|| format!("+ New group ({})", count + 1), |name| format!("Join {name}"));
        }
        let [new, remove] = self.group_buttons(d);
        let s = self.scale();
        for (r, label, hot) in [
            (new, create.as_str(), matches!(d.target, Some(GroupDrop::New | GroupDrop::On(_)))),
            (remove, "Remove from group", d.target == Some(GroupDrop::Remove)),
        ] {
            if r.w < 8. * s || r.h < 8. * s {
                continue;
            }
            t.rounded(Rect::new(r.x - s, r.y - s, r.w + 2. * s, r.h + 2. * s), 8. * s, color(if hot { ch.accent } else { ch.border }));
            t.rounded(r, 7. * s, color(if hot { ch.overlay_bg.blend(ch.accent, 0.28) } else { ch.overlay_bg }));
            let text = self.fit_text(label, &self.renderer.ui_small, r.w - 8. * s);
            self.renderer.centered(t, &text, &self.renderer.ui_small, r, color(ch.fg));
        }
    }
}
