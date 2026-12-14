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

#[derive(Default)]
pub struct Wheel {
    target: Option<(PaneId, bool, bool)>,
    remainder: f32,
}

// Full-screen console readers can disable arrow emulation (DEC 1007)
// while still consuming Windows mouse records. Report clicks and wheel
// presses, without enabling unsolicited motion or changing terminal modes.
fn mouse_reporting(t: &Terminal, shift: bool) -> Option<(MouseMode, MouseEncoding)> {
    if shift {
        return None;
    }
    if t.modes.mouse != MouseMode::None {
        return Some((t.modes.mouse, t.modes.mouse_enc));
    }
    (t.in_alt && !t.modes.alt_scroll).then_some((MouseMode::Click, MouseEncoding::Sgr))
}

impl Wheel {
    fn steps(&mut self, id: PaneId, explicit: bool, alt: bool, delta: i32, sensitivity: f32) -> i32 {
        let target = Some((id, explicit, alt));
        if self.target != target || self.remainder * (delta as f32) < 0. {
            self.remainder = 0.;
            self.target = target;
        }
        // Explicit mouse clients apply their own acceleration. The fallback
        // follows local history sensitivity, including precision wheel ticks.
        let units = if explicit { 1. } else { 3. };
        self.remainder += delta as f32 * sensitivity.clamp(0.25, 5.) * units;
        let steps = (self.remainder / 120.).trunc() as i32;
        self.remainder %= 120.;
        steps
    }
}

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
        self.flush_fold();
        self.dismiss_tab_hint();
        self.swallow_char = false;
        if vk == VK_ESCAPE.0 && self.rail_drag.is_some() {
            self.end_rail_drag(false);
            self.layout_click = Some(MouseButton::Left);
            self.swallow_char = true;
            return true;
        }
        if vk == VK_ESCAPE.0 && self.drag_tab.take().is_some() {
            self.pressed = Hit::None;
            self.swallow_char = true;
            self.invalidate();
            return true;
        }
        if vk == VK_ESCAPE.0 && matches!(self.overlay, Overlay::None) && !self.marked.is_empty() {
            self.marked.clear();
            self.invalidate();
            self.swallow_char = true;
            return true;
        }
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

        // Keep the transcript available for scrolling and copying after exit.
        if let Some(p) = self.focus_pane() {
            if p.exited.is_some() {
                let id = p.id;
                if !mods.ctrl && !mods.alt && !mods.shift && matches!(VIRTUAL_KEY(vk), VK_RETURN | VK_ESCAPE) {
                    self.swallow_char = true;
                    if vk == VK_RETURN.0 {
                        self.restart_exited(id);
                    } else {
                        self.close_pane(id);
                    }
                    return true;
                }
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
                self.copy_and_clear();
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
        let visible_profiles = self.profile_layout().map(|(l, _)| l.rows.len()).unwrap_or(1);
        // Take the overlay out so we can mutate self freely.
        let mut ov = std::mem::replace(&mut self.overlay, Overlay::None);
        let mut keep = true;
        let mut run: Option<Cmd> = None;
        match &mut ov {
            Overlay::None => keep = false,
            Overlay::InlineEdit(e) => match v {
                VK_ESCAPE | VK_RETURN => {
                    self.finish_inline_edit(e, v == VK_RETURN);
                    keep = false;
                }
                VK_HOME | VK_END | VK_LEFT | VK_RIGHT => {
                    e.cursor = match v {
                        VK_HOME => 0,
                        VK_END => e.text.len(),
                        VK_LEFT if e.selected => 0,
                        VK_RIGHT if e.selected => e.text.len(),
                        VK_LEFT => e.prev(),
                        _ => e.next(),
                    };
                    e.selected = false;
                }
                VK_BACK | VK_DELETE => {
                    if e.selected || mods.ctrl {
                        e.selected = true;
                        e.insert("");
                    } else if v == VK_BACK {
                        let prev = e.prev();
                        e.text.drain(prev..e.cursor);
                        e.cursor = prev;
                    } else {
                        e.text.drain(e.cursor..e.next());
                    }
                }
                _ if mods.ctrl && vk == b'A' as u16 => e.selected = true,
                _ if mods.ctrl && vk == b'V' as u16 => {
                    if let Some(t) = crate::clipboard::get_text(self.hwnd) {
                        e.insert(t.lines().next().unwrap_or(""));
                    }
                }
                _ => {}
            },

            Overlay::Sessions(p) => {
                p.pending_visit = None;
                let l = p.layout(self);
                let ids = p.visible(self);
                let n = ids.len().max(1);
                match v {
                    VK_ESCAPE => keep = false,
                    VK_RETURN => {
                        if let Some(&i) = ids.get(p.sel) {
                            run = Some(p.rows[i].cmd.clone());
                            keep = false;
                        }
                    }
                    VK_DOWN | VK_TAB if !mods.shift => p.sel = (p.sel + 1) % n,
                    VK_UP | VK_TAB => p.sel = (p.sel + n - 1) % n,
                    VK_LEFT if l.fixed > 0 => p.sel = 0,
                    VK_RIGHT if l.fixed > 0 && n > l.fixed => p.sel = l.fixed + l.first,
                    VK_HOME => p.sel = 0,
                    VK_END => p.sel = n - 1,
                    VK_NEXT => p.sel = (p.sel + l.page).min(n - 1),
                    VK_PRIOR => p.sel = p.sel.saturating_sub(l.page),
                    VK_BACK => {
                        if mods.ctrl {
                            p.query.clear();
                        } else {
                            p.query.pop();
                        }
                        p.reset();
                    }
                    _ if mods.ctrl && vk == b'V' as u16 => {
                        if let Some(t) = crate::clipboard::get_text(self.hwnd) {
                            p.query.push_str(t.lines().next().unwrap_or(""));
                            p.reset();
                        }
                    }
                    _ => {}
                }
                p.reveal(&l);
            }

            Overlay::Layout { sel, .. } => match v {
                VK_ESCAPE => keep = false,
                VK_LEFT | VK_UP => *sel = (*sel + 5) % 6,
                VK_RIGHT | VK_DOWN => *sel = (*sel + 1) % 6,
                VK_TAB => *sel = (*sel + if mods.shift { 5 } else { 1 }) % 6,
                VK_HOME => *sel = 0,
                VK_END => *sel = 5,
                VK_RETURN | VK_SPACE => {
                    self.swallow_char = true;
                    self.choose_layout(*sel);
                    keep = *sel == 4;
                }
                _ => {}
            },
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
            Overlay::Rename { text, tab, target, selected } => match v {
                VK_ESCAPE => keep = false,
                VK_RETURN => {
                    self.commit_name(*tab, target, text);
                    keep = false;
                }
                VK_BACK => {
                    if std::mem::take(selected) || mods.ctrl {
                        text.clear();
                    } else {
                        text.pop();
                    }
                }
                _ if mods.ctrl && vk == b'V' as u16 => {
                    if let Some(t) = crate::clipboard::get_text(self.hwnd) {
                        if std::mem::take(selected) {
                            text.clear();
                        }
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
            Overlay::Menu { profiles: Some(p), .. } if !matches!(v, VK_ESCAPE | VK_LEFT) => {
                let n = p.items.len();
                let next = match v {
                    VK_DOWN | VK_TAB if !mods.shift => Some(p.selected.map_or(p.first, |i| (i + 1) % n)),
                    VK_UP | VK_TAB => Some(p.selected.map_or(n - 1, |i| (i + n - 1) % n)),
                    VK_HOME => Some(0),
                    VK_END => Some(n - 1),
                    VK_RIGHT => Some(p.selected.unwrap_or(p.first)),
                    VK_RETURN | VK_SPACE => {
                        if let Some(i) = p.selected {
                            run = p.items[i].cmd.clone();
                            keep = false;
                            None
                        } else {
                            Some(p.first)
                        }
                    }
                    _ => None,
                };
                if let Some(i) = next {
                    p.leave = None;
                    p.select(i, visible_profiles);
                }
            }
            Overlay::Menu { profiles, .. } if profiles.is_some() => *profiles = None,
            Overlay::Menu { items, sel, .. } => match v {
                VK_RIGHT | VK_RETURN | VK_SPACE if matches!(items.get(*sel).and_then(|it| it.cmd.as_ref()), Some(Cmd::ProfilesMenu)) => {
                    run = Some(Cmd::ProfilesMenu);
                }
                VK_ESCAPE => keep = false,
                VK_DOWN | VK_RIGHT | VK_TAB if !mods.shift => *sel = crate::menu::step(items, *sel, 1),
                VK_UP | VK_LEFT | VK_TAB => *sel = crate::menu::step(items, *sel, -1),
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
            Overlay::Sessions(p) => {
                p.query.push(ch);
                p.reset();
            }
            Overlay::InlineEdit(e) => e.insert(ch.encode_utf8(&mut [0; 4])),
            Overlay::Rename { text, selected, .. } => {
                if std::mem::take(selected) {
                    text.clear();
                }
                text.push(ch);
            }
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
        self.panes.get(&id).is_some_and(|p| mouse_reporting(&p.term.lock().unwrap(), mods.shift).is_some())
    }

    fn send_mouse(&mut self, id: PaneId, button: MouseButton, kind: MouseKind, mods: Mods, col: usize, row: usize) {
        let Some(p) = self.panes.get(&id) else { return };
        let reporting = mouse_reporting(&p.term.lock().unwrap(), mods.shift);
        let Some((mode, enc)) = reporting else { return };
        if let Some(b) = encode_mouse(mode, enc, button, kind, mods, col, row) {
            p.write(&b);
        }
    }

    pub fn update_hover_url(&mut self) {
        let (x, y) = self.mouse_pos;
        let ctrl = self.ctrl_down;
        let target = self.pane_at(x, y);
        let link = target.filter(|_| ctrl && self.settings.smart_url_open).and_then(|id| {
            let (col, row) = self.cell_at(id, x, y)?;
            let t = self.panes.get(&id)?.term.lock().unwrap();
            let row = t.view_row_id(row);
            let (start, end, _) = t.url_at(row, col)?;
            Some((id, Match { row, start, end }))
        });
        let mut changed = false;
        for (id, p) in &mut self.panes {
            let next = link.filter(|(owner, _)| owner == id).map(|(_, m)| m);
            if p.hover != next {
                p.hover = next;
                changed = true;
            }
        }
        self.cursor_kind = if link.is_some() {
            2
        } else if target.is_some() && self.drag_divider.is_none() {
            1
        } else {
            0
        };
        // Cursor shape is handled by WM_SETCURSOR. Only a changed
        // underline needs pixels from the renderer.
        if changed {
            self.invalidate();
        }
    }

    // ------------------------------------------------------------------ mouse events

    pub fn on_mouse_move(&mut self, x: f32, y: f32) {
        self.mouse_pos = (x, y);
        let mods = App::current_mods();
        self.ctrl_down = mods.ctrl;

        if matches!(self.overlay, Overlay::Layout { .. }) {
            self.cursor_kind = 0;
            if let Some(index) = self.layout_item(x, y) {
                if let Overlay::Layout { sel, .. } = &mut self.overlay {
                    if *sel != index {
                        *sel = index;
                        self.invalidate();
                    }
                }
            }
            return;
        }
        if self.rail_drag.is_some() {
            self.resize_rail(x);
            return;
        }
        // Tab drag.
        if let Some(mut drag) = self.drag_tab {
            let Some(i) = self.tabs.iter().position(|t| t.id == drag.id) else {
                self.drag_tab = None;
                return;
            };
            if !drag.moved && (x - drag.start.0).hypot(y - drag.start.1) < 4. * self.scale() {
                return;
            }

            let first = !drag.moved;
            drag.moved = true;
            let l = self.tab_layout();
            // Pulled well off the strip: the tab comes out as a window of its own.
            if let Some(r) = l.tabs.get(i).filter(|r| r.w > 0.).or_else(|| l.tabs.iter().find(|r| r.w > 0.)) {
                let far = 66.0 * self.scale();
                let edge = 10.0 * self.scale();
                let off = if self.vertical_tabs() {
                    x < r.x - far || x > r.x + r.w + far || y < -edge || y > self.height + edge
                } else {
                    y < r.y - far || y > r.y + r.h + far || x < -edge || x > self.width + edge
                };
                if off
                    && !self.over_group_panel(drag, x, y)
                    && !drag.group
                    && self.marked.len() < 2
                    && self.settings.tab_tear_off
                    && self.can_detach(i)
                    && !self.fullscreen
                {
                    self.tear_request = Some(i);
                    return;
                }
            }
            let target = self.group_target(drag, &l, x, y);
            let slot = (target.is_none() && self.over_tab_strip(x, y)).then(|| self.drop_index_in(&l, x, y));
            if first || slot != drag.slot || target != drag.target {
                drag.target = target;
                drag.slot = slot;
                self.drag_tab = Some(drag);
                self.invalidate();
            }
            return;
        }
        if matches!(self.overlay, Overlay::InlineEdit(_)) {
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

        if let Overlay::Sessions(p) = &self.overlay {
            let hit = p.layout(self).hit(x, y);
            let index = hit.and_then(|id| p.visible(self).iter().position(|&i| i == id)).filter(|&idx| idx != p.sel);
            self.cursor_kind = 0;
            self.hover = Hit::None;
            self.dismiss_tab_hint();
            if let Some(index) = index {
                if let Overlay::Sessions(p) = &mut self.overlay {
                    p.sel = index;
                }
                self.invalidate();
            }
            return;
        }
        // Popup input belongs to the popup even when it overlaps the caption or a pane.
        if matches!(self.overlay, Overlay::Menu { .. } | Overlay::List { .. }) {
            self.cursor_kind = 0;
            self.hover = Hit::None;
            self.dismiss_tab_hint();
            if self.hover_profiles(x, y) {
                return;
            }
            if let Some(i) = self.menu_item_at(x, y).or_else(|| self.list_item_at(x, y)) {
                if let Overlay::Menu { sel, .. } | Overlay::List { sel, .. } = &mut self.overlay {
                    if *sel != i {
                        *sel = i;
                        self.invalidate();
                    }
                }
            }
            return;
        }
        // Hover state for tab bar.
        let h = self.hit_test(x, y);
        match h {
            Hit::Tab(i) if self.mouse_buttons_down == 0 && matches!(self.overlay, Overlay::None | Overlay::Find) => {
                if self.tab_hint.is_none_or(|(old, _, _)| old != i) {
                    self.tab_hint = Some((i, std::time::Instant::now(), false));
                }
            }
            _ => self.dismiss_tab_hint(),
        }
        if h != self.hover {
            self.hover = h;
            self.invalidate();
        }
        if h == Hit::RailGrip && self.mouse_buttons_down == 0 {
            self.cursor_kind = 3;
            return;
        }
        if y < self.titlebar_h() {
            self.cursor_kind = 0;
            return;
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
            }
        }
        if let Some(id) = target {
            if let Some((col, row)) = self.cell_at(id, x, y) {
                // Application mouse tracking.
                if self.panes[&id].sel_drag != SelDrag::Selecting && self.mouse_mode_active(id, mods) && self.overlay_is_none() {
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
        let before = p.selection.map(|s| (s.anchor, s.head, s.mode));
        let t = p.term.lock().unwrap();
        let pt = Point { row: t.view_row_id(row), col };
        match p.sel_mode {
            SelMode::Words => {
                if let Some((ar, a0, a1)) = p.word_anchor {
                    let (c0, c1) = t.word_bounds(pt.row, pt.col, "_-.~/\\:@%+#=?&");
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
        if before != p.selection.map(|s| (s.anchor, s.head, s.mode)) {
            self.invalidate();
        }
    }

    pub(crate) fn list_rows(&self, input: bool, anchor: Option<Rect>) -> usize {
        let s = self.scale();
        let y = anchor.map_or(self.titlebar_h() + 14. * s, |a| a.y + 2. * s);
        let space = self.height - y - (if input { 64. } else { 16. }) * s;
        ((space / (32. * s).round()).floor() as usize).clamp(1, 10)
    }

    pub fn list_item_at(&self, x: f32, y: f32) -> Option<usize> {
        let Overlay::List { items, query, sel, show_input, anchor, .. } = &self.overlay else { return None };
        let s = self.scale();
        let visible = filter_items(items, query);
        let row_h = (32.0 * s).round();
        let max_rows = self.list_rows(*show_input, *anchor);
        let input_h = if *show_input { 48.0 * s } else { 0.0 };
        let w = if anchor.is_some() { (260.0 * s).min(self.width - 10.0) } else { (600.0 * s).min(self.width - 30.0) };
        let (bx, by) = match anchor {
            Some(a) => ((a.x.min(self.width - w - 6.0 * s)).max(6.0 * s), a.y + 2.0 * s),
            None => ((self.width - w) / 2.0, self.titlebar_h() + 14.0 * s),
        };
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

    pub(crate) fn overlay_rect(&self) -> Option<Rect> {
        let s = self.scale();
        match &self.overlay {
            Overlay::Sessions(p) => Some(p.layout(self).panel),
            Overlay::Menu { .. } => self.menu_layout().map(|l| l.panel),
            Overlay::List { items, query, show_input, anchor, .. } => {
                let visible = filter_items(items, query);
                let row_h = (32.0 * s).round();
                let shown = visible.len().clamp(1, self.list_rows(*show_input, *anchor));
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

    /// Blank tab-strip space receives non-client clicks, while the
    /// terminal and tabs receive regular clicks. Both dismiss the flyout.
    pub(crate) fn dismiss_menu(&mut self) -> bool {
        if !matches!(self.overlay, Overlay::Menu { .. }) {
            return false;
        }
        self.overlay = Overlay::None;
        self.invalidate();
        true
    }

    fn group_at(&self, x: f32, y: f32) -> Option<u32> {
        match &self.overlay {
            Overlay::None => {
                let Hit::GroupHeader(i) = self.hit_test(x, y) else { return None };
                Some(self.tabs[i].id)
            }
            Overlay::Sessions(p) if p.groups => {
                let l = p.layout(self);
                let &(idx, r) = l.rows.iter().find(|(_, r)| r.contains(x, y))?;
                let row = &p.rows[idx];
                let Cmd::Group(id, GroupAction::Menu) = row.cmd else { return None };
                (row.badge == "Manage"
                    && (r.w <= 255. * self.scale() || x < r.x + r.w - 82. * self.scale())
                    && self.tabs.iter().any(|t| t.id == id && t.group.is_some()))
                .then_some(id)
            }
            _ => None,
        }
    }

    pub(crate) fn double_click_name(&mut self, x: f32, y: f32) -> bool {
        if let Overlay::Sessions(p) = &mut self.overlay {
            if let Some((id, _)) = p.pending_visit.take() {
                let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return false };
                self.layout_click = Some(MouseButton::Left);
                self.start_inline_edit(id, NameTarget::Tab, self.tab_title(i));
                return true;
            }
        }
        if matches!(self.overlay, Overlay::None) {
            if let Hit::Tab(i) = self.hit_test(x, y) {
                if self.tabs[i].kind != TabKind::Terminal {
                    return false;
                }
                self.dismiss_tab_hint();
                self.layout_click = Some(MouseButton::Left);
                self.run_cmd(Cmd::RenameTabAt(i));
                return true;
            }
        }
        let Some(id) = self.group_at(x, y) else { return false };
        self.dismiss_tab_hint();
        self.layout_click = Some(MouseButton::Left);
        self.pending_fold = None;
        let Some(name) = self.tabs.iter().find(|t| t.id == id).and_then(|t| t.group.clone()) else { return false };
        self.start_group_edit(id, name);
        true
    }

    pub fn on_mouse_down(&mut self, button: MouseButton, x: f32, y: f32) {
        // A delayed header click must never move the row under a second click.
        // Resolve the target against the layout the user actually saw.
        if self.pending_fold.is_some() {
            let member = match &self.overlay {
                Overlay::Sessions(p) => {
                    p.layout(self).hit(x, y).is_some_and(|i| matches!(p.rows[i].cmd, Cmd::Group(_, GroupAction::Visit)))
                }
                _ => matches!(self.hit_test(x, y), Hit::Tab(_) | Hit::TabClose(_)),
            };
            if member {
                self.pending_fold = None;
            } else {
                self.flush_fold();
            }
        }
        if let Overlay::Sessions(p) = &mut self.overlay {
            p.pending_visit = None;
        }
        self.dismiss_tab_hint();
        self.mouse_pos = (x, y);
        let mods = App::current_mods();
        self.last_input = std::time::Instant::now();

        if self.rail_drag.is_some() {
            return;
        }
        if matches!(self.overlay, Overlay::Layout { .. }) {
            self.layout_click = Some(button);
            if let Some(i) = self.layout_item(x, y) {
                if button == MouseButton::Left {
                    self.choose_layout(i);
                }
            } else if !self.layout_panel().contains(x, y) {
                self.overlay = Overlay::None;
                self.invalidate();
            }
            return;
        }
        if let Some((sub, first)) = self.profile_layout() {
            if sub.panel.contains(x, y) {
                self.layout_click = Some(button);
                if button == MouseButton::Left {
                    if let Some(i) = sub.rows.iter().position(|r| r.contains(x, y)) {
                        if let Overlay::Menu { profiles: Some(p), .. } = &self.overlay {
                            let cmd = p.items[first + i].cmd.clone();
                            self.dismiss_menu();
                            if let Some(c) = cmd {
                                self.run_cmd(c);
                            }
                        }
                    }
                }
                return;
            }
        }
        if button == MouseButton::Right || matches!(self.overlay, Overlay::Sessions(_)) {
            if let Some(id) = self.group_at(x, y) {
                self.layout_click = Some(button);
                if button == MouseButton::Right {
                    self.open_group_menu(id, x, y);
                }
                if button == MouseButton::Left {
                    self.queue_fold(id);
                }
                return;
            }
        }
        // Overlays capture clicks.
        match &self.overlay {
            Overlay::Sessions(p) => {
                self.layout_click = Some(button);
                let l = p.layout(self);
                let cmd = l.hit(x, y).filter(|_| button == MouseButton::Left).map(|i| p.rows[i].cmd.clone());
                if let Some(Cmd::Group(id, GroupAction::Visit)) = &cmd {
                    if l.rows.iter().any(|(_, r)| r.contains(x, y) && x < r.x + r.w - 82. * self.scale()) {
                        let ms = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
                        if let Overlay::Sessions(p) = &mut self.overlay {
                            p.pending_visit = Some((*id, std::time::Instant::now() + std::time::Duration::from_millis(ms.into())));
                        }
                        return;
                    }
                }
                if cmd.is_some() || !l.panel.contains(x, y) || l.close.contains(x, y) {
                    self.overlay = Overlay::None;
                    if let Some(c) = cmd {
                        self.run_cmd(c);
                    }
                    self.invalidate();
                }
                return;
            }
            Overlay::Menu { items, .. } => {
                if let Some(i) = self.menu_item_at(x, y) {
                    self.layout_click = Some(button);
                    if button != MouseButton::Left {
                        return;
                    }
                    if matches!(items[i].cmd, Some(Cmd::ProfilesMenu)) {
                        self.show_profile_flyout(false);
                        return;
                    }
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
                self.dismiss_menu();
                // Keep direct tab switching, but don't start a selection or
                // pass either half of an outside click to a mouse-aware app.
                if self.content_rect().contains(x, y) {
                    self.layout_click = Some(button);
                    return;
                }
            }
            Overlay::List { .. } => {
                if let Some(i) = self.list_item_at(x, y) {
                    self.layout_click = Some(button);
                    if button != MouseButton::Left {
                        return;
                    }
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
            Overlay::InlineEdit(edit) => {
                self.layout_click = Some(button);
                if let Some(label) = self.edit_location(edit).filter(|r| r.contains(x, y)) {
                    let f = &self.renderer;
                    let caret = f.text_width(&edit.text[..edit.cursor], &f.ui_bold);
                    let dx = if edit.selected { 0. } else { (caret + 6. * self.scale() - label.w).max(0.) };
                    let target = x - label.x - 2. * self.scale() + dx;
                    let mut cursor = 0;
                    let mut prev = 0.;
                    for (idx, ch) in edit.text.char_indices() {
                        let end = idx + ch.len_utf8();
                        let width = f.text_width(&edit.text[..end], &f.ui_bold);
                        if target < (prev + width) * 0.5 {
                            break;
                        }
                        prev = width;
                        cursor = end;
                    }
                    if let Overlay::InlineEdit(e) = &mut self.overlay {
                        e.selected = false;
                        e.cursor = cursor;
                    }
                    self.invalidate();
                    return;
                }
                if let Overlay::InlineEdit(mut e) = std::mem::replace(&mut self.overlay, Overlay::None) {
                    self.finish_inline_edit(&mut e, true);
                }
                return;
            }
            Overlay::Confirm { .. } | Overlay::Rename { .. } => {
                return;
            }
            Overlay::Find => {
                if self.on_find_click(x, y) {
                    return;
                }
            }
            Overlay::None | Overlay::Layout { .. } => {}
        }

        // Tab bar.
        let hit = self.hit_test(x, y);
        if hit != Hit::None {
            match (hit, button) {
                (Hit::RailGrip, MouseButton::Left) => self.start_rail_drag(x),
                (Hit::RailGrip, MouseButton::Right) => self.open_strip_menu(x, y),
                (Hit::TabClose(i), MouseButton::Left) if mods.ctrl => {
                    self.begin_tab_drag(i, true, false, (x, y));
                }
                (Hit::GroupHeader(i), MouseButton::Left) => {
                    self.dismiss_tab_hint();
                    self.drag_tab = Some(TabDrag {
                        id: self.tabs[i].id,
                        group: true,
                        start: (x, y),
                        slot: None,
                        target: None,
                        moved: false,
                        first_visible: None,
                        ctrl_click: None,
                    });
                    self.pressed = hit;
                }
                (Hit::Tab(i), MouseButton::Left) => {
                    self.begin_tab_drag(i, mods.ctrl, mods.shift, (x, y));
                }
                (Hit::Tab(i), MouseButton::Middle) | (Hit::TabClose(i), MouseButton::Left) => self.close_tab(i),
                (Hit::Tab(i), MouseButton::Right) | (Hit::TabClose(i), MouseButton::Right) => {
                    self.open_tab_menu(i, Rect::new(x, y, 0., 0.));
                }
                (Hit::NewTab, MouseButton::Left) => self.new_tab(None, None, None),
                (Hit::Dropdown, MouseButton::Left) => {
                    self.layout_click = Some(button);
                    self.open_profile_menu();
                }
                (Hit::Groups, MouseButton::Left | MouseButton::Right) => {
                    self.layout_click = Some(button);
                    self.open_groups();
                }
                (Hit::Layout, MouseButton::Left | MouseButton::Right) => {
                    self.layout_click = Some(button);
                    self.open_layout();
                }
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
        let reporting = mouse_reporting(&self.panes[&id].term.lock().unwrap(), mods.shift);
        // Clipboard gestures consume the matching release too. Keep drag and
        // motion reporting intact for full mouse clients unless Shift is held.
        let selected = button == MouseButton::Right && self.panes[&id].selection.is_some();
        let copy = selected && !(self.settings.copy_on_select && self.panes[&id].auto_copied);
        if selected
            || (matches!(button, MouseButton::Right | MouseButton::Middle) && matches!(reporting, None | Some((MouseMode::Click, _))))
        {
            self.layout_click = Some(button);
            if copy {
                self.copy_and_clear();
            } else {
                self.paste();
            }
            return;
        }
        self.mouse_buttons_down |= match button {
            MouseButton::Left => 1,
            MouseButton::Right => 2,
            MouseButton::Middle => 4,
            _ => 0,
        };
        if let Some(p) = self.panes.get_mut(&id) {
            p.bell = false;
        }
        if button == MouseButton::Left {
            self.pending_click = None;
            if let Some((MouseMode::Click, enc)) = reporting {
                // Click-only applications do not need motion. Defer both halves
                // until release so a selection never activates an item underneath.
                self.begin_selection(id, col, row, mods);
                self.pending_click = Some((id, col, row, mods, enc));
                return;
            }
        }
        if reporting.is_some() {
            self.last_mouse_cell = Some((id, col, row));
            self.send_mouse(id, button, MouseKind::Press, mods, col, row);
            return;
        }

        if button == MouseButton::Left {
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
        p.auto_copied = false;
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
        if button == MouseButton::Left && self.rail_drag.is_some() {
            self.resize_rail(x);
            self.end_rail_drag(true);
            return;
        }
        if self.layout_click == Some(button) {
            self.layout_click = None;
            return;
        }
        let mods = App::current_mods();
        self.settings_mouse_up();
        self.mouse_buttons_down &= !match button {
            MouseButton::Left => 1,
            MouseButton::Right => 2,
            MouseButton::Middle => 4,
            _ => 0,
        };
        if button == MouseButton::Left {
            if let (Hit::GroupHeader(_), Some(d)) = (self.pressed, self.drag_tab) {
                if !d.moved && self.group_at(x, y) == Some(d.id) {
                    self.queue_fold(d.id);
                }
            }
            self.pressed = Hit::None;
            if let Some(drag) = self.drag_tab {
                // Resolve the drop against the preview viewport before clearing it.
                self.finish_tab_drag(drag, x, y);
                self.drag_tab = None;
                self.invalidate();
                return;
            }
            if self.drag_divider.take().is_some() {
                self.relayout();
                return;
            }
        }
        let Some(id) = self.focus_pane_id() else { return };
        let was_selecting = self.panes.get(&id).is_some_and(|p| p.sel_drag == SelDrag::Selecting);
        if button == MouseButton::Left {
            let click = self.pending_click.take();
            if was_selecting && self.pane_at(x, y) == Some(id) {
                if let Some((col, row)) = self.cell_at(id, x, y) {
                    // Windows can coalesce motion before a fast release.
                    self.drag_selection(id, col, row);
                    if let Some((pid, c, r, down, enc)) = click {
                        let p = &self.panes[&id];
                        if (pid, c, r) == (id, col, row)
                            && p.selection.is_none()
                            && mouse_reporting(&p.term.lock().unwrap(), mods.shift) == Some((MouseMode::Click, enc))
                        {
                            let mut report = Vec::new();
                            for kind in [MouseKind::Press, MouseKind::Release] {
                                if let Some(bytes) = encode_mouse(MouseMode::Click, enc, button, kind, down, col, row) {
                                    report.extend(bytes);
                                }
                            }
                            p.write(&report);
                        }
                    }
                }
            }
        }
        if was_selecting && button == MouseButton::Left {
            if let Some(p) = self.panes.get_mut(&id) {
                p.sel_drag = SelDrag::None;
            }
            if self.settings.copy_on_select && self.panes.get(&id).is_some_and(|p| p.selection.is_some()) {
                let copied = self.copy_selection();
                self.panes.get_mut(&id).unwrap().auto_copied = copied;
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
        if matches!(self.overlay, Overlay::InlineEdit(_)) {
            return;
        }
        if matches!(self.overlay, Overlay::Menu { .. } | Overlay::List { .. } | Overlay::Sessions(_)) {
            self.menu_wheel += delta;
            let steps = self.menu_wheel / 120;
            self.menu_wheel %= 120;
            if steps == 0 {
                return;
            }
            if let Overlay::Sessions(p) = &self.overlay {
                let l = p.layout(self);
                if let Overlay::Sessions(p) = &mut self.overlay {
                    p.scroll(&l, steps);
                }
                self.invalidate();
                return;
            }
            let sub = self.profile_layout();
            match &mut self.overlay {
                Overlay::Menu { profiles: Some(p), .. } => {
                    if let Some((layout, first)) = sub {
                        let max = p.items.len() - layout.rows.len();
                        p.first = first.saturating_add_signed(-(steps as isize)).min(max);
                        p.selected = layout.rows.iter().position(|r| r.contains(x, y)).map(|i| i + p.first);
                    }
                }
                Overlay::Menu { items, sel, .. } => {
                    for _ in 0..steps.unsigned_abs() {
                        *sel = crate::menu::step(items, *sel, -steps.signum());
                    }
                }
                Overlay::List { items, query, sel, .. } => {
                    let n = filter_items(items, query).len();
                    *sel = sel.saturating_add_signed(-steps as isize).min(n.saturating_sub(1));
                }
                _ => unreachable!(),
            }
            self.invalidate();
            return;
        }
        self.menu_wheel = 0;
        if self.rail_drag.is_some() {
            return;
        }
        if self.vertical_tabs() && self.drag_tab.is_some_and(|d| d.moved) {
            if self.over_tab_strip(x, y) {
                self.tab_wheel += delta;
                let steps = self.tab_wheel / 120;
                self.tab_wheel %= 120;
                if steps != 0 {
                    let layout = self.tab_layout();
                    let visible =
                        layout.tabs.iter().filter(|r| r.w > 0.).count() + layout.headers.iter().filter(|(i, _)| self.folded_at(*i)).count();
                    let next =
                        layout.first_slot.saturating_add_signed(-(steps as isize)).min(layout.slot_count.saturating_sub(visible.max(1)));
                    self.drag_tab.as_mut().unwrap().first_visible = Some(next);
                    self.on_mouse_move(x, y);
                    self.invalidate();
                }
            }
            return;
        }
        if matches!(self.overlay, Overlay::Layout { .. }) {
            return;
        }
        if matches!(self.overlay, Overlay::None)
            && matches!(self.hit_test(x, y), Hit::Tab(_) | Hit::TabClose(_) | Hit::GroupHeader(_) | Hit::NewTab | Hit::Dropdown)
            && !self.tabs.is_empty()
        {
            self.tab_wheel += delta;
            let steps = self.tab_wheel / 120;
            self.tab_wheel %= 120;
            if steps != 0 {
                self.dismiss_tab_hint();
                let next = self.active.saturating_add_signed(-(steps as isize)).min(self.tabs.len() - 1);
                if next != self.active {
                    self.switch_tab(next);
                }
            }
            return;
        }
        let mods = App::current_mods();
        if mods.ctrl {
            self.zoom_wheel += delta;
            let steps = self.zoom_wheel / 120;
            self.zoom_wheel %= 120;
            for _ in 0..steps.unsigned_abs() {
                self.run_action(if steps > 0 { Action::ZoomIn } else { Action::ZoomOut });
            }
            return;
        }
        self.zoom_wheel = 0;
        if self.active_is_settings() {
            self.settings_wheel(delta, x);
            return;
        }
        let Some(id) = self.pane_at(x, y) else { return };
        let (in_alt, alt_scroll, app_cursor, mouse, explicit) = {
            let t = self.panes[&id].term.lock().unwrap();
            (
                t.in_alt,
                t.modes.alt_scroll,
                t.modes.app_cursor,
                mouse_reporting(&t, mods.shift),
                t.modes.mouse != MouseMode::None && !mods.shift,
            )
        };
        let steps = self.wheel.steps(id, explicit, in_alt, delta, self.settings.scroll_sensitivity);
        if steps == 0 {
            return;
        }
        if let Some((mode, enc)) = mouse {
            let Some((col, row)) = self.cell_at(id, x, y) else { return };
            let btn = if steps > 0 { MouseButton::WheelUp } else { MouseButton::WheelDown };
            if let Some(bytes) = encode_mouse(mode, enc, btn, MouseKind::Press, mods, col, row) {
                // One write through all live-update and tab-transfer relays.
                if steps.unsigned_abs() == 1 {
                    self.panes[&id].write(&bytes);
                } else {
                    self.panes[&id].write(&bytes.repeat(steps.unsigned_abs() as usize));
                }
            }
            return;
        }
        if in_alt && alt_scroll {
            let key = if steps > 0 { Special::Up } else { Special::Down };
            if let Some(b) = encode_special(key, Mods::default(), app_cursor) {
                let mut out = Vec::new();
                for _ in 0..steps.unsigned_abs() {
                    out.extend_from_slice(&b);
                }
                if let Some(p) = self.panes.get(&id) {
                    p.write(&out);
                }
            }
            return;
        }
        let lines = steps as isize;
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
        self.dismiss_tab_hint();
        if !focused {
            self.pending_click = None;
            self.end_rail_drag(false);
            self.layout_click = None;
            self.drag_tab = None;
            self.dismiss_menu();
            if matches!(self.overlay, Overlay::Layout { .. }) {
                self.overlay = Overlay::None;
                self.invalidate();
            }
        }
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

#[cfg(test)]
mod wheel_tests {
    use super::*;
    #[test]
    fn full_screen_wheel_with_no_arrow_emulation_survives_handoff() {
        let mut term = Terminal::new(43, 126, 20000, Theme::default());
        term.advance(b"\x1b[?1049h\x1b[?1007l\x1b[?1000l\x1b[?1006l");
        let mut t: Terminal = serde_json::from_slice(&serde_json::to_vec(&term).unwrap()).unwrap();
        assert_eq!(t.scrollback_len(), 0);
        let (mode, enc) = mouse_reporting(&t, false).unwrap();
        for (button, code) in [(MouseButton::WheelUp, 64), (MouseButton::WheelDown, 65)] {
            assert_eq!(
                encode_mouse(mode, enc, button, MouseKind::Press, Mods::default(), 5, 2).unwrap(),
                format!("\x1b[<{code};6;3M").as_bytes()
            );
        }
        assert_eq!(t.modes.mouse, MouseMode::None);
        assert_eq!(mouse_reporting(&t, true), None);
        t.advance(b"\x1b[?1049l");
        assert_eq!(mouse_reporting(&t, false), None);
    }
    #[test]
    fn fallback_forwards_click_release_and_three_steps_per_notch() {
        let mut t = Terminal::new(43, 126, 20000, Theme::default());
        t.advance(b"\x1b[?1049h\x1b[?1007l");
        let (mode, enc) = mouse_reporting(&t, false).unwrap();
        for (kind, end) in [(MouseKind::Press, 'M'), (MouseKind::Release, 'm')] {
            assert_eq!(
                encode_mouse(mode, enc, MouseButton::Left, kind, Mods::default(), 5, 2).unwrap(),
                format!("\x1b[<0;6;3{end}").as_bytes()
            );
        }
        assert!(encode_mouse(mode, enc, MouseButton::None, MouseKind::Motion, Mods::default(), 5, 2).is_none());
        let mut wheel = Wheel::default();
        assert_eq!(wheel.steps(5, false, true, 120, 1.), 3);
        assert_eq!(wheel.steps(5, false, true, -40, 1.), -1);
        assert_eq!(wheel.steps(5, true, true, 120, 1.), 1);
    }
    #[test]
    fn alternate_arrow_mode_and_explicit_mouse_modes_keep_priority() {
        let mut t = Terminal::new(5, 10, 100, Theme::default());
        t.advance(b"\x1b[?1049h");
        assert_eq!(mouse_reporting(&t, false), None);
        assert!(t.modes.alt_scroll);
        t.advance(b"\x1b[?1007l\x1b[?1002h");
        assert_eq!(mouse_reporting(&t, false), Some((MouseMode::Drag, MouseEncoding::X10)));
        t.advance(b"\x1b[?1006h");
        assert_eq!(mouse_reporting(&t, false), Some((MouseMode::Drag, MouseEncoding::Sgr)));
    }
}
