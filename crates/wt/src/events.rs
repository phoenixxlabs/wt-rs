//! Keyboard and mouse event handling.

use crate::app::*;
use crate::input::*;
use crate::layout::PaneId;
use crate::pane::*;
use crate::render::Rect;
use crate::ui::filter_items;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use wt_config::{Action, KeyChord};
use wt_term::*;

pub(crate) fn vk_name(vk: u16, shift: bool) -> Option<String> {
    let v = VIRTUAL_KEY(vk);
    Some(match v {
        VK_TAB => "tab".into(),
        VK_RETURN => "enter".into(),
        VK_ESCAPE => "escape".into(),
        VK_SPACE => "space".into(),
        VK_BACK => "backspace".into(),
        VK_DELETE => "delete".into(),
        VK_INSERT => "insert".into(),
        VK_HOME => "home".into(),
        VK_END => "end".into(),
        VK_PRIOR => "pageup".into(),
        VK_NEXT => "pagedown".into(),
        VK_UP => "up".into(),
        VK_DOWN => "down".into(),
        VK_LEFT => "left".into(),
        VK_RIGHT => "right".into(),
        VK_OEM_PLUS => {
            if shift {
                "plus".into()
            } else {
                "equals".into()
            }
        }
        VK_ADD => "plus".into(),
        VK_OEM_MINUS | VK_SUBTRACT => "minus".into(),
        VK_OEM_COMMA => "comma".into(),
        VK_OEM_PERIOD => "period".into(),
        _ => {
            if (0x41..=0x5A).contains(&vk) {
                ((vk as u8 + 32) as char).to_string()
            } else if (0x30..=0x39).contains(&vk) {
                ((vk as u8) as char).to_string()
            } else if (0x60..=0x69).contains(&vk) {
                (((vk - 0x60) as u8 + b'0') as char).to_string()
            } else if (0x70..=0x87).contains(&vk) {
                format!("f{}", vk - 0x6F)
            } else {
                return None;
            }
        }
    })
}

fn is_modifier_vk(vk: u16) -> bool {
    matches!(
        VIRTUAL_KEY(vk),
        VK_SHIFT
            | VK_CONTROL
            | VK_MENU
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_LMENU
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
            | VK_CAPITAL
            | VK_NUMLOCK
            | VK_SCROLL
    )
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

impl App {
    // ------------------------------------------------------------------ keyboard

    /// Returns true if the key was consumed (caller should not call DefWindowProc).
    pub fn on_key_down(&mut self, vk: u16) -> bool {
        self.swallow_char = false;
        let mods = App::current_mods();
        self.ctrl_down = mods.ctrl;
        if is_modifier_vk(vk) {
            // Ctrl toggles URL hover underlines.
            if vk == VK_CONTROL.0 {
                self.update_hover_url();
            }
            return true;
        }

        if !matches!(self.overlay, Overlay::None) {
            return self.overlay_key(vk, mods);
        }
        if self.active_is_settings() && self.settings_key(vk, mods) {
            return true;
        }

        // A dead pane: any key closes it.
        if let Some(p) = self.focus_pane() {
            if p.exited.is_some() {
                let id = p.id;
                self.swallow_char = true;
                self.close_pane(id);
                return true;
            }
        }

        // Key bindings. AltGr arrives as Ctrl+Alt: don't let it trigger bindings.
        let altgr = mods.ctrl && mods.alt && key_down(VK_RMENU);
        if !altgr {
            if let Some(name) = vk_name(vk, mods.shift) {
                let mut cands = vec![KeyChord { ctrl: mods.ctrl, shift: mods.shift, alt: mods.alt, win: false, key: name.clone() }];
                if name == "plus" && mods.shift {
                    cands.push(KeyChord { ctrl: mods.ctrl, shift: false, alt: mods.alt, win: false, key: name.clone() });
                }
                for c in cands {
                    if let Some(a) = self.bindings.get(&c).cloned() {
                        let in_alt = self.focus_pane().is_some_and(|p| p.term.lock().unwrap().in_alt);
                        let scrolly = matches!(a, Action::ScrollPage(_) | Action::ScrollLines(_)) && in_alt;
                        // Copy on a plain Ctrl+key with nothing selected is the key itself (Ctrl+C
                        // interrupts), as in Windows Terminal.
                        let nothing_to_copy =
                            matches!(a, Action::Copy) && !c.shift && !c.alt && self.focus_pane().is_none_or(|p| p.selection.is_none());
                        if !scrolly && !nothing_to_copy {
                            self.swallow_char = true;
                            self.run_action(a);
                            return true;
                        }
                    }
                }
            }
        }

        // Ctrl+Break (Ctrl+Pause) interrupts the foreground program the way a console would.
        if mods.ctrl && !mods.alt && VIRTUAL_KEY(vk) == VK_CANCEL {
            self.swallow_char = true;
            if let Some(p) = self.focus_pane() {
                p.send_break();
            }
            return true;
        }

        // Ctrl+C copies when there is a selection (otherwise it is ^C); Ctrl+V pastes.
        if mods.ctrl && !mods.alt && !mods.shift {
            if vk == b'C' as u16 && self.focus_pane().is_some_and(|p| p.selection.is_some()) {
                self.swallow_char = true;
                self.copy_selection();
                if let Some(p) = self.focus_pane_mut() {
                    p.clear_selection();
                }
                self.invalidate();
                return true;
            }
            if vk == b'V' as u16 {
                self.swallow_char = true;
                self.paste();
                return true;
            }
        }

        let app_cursor = self.focus_pane().is_some_and(|p| p.term.lock().unwrap().modes.app_cursor);
        let special = match VIRTUAL_KEY(vk) {
            VK_UP => Some(Special::Up),
            VK_DOWN => Some(Special::Down),
            VK_LEFT => Some(Special::Left),
            VK_RIGHT => Some(Special::Right),
            VK_HOME => Some(Special::Home),
            VK_END => Some(Special::End),
            VK_INSERT => Some(Special::Insert),
            VK_DELETE => Some(Special::Delete),
            VK_PRIOR => Some(Special::PageUp),
            VK_NEXT => Some(Special::PageDown),
            VK_BACK => Some(Special::Backspace),
            VK_TAB if mods.shift || mods.alt => Some(Special::Tab),
            v if (VK_F1.0..=VK_F20.0).contains(&v.0) => Some(Special::F((v.0 - VK_F1.0 + 1) as u8)),
            _ => None,
        };
        if let Some(sp) = special {
            if let Some(bytes) = encode_special(sp, mods, app_cursor) {
                self.swallow_char = true;
                self.send_input(&bytes);
                return true;
            }
        }
        if VIRTUAL_KEY(vk) == VK_SPACE && mods.ctrl && !mods.alt {
            self.swallow_char = true;
            self.send_input(&[0]);
            return true;
        }
        // Keypad keys with NumLock off, Enter etc. fall through to WM_CHAR.
        false
    }

    pub fn on_key_up(&mut self, vk: u16) {
        self.swallow_char = false;
        if vk == VK_CONTROL.0 {
            self.ctrl_down = false;
            self.update_hover_url();
        }
    }

    pub fn on_char(&mut self, unit: u16, sys: bool) {
        if self.swallow_char {
            self.swallow_char = false;
            return;
        }
        let ch = if (0xD800..0xDC00).contains(&unit) {
            self.high_surrogate = Some(unit);
            return;
        } else if (0xDC00..0xE000).contains(&unit) {
            match self.high_surrogate.take() {
                Some(hi) => char::decode_utf16([hi, unit]).next().and_then(|r| r.ok()),
                None => None,
            }
        } else {
            self.high_surrogate = None;
            char::from_u32(unit as u32)
        };
        let Some(ch) = ch else { return };
        if !matches!(self.overlay, Overlay::None) {
            self.overlay_char(ch);
            return;
        }
        if self.active_is_settings() {
            self.settings_char(ch);
            return;
        }
        let mut buf = [0u8; 4];
        let mut bytes = Vec::new();
        if sys {
            bytes.push(0x1b);
        }
        bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        self.send_input(&bytes);
    }

    // ------------------------------------------------------------------ overlays

    fn overlay_key(&mut self, vk: u16, mods: Mods) -> bool {
        let v = VIRTUAL_KEY(vk);
        let navlike = matches!(
            v,
            VK_RETURN
                | VK_ESCAPE
                | VK_BACK
                | VK_TAB
                | VK_UP
                | VK_DOWN
                | VK_LEFT
                | VK_RIGHT
                | VK_HOME
                | VK_END
                | VK_PRIOR
                | VK_NEXT
                | VK_DELETE
                | VK_F3
        );
        if navlike || (mods.ctrl && !mods.alt) {
            self.swallow_char = true;
        }
        // Take the overlay out so we can mutate self freely.
        let mut ov = std::mem::replace(&mut self.overlay, Overlay::None);
        let mut keep = true;
        let mut run: Option<Cmd> = None;
        match &mut ov {
            Overlay::None => keep = false,
            Overlay::Find => {
                let mut changed = false;
                match v {
                    VK_ESCAPE => keep = false,
                    VK_RETURN | VK_F3 | VK_DOWN => {
                        self.overlay = Overlay::Find;
                        self.run_action(if mods.shift { Action::FindPrev } else { Action::FindNext });
                        return true;
                    }
                    VK_UP => {
                        self.overlay = Overlay::Find;
                        self.run_action(Action::FindPrev);
                        return true;
                    }
                    VK_BACK => {
                        if let Some(f) = self.focus_pane_mut().and_then(|p| p.find.as_mut()) {
                            if mods.ctrl {
                                f.query.clear();
                            } else {
                                f.query.pop();
                            }
                            changed = true;
                        }
                    }
                    _ if mods.alt && vk == b'C' as u16 => {
                        if let Some(f) = self.focus_pane_mut().and_then(|p| p.find.as_mut()) {
                            f.case_sensitive = !f.case_sensitive;
                            changed = true;
                        }
                    }
                    _ if mods.ctrl && vk == b'V' as u16 => {
                        if let Some(t) = crate::clipboard::get_text(self.hwnd) {
                            let t: String = t.lines().next().unwrap_or("").to_string();
                            if let Some(f) = self.focus_pane_mut().and_then(|p| p.find.as_mut()) {
                                f.query.push_str(&t);
                                changed = true;
                            }
                        }
                    }
                    _ => {}
                }
                if changed {
                    self.overlay = Overlay::Find;
                    self.requery_find();
                    return true;
                }
            }
            Overlay::Rename { text, tab } => match v {
                VK_ESCAPE => keep = false,
                VK_RETURN => {
                    let t = text.trim().to_string();
                    if let Some(tb) = self.tabs.get_mut(*tab) {
                        tb.custom_title = if t.is_empty() { None } else { Some(t) };
                    }
                    self.update_window_title();
                    keep = false;
                }
                VK_BACK => {
                    if mods.ctrl {
                        text.clear();
                    } else {
                        text.pop();
                    }
                }
                _ if mods.ctrl && vk == b'V' as u16 => {
                    if let Some(t) = crate::clipboard::get_text(self.hwnd) {
                        text.push_str(t.lines().next().unwrap_or(""));
                    }
                }
                _ => {}
            },
            Overlay::Confirm { yes, .. } => match v {
                VK_RETURN | VK_Y => {
                    run = Some(yes.clone());
                    keep = false;
                }
                VK_ESCAPE | VK_N => keep = false,
                _ => {}
            },
            Overlay::Menu { items, sel, .. } => match v {
                VK_ESCAPE => keep = false,
                VK_DOWN | VK_TAB if !mods.shift => *sel = crate::menu::step(items, *sel, 1),
                VK_UP | VK_TAB => *sel = crate::menu::step(items, *sel, -1),
                VK_HOME => *sel = crate::menu::first(items),
                VK_END => {
                    let last = items.len().saturating_sub(1);
                    *sel = if items.get(last).is_some_and(|i| i.is_separator()) { crate::menu::step(items, last, -1) } else { last };
                }
                VK_RETURN | VK_SPACE => {
                    run = items.get(*sel).and_then(|i| i.cmd.clone());
                    keep = false;
                }
                _ => {}
            },
            Overlay::List { items, query, sel, show_input, .. } => {
                let vis = filter_items(items, query);
                let n = vis.len();
                match v {
                    VK_ESCAPE => keep = false,
                    VK_DOWN | VK_TAB if !mods.shift => {
                        if n > 0 {
                            *sel = (*sel + 1) % n
                        }
                    }
                    VK_UP | VK_TAB => {
                        if n > 0 {
                            *sel = (*sel + n - 1) % n
                        }
                    }
                    VK_NEXT => *sel = (*sel + 8).min(n.saturating_sub(1)),
                    VK_PRIOR => *sel = sel.saturating_sub(8),
                    VK_HOME => *sel = 0,
                    VK_END => *sel = n.saturating_sub(1),
                    VK_RETURN => {
                        if let Some(&i) = vis.get(*sel) {
                            run = Some(items[i].1.clone());
                        }
                        keep = false;
                    }
                    VK_BACK if *show_input => {
                        if mods.ctrl {
                            query.clear();
                        } else {
                            query.pop();
                        }
                        *sel = 0;
                    }
                    _ if *show_input && mods.ctrl && vk == b'V' as u16 => {
                        if let Some(t) = crate::clipboard::get_text(self.hwnd) {
                            query.push_str(t.lines().next().unwrap_or(""));
                            *sel = 0;
                        }
                    }
                    _ => {}
                }
            }
        }
        if keep {
            self.overlay = ov;
        } else {
            // Closing the find box keeps its highlights; clear them if the query is empty.
            if matches!(ov, Overlay::Find) {
                if let Some(p) = self.focus_pane_mut() {
                    if p.find.as_ref().is_some_and(|f| f.query.is_empty()) {
                        p.find = None;
                    }
                }
            }
        }
        if let Some(c) = run {
            self.run_cmd(c);
        }
        self.invalidate();
        true
    }

    fn overlay_char(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        let mut refind = false;
        match &mut self.overlay {
            Overlay::Find => {
                if let Some(p) = self.panes.get_mut(&self.tabs[self.active].focus) {
                    if let Some(f) = p.find.as_mut() {
                        f.query.push(ch);
                        refind = true;
                    }
                }
            }
            Overlay::Rename { text, .. } => text.push(ch),
            Overlay::List { query, sel, show_input, .. } if *show_input => {
                query.push(ch);
                *sel = 0;
            }
            _ => {}
        }
        if refind {
            self.requery_find();
        }
        self.invalidate();
    }

    fn requery_find(&mut self) {
        let mut jump: Option<(PaneId, u64)> = None;
        if let Some(p) = self.focus_pane_mut() {
            if let Some(f) = p.find.as_mut() {
                f.computed_gen = 0;
                f.current = None;
            }
            p.refresh_find();
            if let Some(f) = p.find.as_ref() {
                if let Some(i) = f.current {
                    jump = Some((p.id, f.matches[i].row));
                }
            }
        }
        if let Some((id, row)) = jump {
            if let Some(p) = self.panes.get(&id) {
                p.term.lock().unwrap().scroll_to_row_id(row);
            }
        }
        self.invalidate();
    }

    // ------------------------------------------------------------------ mouse helpers

    fn cell_at(&self, id: PaneId, x: f32, y: f32) -> Option<(usize, usize)> {
        let p = self.panes.get(&id)?;
        let pad = self.pane_pad(p);
        let (cw, ch) = self.cell_size();
        let col = (((x - p.rect.x - pad) / cw).floor().max(0.0) as usize).min(p.cols.saturating_sub(1));
        let row = (((y - p.rect.y - pad) / ch).floor().max(0.0) as usize).min(p.rows.saturating_sub(1));
        Some((col, row))
    }

    fn mouse_mode_active(&self, id: PaneId, mods: Mods) -> bool {
        if mods.shift {
            return false;
        }
        self.panes.get(&id).is_some_and(|p| p.term.lock().unwrap().modes.mouse != MouseMode::None)
    }

    fn send_mouse(&mut self, id: PaneId, button: MouseButton, kind: MouseKind, mods: Mods, col: usize, row: usize) {
        let Some(p) = self.panes.get(&id) else { return };
        let (mode, enc) = {
            let t = p.term.lock().unwrap();
            (t.modes.mouse, t.modes.mouse_enc)
        };
        if let Some(b) = encode_mouse(mode, enc, button, kind, mods, col, row) {
            p.write(&b);
        }
    }

    pub fn update_hover_url(&mut self) {
        let (x, y) = self.mouse_pos;
        let ctrl = self.ctrl_down;
        let target = self.pane_at(x, y);
        let cell = target.and_then(|id| self.cell_at(id, x, y).map(|c| (id, c)));
        for p in self.panes.values_mut() {
            p.hover = None;
        }
        if ctrl && self.settings.smart_url_open {
            if let Some((id, (col, row))) = cell {
                if let Some(p) = self.panes.get_mut(&id) {
                    let t = p.term.lock().unwrap();
                    let rid = t.view_row_id(row);
                    if let Some((s, e, _)) = t.url_at(rid, col) {
                        drop(t);
                        p.hover = Some(Match { row: rid, start: s, end: e });
                    }
                }
            }
        }
        self.cursor_kind = if self.panes.values().any(|p| p.hover.is_some()) {
            2
        } else if target.is_some() && self.drag_divider.is_none() {
            1
        } else {
            0
        };
        self.invalidate();
    }

    // ------------------------------------------------------------------ mouse events

    pub fn on_mouse_move(&mut self, x: f32, y: f32) {
        self.mouse_pos = (x, y);
        let mods = App::current_mods();
        self.ctrl_down = mods.ctrl;

        // Tab drag.
        if let Some(i) = self.drag_tab {
            let l = self.tab_layout();
            // Pulled well off the strip: the tab comes out as a window of its own.
            if let Some(r) = l.tabs.get(i) {
                let far = 26.0 * self.scale();
                let off = y < r.y - far || y > r.y + r.h + far || x < -far || x > self.width + far;
                if off && self.settings.tab_tear_off && self.can_detach(i) && !self.fullscreen {
                    self.tear_request = Some(i);
                    return;
                }
            }
            if let Some(j) = l.tabs.iter().position(|r| x >= r.x && x < r.x + r.w) {
                if j != i && i < self.tabs.len() {
                    let t = self.tabs.remove(i);
                    self.tabs.insert(j, t);
                    self.active = j;
                    self.drag_tab = Some(j);
                    self.invalidate();
                }
            }
            return;
        }
        // Divider drag.
        if let Some(d) = self.drag_divider.clone() {
            let ratio = match d.axis {
                crate::layout::Axis::Horizontal => (x - d.parent.x) / d.parent.w,
                crate::layout::Axis::Vertical => (y - d.parent.y) / d.parent.h,
            };
            self.tabs[self.active].root.set_ratio_at(&d.path, ratio);
            self.relayout();
            return;
        }

        // Hover state for tab bar.
        let h = self.hit_test(x, y);
        if h != self.hover {
            self.hover = h;
            self.invalidate();
        }
        if y < self.titlebar_h() {
            self.cursor_kind = 0;
            return;
        }

        if let Overlay::Menu { .. } = self.overlay {
            if let Some(i) = self.menu_item_at(x, y) {
                if let Overlay::Menu { sel, .. } = &mut self.overlay {
                    if *sel != i {
                        *sel = i;
                        self.invalidate();
                    }
                }
            }
        }
        if let Overlay::List { .. } = self.overlay {
            // Hover highlighting for popup lists.
            if let Some(i) = self.list_item_at(x, y) {
                if let Overlay::List { sel, .. } = &mut self.overlay {
                    *sel = i;
                }
                self.invalidate();
            }
        }

        if self.active_is_settings() {
            self.settings_mouse_move(x, y);
            self.cursor_kind = 0;
            return;
        }

        // Dividers.
        if self.dividers.iter().any(|d| d.hit.contains(x, y)) && self.rects.len() > 1 {
            let axis = self.dividers.iter().find(|d| d.hit.contains(x, y)).map(|d| d.axis);
            self.cursor_kind = if axis == Some(crate::layout::Axis::Horizontal) { 3 } else { 4 };
            return;
        }

        let target = self.pane_at(x, y);
        if self.settings.focus_follow_mouse && self.mouse_buttons_down == 0 && self.overlay_is_none() {
            if let Some(id) = target {
                self.set_focus(id);
                self.invalidate();
            }
        }
        if let Some(id) = target {
            if let Some((col, row)) = self.cell_at(id, x, y) {
                // Application mouse tracking.
                if self.mouse_mode_active(id, mods) && self.overlay_is_none() {
                    let btn = if self.mouse_buttons_down & 1 != 0 {
                        MouseButton::Left
                    } else if self.mouse_buttons_down & 2 != 0 {
                        MouseButton::Right
                    } else if self.mouse_buttons_down & 4 != 0 {
                        MouseButton::Middle
                    } else {
                        MouseButton::None
                    };
                    if self.last_mouse_cell != Some((id, col, row)) {
                        self.last_mouse_cell = Some((id, col, row));
                        self.send_mouse(id, btn, MouseKind::Motion, mods, col, row);
                    }
                }
                // Selection drag.
                let selecting = self.panes.get(&id).is_some_and(|p| p.sel_drag == SelDrag::Selecting);
                if selecting {
                    self.drag_selection(id, col, row);
                }
            }
        } else if let Some(id) = self.focus_pane_id() {
            // Dragging outside the pane: autoscroll.
            if self.panes.get(&id).is_some_and(|p| p.sel_drag == SelDrag::Selecting) {
                self.autoscroll_tick();
            }
        }
        self.update_hover_url();
    }

    fn overlay_is_none(&self) -> bool {
        matches!(self.overlay, Overlay::None)
    }

    pub fn autoscroll_tick(&mut self) {
        let (x, y) = self.mouse_pos;
        let Some(id) = self.focus_pane_id() else { return };
        let Some(p) = self.panes.get(&id) else { return };
        if p.sel_drag != SelDrag::Selecting {
            return;
        }
        let r = p.rect;
        let (_, ch) = self.cell_size();
        let delta: isize = if y < r.y {
            (((r.y - y) / ch).ceil() as isize).clamp(1, 6)
        } else if y > r.y + r.h {
            -(((y - r.y - r.h) / ch).ceil() as isize).clamp(1, 6)
        } else {
            0
        };
        if delta != 0 {
            p.term.lock().unwrap().scroll_view(delta);
            let cy = y.clamp(r.y, r.y + r.h - 1.0);
            if let Some((col, row)) = self.cell_at(id, x.clamp(r.x, r.x + r.w - 1.0), cy) {
                self.drag_selection(id, col, row);
            }
            self.invalidate();
        }
    }

    fn drag_selection(&mut self, id: PaneId, col: usize, row: usize) {
        let Some(p) = self.panes.get_mut(&id) else { return };
        let delim = self.settings.word_delimiters.clone();
        let t = p.term.lock().unwrap();
        let pt = Point { row: t.view_row_id(row), col };
        match p.sel_mode {
            SelMode::Words => {
                if let Some((ar, a0, a1)) = p.word_anchor {
                    let (c0, c1) = t.word_bounds(pt.row, pt.col, "_-.~/\\:@%+#=?&");
                    let _ = &delim;
                    let mut s = p.selection.unwrap_or_else(|| Selection::new(Point { row: ar, col: a0 }, SelMode::Words));
                    if (pt.row, pt.col) >= (ar, a0) {
                        s.anchor = Point { row: ar, col: a0 };
                        s.head = Point { row: pt.row, col: c1 };
                    } else {
                        s.anchor = Point { row: ar, col: a1 };
                        s.head = Point { row: pt.row, col: c0 };
                    }
                    p.selection = Some(s);
                }
            }
            SelMode::Lines => {
                let mut s = p.selection.unwrap_or_else(|| Selection::new(p.sel_origin, SelMode::Lines));
                s.anchor = p.sel_origin;
                s.head = pt;
                p.selection = Some(s);
            }
            mode => {
                if p.selection.is_none() && pt != p.sel_origin {
                    p.selection = Some(Selection::new(p.sel_origin, mode));
                }
                if let Some(s) = p.selection.as_mut() {
                    s.head = pt;
                }
            }
        }
        drop(t);
        self.invalidate();
    }

    pub fn list_item_at(&self, x: f32, y: f32) -> Option<usize> {
        let Overlay::List { items, query, sel, show_input, anchor, .. } = &self.overlay else { return None };
        let s = self.scale();
        let visible = filter_items(items, query);
        let row_h = (32.0 * s).round();
        let max_rows = 10usize;
        let shown = visible.len().min(max_rows);
        let input_h = if *show_input { 48.0 * s } else { 0.0 };
        let w = if anchor.is_some() { (260.0 * s).min(self.width - 10.0) } else { (600.0 * s).min(self.width - 30.0) };
        let (bx, by) = match anchor {
            Some(a) => ((a.x.min(self.width - w - 6.0 * s)).max(6.0 * s), a.y + 2.0 * s),
            None => ((self.width - w) / 2.0, self.titlebar_h() + 14.0 * s),
        };
        let _ = shown;
        let start = if *sel >= max_rows { sel + 1 - max_rows } else { 0 };
        let top = by + input_h + 6.0 * s;
        if x < bx || x > bx + w || y < top {
            return None;
        }
        let row = ((y - top) / row_h).floor() as usize;
        if row >= max_rows || start + row >= visible.len() {
            return None;
        }
        Some(start + row)
    }

    fn overlay_rect(&self) -> Option<Rect> {
        let s = self.scale();
        match &self.overlay {
            Overlay::Menu { .. } => self.menu_layout().map(|l| l.panel),
            Overlay::List { items, query, show_input, anchor, .. } => {
                let visible = filter_items(items, query);
                let row_h = (32.0 * s).round();
                let shown = visible.len().clamp(1, 10);
                let input_h = if *show_input { 48.0 * s } else { 0.0 };
                let w = if anchor.is_some() { (260.0 * s).min(self.width - 10.0) } else { (600.0 * s).min(self.width - 30.0) };
                let h = input_h + shown as f32 * row_h + 12.0 * s;
                let (x, y) = match anchor {
                    Some(a) => ((a.x.min(self.width - w - 6.0 * s)).max(6.0 * s), a.y + 2.0 * s),
                    None => ((self.width - w) / 2.0, self.titlebar_h() + 14.0 * s),
                };
                Some(Rect::new(x, y, w, h))
            }
            _ => None,
        }
    }

    pub fn on_mouse_down(&mut self, button: MouseButton, x: f32, y: f32) {
        self.mouse_pos = (x, y);
        let mods = App::current_mods();
        self.last_input = std::time::Instant::now();

        // Overlays capture clicks.
        match &self.overlay {
            Overlay::Menu { items, .. } => {
                if let Some(i) = self.menu_item_at(x, y) {
                    let cmd = items[i].cmd.clone();
                    self.overlay = Overlay::None;
                    if let Some(c) = cmd {
                        self.run_cmd(c);
                    }
                    self.invalidate();
                    return;
                }
                let inside = self.overlay_rect().is_some_and(|r| r.contains(x, y));
                if inside {
                    return; // a click on a separator or the padding keeps the menu open
                }
                self.overlay = Overlay::None;
                self.invalidate();
                // fall through so the click still lands (e.g. on a tab)
            }
            Overlay::List { .. } => {
                if let Some(i) = self.list_item_at(x, y) {
                    let cmd = if let Overlay::List { items, query, .. } = &self.overlay {
                        let vis = filter_items(items, query);
                        vis.get(i).map(|&k| items[k].1.clone())
                    } else {
                        None
                    };
                    self.overlay = Overlay::None;
                    if let Some(c) = cmd {
                        self.run_cmd(c);
                    }
                    self.invalidate();
                    return;
                }
                let inside = self.overlay_rect().is_some_and(|r| r.contains(x, y));
                if !inside {
                    self.overlay = Overlay::None;
                    self.invalidate();
                    // fall through so the click still lands (e.g. on a tab)
                } else {
                    return;
                }
            }
            Overlay::Confirm { .. } | Overlay::Rename { .. } => {
                return;
            }
            Overlay::Find => {
                if self.on_find_click(x, y) {
                    return;
                }
            }
            Overlay::None => {}
        }

        // Tab bar.
        let hit = self.hit_test(x, y);
        if hit != Hit::None {
            match (hit, button) {
                (Hit::Tab(i), MouseButton::Left) => {
                    self.switch_tab(i);
                    self.drag_tab = Some(i);
                    self.pressed = hit;
                }
                (Hit::Tab(i), MouseButton::Middle) | (Hit::TabClose(i), MouseButton::Left) => self.close_tab(i),
                (Hit::Tab(i), MouseButton::Right) | (Hit::TabClose(i), MouseButton::Right) => {
                    let l = self.tab_layout();
                    let r = l.tabs[i];
                    self.open_tab_menu(i, Rect::new(x, r.y + r.h, 0.0, 0.0));
                }
                (Hit::NewTab, MouseButton::Left) => self.new_tab(None, None, None),
                (Hit::Dropdown, MouseButton::Left) => self.open_profile_menu(),
                (Hit::Min | Hit::Max | Hit::Close, MouseButton::Left) => self.pressed = hit,
                _ => {}
            }
            return;
        }

        if self.active_is_settings() {
            if button == MouseButton::Left {
                self.settings_mouse_down(x, y);
            }
            return;
        }

        // Dividers.
        if button == MouseButton::Left && self.rects.len() > 1 {
            if let Some(d) = self.dividers.iter().find(|d| d.hit.contains(x, y)).cloned() {
                self.drag_divider = Some(d);
                return;
            }
        }

        let Some(id) = self.pane_at(x, y) else { return };
        if Some(id) != self.focus_pane_id() {
            self.set_focus(id);
        }
        let Some((col, row)) = self.cell_at(id, x, y) else { return };
        self.mouse_buttons_down |= match button {
            MouseButton::Left => 1,
            MouseButton::Right => 2,
            MouseButton::Middle => 4,
            _ => 0,
        };
        if let Some(p) = self.panes.get_mut(&id) {
            p.bell = false;
        }
        if self.mouse_mode_active(id, mods) {
            self.last_mouse_cell = Some((id, col, row));
            self.send_mouse(id, button, MouseKind::Press, mods, col, row);
            return;
        }

        match button {
            MouseButton::Left => {
                // Ctrl+click opens links.
                if mods.ctrl && self.settings.smart_url_open {
                    let url = {
                        let p = &self.panes[&id];
                        let t = p.term.lock().unwrap();
                        let rid = t.view_row_id(row);
                        t.url_at(rid, col).map(|(_, _, u)| u)
                    };
                    if let Some(u) = url {
                        crate::wnd::open_url(self.hwnd, &u);
                        return;
                    }
                }
                self.begin_selection(id, col, row, mods);
            }
            MouseButton::Right => {
                let has_sel = self.panes.get(&id).is_some_and(|p| p.selection.is_some());
                if has_sel {
                    self.copy_selection();
                    if let Some(p) = self.panes.get_mut(&id) {
                        p.clear_selection();
                    }
                } else {
                    self.paste();
                }
                self.invalidate();
            }
            MouseButton::Middle => self.paste(),
            _ => {}
        }
    }

    fn begin_selection(&mut self, id: PaneId, col: usize, row: usize, mods: Mods) {
        let dbl = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u128;
        let Some(p) = self.panes.get_mut(&id) else { return };
        let t = p.term.lock().unwrap();
        let rid = t.view_row_id(row);
        let pt = Point { row: rid, col };
        let now = std::time::Instant::now();
        let count = match p.last_click {
            Some((at, n, prev)) if now.duration_since(at).as_millis() <= dbl && prev == pt => (n % 3) + 1,
            _ => 1,
        };
        p.last_click = Some((now, count, pt));
        p.sel_origin = pt;
        p.sel_drag = SelDrag::Selecting;
        match count {
            2 => {
                let (c0, c1) = t.word_bounds(rid, col, "_-.~/\\:@%+#=?&");
                let mut s = Selection::new(Point { row: rid, col: c0 }, SelMode::Words);
                s.head = Point { row: rid, col: c1 };
                p.selection = Some(s);
                p.word_anchor = Some((rid, c0, c1));
                p.sel_mode = SelMode::Words;
            }
            3 => {
                let mut s = Selection::new(pt, SelMode::Lines);
                s.head = pt;
                p.selection = Some(s);
                p.sel_mode = SelMode::Lines;
            }
            _ => {
                p.selection = None;
                p.word_anchor = None;
                p.sel_mode = if mods.alt { SelMode::Block } else { SelMode::Cells };
            }
        }
        drop(t);
        self.invalidate();
    }

    pub fn on_mouse_up(&mut self, button: MouseButton, x: f32, y: f32) {
        let mods = App::current_mods();
        self.settings_mouse_up();
        self.mouse_buttons_down &= !match button {
            MouseButton::Left => 1,
            MouseButton::Right => 2,
            MouseButton::Middle => 4,
            _ => 0,
        };
        if button == MouseButton::Left {
            self.pressed = Hit::None;
            if self.drag_tab.take().is_some() {
                return;
            }
            if self.drag_divider.take().is_some() {
                return;
            }
        }
        let Some(id) = self.focus_pane_id() else { return };
        let was_selecting = self.panes.get(&id).is_some_and(|p| p.sel_drag == SelDrag::Selecting);
        if was_selecting && button == MouseButton::Left {
            if let Some(p) = self.panes.get_mut(&id) {
                p.sel_drag = SelDrag::None;
            }
            if self.settings.copy_on_select && self.panes.get(&id).is_some_and(|p| p.selection.is_some()) {
                self.copy_selection();
            }
        }
        if let Some(pid) = self.pane_at(x, y) {
            if let Some((col, row)) = self.cell_at(pid, x, y) {
                if self.mouse_mode_active(pid, mods) && !was_selecting {
                    self.send_mouse(pid, button, MouseKind::Release, mods, col, row);
                }
            }
        }
        self.invalidate();
    }

    pub fn on_wheel(&mut self, delta: i32, x: f32, y: f32) {
        let mods = App::current_mods();
        if mods.ctrl {
            self.wheel_accum += delta as f32;
            while self.wheel_accum >= 120.0 {
                self.run_action(Action::ZoomIn);
                self.wheel_accum -= 120.0;
            }
            while self.wheel_accum <= -120.0 {
                self.run_action(Action::ZoomOut);
                self.wheel_accum += 120.0;
            }
            return;
        }
        if let Overlay::List { items, query, sel, .. } = &mut self.overlay {
            let n = filter_items(items, query).len();
            if n > 0 {
                *sel = if delta > 0 { sel.saturating_sub(1) } else { (*sel + 1).min(n - 1) };
            }
            self.invalidate();
            return;
        }
        if self.active_is_settings() {
            self.settings_wheel(delta, x);
            return;
        }
        let Some(id) = self.pane_at(x, y) else { return };
        self.wheel_accum += delta as f32 * self.settings.scroll_sensitivity;
        let notches = (self.wheel_accum / 120.0).trunc() as i32;
        if notches == 0 {
            return;
        }
        self.wheel_accum -= notches as f32 * 120.0;
        let Some((col, row)) = self.cell_at(id, x, y) else { return };
        if self.mouse_mode_active(id, mods) {
            let btn = if notches > 0 { MouseButton::WheelUp } else { MouseButton::WheelDown };
            for _ in 0..notches.abs().min(10) {
                self.send_mouse(id, btn, MouseKind::Press, mods, col, row);
            }
            return;
        }
        let (in_alt, alt_scroll, app_cursor) = {
            let t = self.panes[&id].term.lock().unwrap();
            (t.in_alt, t.modes.alt_scroll, t.modes.app_cursor)
        };
        if in_alt && alt_scroll {
            let key = if notches > 0 { Special::Up } else { Special::Down };
            if let Some(b) = encode_special(key, Mods::default(), app_cursor) {
                let mut out = Vec::new();
                for _ in 0..(notches.abs() * 3) {
                    out.extend_from_slice(&b);
                }
                if let Some(p) = self.panes.get(&id) {
                    p.write(&out);
                }
            }
            return;
        }
        let lines = (notches * 3) as isize;
        self.panes[&id].term.lock().unwrap().scroll_view(lines);
        self.invalidate();
    }

    fn on_find_click(&mut self, x: f32, y: f32) -> bool {
        let Some(l) = self.find_layout() else { return false };
        if !l.frame.contains(x, y) {
            return false;
        }
        if l.case.contains(x, y) {
            if let Some(f) = self.focus_pane_mut().and_then(|p| p.find.as_mut()) {
                f.case_sensitive = !f.case_sensitive;
            }
            self.requery_find();
        } else if l.prev.contains(x, y) {
            self.run_action(Action::FindPrev);
        } else if l.next.contains(x, y) {
            self.run_action(Action::FindNext);
        } else if l.close.contains(x, y) {
            self.overlay = Overlay::None;
            self.invalidate();
        }
        true
    }

    pub fn on_focus(&mut self, focused: bool) {
        self.focused = focused;
        self.blink_on = true;
        if let Some(p) = self.focus_pane() {
            if p.term.lock().unwrap().modes.focus_events {
                p.write(if focused { b"\x1b[I" } else { b"\x1b[O" });
            }
        }
        if focused {
            if let Some(p) = self.focus_pane_mut() {
                p.bell = false;
            }
        }
        self.invalidate();
    }

    /// Drop files onto the window: paste their (quoted) paths.
    pub fn on_drop_paths(&mut self, paths: Vec<String>) {
        let text = paths.iter().map(|p| if p.contains(' ') { format!("\"{p}\"") } else { p.clone() }).collect::<Vec<_>>().join(" ");
        self.send_input(text.as_bytes());
    }
}
