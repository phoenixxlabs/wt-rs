//! Application state: tabs, panes, layout, actions.

use crate::clipboard;
use crate::input::*;
use crate::layout::*;
use crate::pane::*;
use crate::render::*;
use crate::util::theme_from_scheme;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::Foundation::HWND;
use wt_config::*;
use wt_term::*;

pub struct Tab {
    #[allow(dead_code)]
    pub id: u32,
    pub root: Node,
    pub focus: PaneId,
    pub zoomed: Option<PaneId>,
    pub custom_title: Option<String>,
    pub broadcast: bool,
    /// Chosen colour for this tab (from the profile's `tabColor` or the picker); None = automatic.
    pub color: Option<wt_term::Rgb>,
    /// A terminal tab, or the settings page (which has no panes: `root`/`focus` are placeholders).
    pub kind: TabKind,
}

/// A tab lifted out of a window, with its running panes, on its way to another one.
pub struct Detached {
    pub tab: Tab,
    pub panes: Vec<Pane>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabKind {
    Terminal,
    Settings,
}

/// The pane id a settings tab carries; it is never in `App::panes`.
pub const NO_PANE: PaneId = u32::MAX;

#[derive(Clone, Debug)]
pub enum Cmd {
    Act(Action),
    SetScheme(String),
    ReloadSettings,
    CloseWindowNow,
    CloseTabAt(usize),
    MoveTabToNewWindow(usize),
    /// Look at what Windows Terminal has and ask before bringing it over.
    MigrateAsk,
    MigrateNow,
    CloseOthersExcept(usize),
    RenameTabAt(usize),
    TabColorMenu(usize),
    SetTabColor(usize, Option<wt_term::Rgb>),
    DuplicateTabAt(usize),
    PasteConfirmed(String),
    /// Set one setting (globally, or for the profile with that guid).
    SetKey {
        profile: Option<String>,
        key: String,
        raw: String,
    },
    ToggleDefaultTerminal,
    AddProfile,
    SchemeAction {
        op: String,
        name: String,
    },
    DuplicateProfile(String),
    DeleteProfile(String),
    ResetShortcuts,
    CheckUpdates,
    About,
}

/// The picker's fixed colours, chosen to read well on both dark and light chrome.
pub const TAB_COLORS: &[(&str, &str)] = &[
    ("Red", "#E5484D"),
    ("Orange", "#F76B15"),
    ("Amber", "#FFB224"),
    ("Green", "#30A46C"),
    ("Teal", "#12A594"),
    ("Blue", "#3E8EF7"),
    ("Indigo", "#6E56CF"),
    ("Pink", "#E93D82"),
];

pub enum Overlay {
    None,
    Find,
    Rename {
        text: String,
        tab: usize,
    },
    List {
        title: String,
        query: String,
        show_input: bool,
        items: Vec<(String, Cmd)>,
        sel: usize,
        anchor: Option<Rect>,
    },
    Confirm {
        message: String,
        yes: Cmd,
    },
    /// A Fluent-style flyout (see `menu.rs`).
    Menu {
        items: Vec<crate::menu::MenuItem>,
        sel: usize,
        anchor: Rect,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    None,
    Tab(usize),
    TabClose(usize),
    NewTab,
    Dropdown,
    Min,
    Max,
    Close,
    Caption,
}

pub struct TabLayout {
    pub tabs: Vec<Rect>,
    pub closes: Vec<Rect>,
    pub plus: Rect,
    pub dropdown: Rect,
    pub min: Rect,
    pub max: Rect,
    pub close: Rect,
}

pub struct App {
    pub hwnd: HWND,
    pub settings: Settings,
    pub renderer: Renderer,
    pub rt: Option<windows::Win32::Graphics::Direct2D::ID2D1HwndRenderTarget>,
    pub target: Option<Target>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub panes: HashMap<PaneId, Pane>,
    pub next_tab: u32,
    pub notify: Arc<Notify>,
    pub dpi: f32,
    pub width: f32,
    pub height: f32,
    pub fullscreen: bool,
    pub maximized: bool,
    pub overlay: Overlay,
    pub hover: Hit,
    pub pressed: Hit,
    pub rects: Vec<(PaneId, Rect)>,
    pub dividers: Vec<Divider>,
    pub drag_divider: Option<Divider>,
    pub drag_tab: Option<usize>,
    /// Set while a tab is dragged far enough off the strip: the window procedure lifts it out.
    pub tear_request: Option<usize>,
    /// Where a tab dragged over this window would land (drawn as a marker in the strip).
    pub drop_hint: Option<usize>,
    /// Fullscreen remembers the placement and style it came from.
    pub saved_placement: Option<windows::Win32::UI::WindowsAndMessaging::WINDOWPLACEMENT>,
    pub saved_style: isize,
    pub blink_on: bool,
    pub focused: bool,
    pub zoom_pt: f32,
    pub toast: Option<(String, Instant)>,
    pub settings_mtime: Option<SystemTime>,
    pub settings_ui: crate::settings_page::SettingsUi,
    /// Test hook: write the first handed-off session's screen here when it ends, then quit.
    pub handoff_dump: Option<std::path::PathBuf>,
    /// Frame-rate readout state (see `Settings::show_fps`).
    pub fps: std::cell::Cell<(u32, u32, Instant)>, // (frames this window, last fps, window start)
    pub swallow_char: bool,
    pub high_surrogate: Option<u16>,
    pub wheel_accum: f32,
    pub ctrl_down: bool,
    pub last_input: Instant,
    pub mouse_pos: (f32, f32),
    pub mouse_buttons_down: u8,
    pub last_mouse_cell: Option<(PaneId, usize, usize)>,
    pub warnings: Vec<String>,
    pub quit: bool,
    pub bindings: HashMap<KeyChord, Action>,
    /// 0 arrow, 1 I-beam, 2 hand, 3 resize horizontally, 4 resize vertically.
    pub cursor_kind: u8,
}

pub fn build_bindings(s: &Settings) -> HashMap<KeyChord, Action> {
    let mut m = HashMap::new();
    for b in &s.actions {
        if let Some(a) = b.action() {
            for c in b.chords() {
                m.insert(c, a.clone());
            }
        }
    }
    m
}

pub fn font_spec(s: &Settings, zoom: f32) -> FontSpec {
    FontSpec {
        face: s.font.face.clone(),
        size_pt: (s.font.size + zoom).clamp(4.0, 72.0),
        bold_weight: s.font.weight != "normal",
        line_height: s.font.line_height,
        ligatures: s.font.ligatures,
    }
}

impl App {
    pub fn new(hwnd: HWND, settings: Settings, dpi: f32, notify: Arc<Notify>, warnings: Vec<String>) -> Result<App, String> {
        let renderer = Renderer::new(dpi, &font_spec(&settings, 0.0)).map_err(|e| e.to_string())?;
        wt_conpty::set_reload_environment(settings.reload_environment_variables);
        let mtime = std::fs::metadata(Settings::settings_path()).and_then(|m| m.modified()).ok();
        Ok(App {
            hwnd,
            renderer,
            rt: None,
            target: None,
            tabs: Vec::new(),
            active: 0,
            panes: HashMap::new(),
            next_tab: 1,
            notify,
            dpi,
            width: 800.0,
            height: 600.0,
            fullscreen: false,
            maximized: false,
            overlay: Overlay::None,
            hover: Hit::None,
            pressed: Hit::None,
            rects: Vec::new(),
            dividers: Vec::new(),
            drag_divider: None,
            drag_tab: None,
            tear_request: None,
            drop_hint: None,
            saved_placement: None,
            saved_style: 0,
            blink_on: true,
            focused: true,
            zoom_pt: 0.0,
            toast: None,
            settings_mtime: mtime,
            settings_ui: Default::default(),
            handoff_dump: None,
            fps: std::cell::Cell::new((0, 0, Instant::now())),
            swallow_char: false,
            high_surrogate: None,
            wheel_accum: 0.0,
            ctrl_down: false,
            last_input: Instant::now(),
            mouse_pos: (0.0, 0.0),
            mouse_buttons_down: 0,
            last_mouse_cell: None,
            bindings: build_bindings(&settings),
            warnings,
            quit: false,
            cursor_kind: 0,
            settings,
        })
    }

    pub fn scale(&self) -> f32 {
        self.dpi / 96.0
    }

    // ------------------------------------------------------------------ geometry

    /// The caption row (title, minimise/maximise/close).
    pub fn caption_h(&self) -> f32 {
        if self.fullscreen {
            0.0
        } else {
            (38.0 * self.scale()).round()
        }
    }

    /// `alwaysShowTabs: false` hides the tab strip while there is only one tab.
    pub fn tabs_hidden(&self) -> bool {
        !self.settings.always_show_tabs && self.tabs.len() <= 1
    }

    /// `showTabsInTitlebar: false` puts the tabs in their own row under the caption row.
    pub fn separate_tab_row(&self) -> bool {
        !self.settings.show_tabs_in_titlebar && !self.tabs_hidden() && !self.fullscreen
    }

    pub fn tab_row_h(&self) -> f32 {
        (36.0 * self.scale()).round()
    }

    pub fn titlebar_h(&self) -> f32 {
        self.caption_h() + if self.separate_tab_row() { self.tab_row_h() } else { 0.0 }
    }

    pub fn content_rect(&self) -> Rect {
        let tb = self.titlebar_h();
        Rect::new(0.0, tb, self.width, (self.height - tb).max(1.0))
    }

    pub fn pane_gap(&self) -> f32 {
        (2.0 * self.scale()).round().max(1.0)
    }

    pub fn cell_size(&self) -> (f32, f32) {
        (self.renderer.metrics.cell_w, self.renderer.metrics.cell_h)
    }

    pub fn tab_layout(&self) -> TabLayout {
        let s = self.scale();
        let cap = self.caption_h();
        let separate = self.separate_tab_row();
        let (row_y, tb) = if separate { (cap, self.tab_row_h()) } else { (0.0, cap) };
        let btn_w = (46.0 * s).round();
        let close = Rect::new(self.width - btn_w, 0.0, btn_w, cap);
        let max = Rect::new(close.x - btn_w, 0.0, btn_w, cap);
        let min = Rect::new(max.x - btn_w, 0.0, btn_w, cap);
        let left = (8.0 * s).round();
        let plus_w = (36.0 * s).round();
        let dd_w = (28.0 * s).round();
        let drag_min = (48.0 * s).round();
        let right_edge = if separate { self.width - (8.0 * s).round() } else { min.x };
        let avail = (right_edge - left - plus_w - dd_w - if separate { 0.0 } else { drag_min }).max(60.0 * s);
        let titles: Vec<f32> = if self.settings.tab_width_mode == "equal" {
            vec![0.0; self.tabs.len()]
        } else {
            (0..self.tabs.len()).map(|i| self.renderer.text_width(&self.tab_title(i), &self.renderer.ui)).collect()
        };
        let widths = crate::geom::tab_widths(&self.settings.tab_width_mode, self.active, &titles, avail, s);
        let mut tabs = Vec::new();
        let mut closes = Vec::new();
        let ty = row_y + (4.0 * s).round();
        let mut x = left;
        for &tab_w in widths.iter() {
            let r = Rect::new(x, ty, tab_w, tb - (ty - row_y));
            x += tab_w;
            let cs = (20.0 * s).round();
            closes.push(Rect::new(r.x + r.w - cs - (6.0 * s).round(), r.y + (r.h - cs) / 2.0 - 1.0, cs, cs));
            tabs.push(r);
        }
        let end = x;
        let plus = Rect::new(end + (4.0 * s).round(), ty, plus_w, tb - (ty - row_y));
        let dropdown = Rect::new(plus.x + plus.w, ty, dd_w, tb - (ty - row_y));
        TabLayout { tabs, closes, plus, dropdown, min, max, close }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Hit {
        if self.fullscreen || y >= self.titlebar_h() {
            return Hit::None;
        }
        let l = self.tab_layout();
        if self.tabs_hidden() {
            return if l.close.contains(x, y) {
                Hit::Close
            } else if l.max.contains(x, y) {
                Hit::Max
            } else if l.min.contains(x, y) {
                Hit::Min
            } else {
                Hit::Caption
            };
        }
        if l.close.contains(x, y) {
            return Hit::Close;
        }
        if l.max.contains(x, y) {
            return Hit::Max;
        }
        if l.min.contains(x, y) {
            return Hit::Min;
        }
        if l.plus.contains(x, y) {
            return Hit::NewTab;
        }
        if l.dropdown.contains(x, y) {
            return Hit::Dropdown;
        }
        for i in 0..l.tabs.len() {
            if l.tabs[i].contains(x, y) {
                let show_close = self.tabs.len() > 1 || true;
                if show_close && l.closes[i].contains(x, y) {
                    return Hit::TabClose(i);
                }
                return Hit::Tab(i);
            }
        }
        Hit::Caption
    }

    pub fn pane_pad(&self, p: &Pane) -> f32 {
        (p.eff.padding * self.scale()).round()
    }

    /// Recompute pane rectangles, resize terminals/PTYs and request a repaint.
    pub fn relayout(&mut self) {
        // sixel pictures cover whole cells: tell every terminal how big a cell is
        let (cw, ch) = self.cell_size();
        for p in self.panes.values() {
            p.term.lock().unwrap().cell_px = (cw.round().max(1.0) as usize, ch.round().max(1.0) as usize);
        }
        self.rects.clear();
        self.dividers.clear();
        if self.tabs.is_empty() {
            return;
        }
        let content = self.content_rect();
        let gap = self.pane_gap();
        let tab = &self.tabs[self.active];
        if tab.kind == TabKind::Settings {
            self.invalidate();
            return;
        }
        match tab.zoomed.filter(|z| tab.root.contains(*z)) {
            Some(z) => self.rects.push((z, content)),
            None => tab.root.layout(content, gap, &mut self.rects, &mut self.dividers),
        }
        let (cw, ch) = self.cell_size();
        let rects = self.rects.clone();
        for (id, r) in rects {
            let pad = self.panes.get(&id).map(|p| self.pane_pad(p)).unwrap_or(0.0);
            if let Some(p) = self.panes.get_mut(&id) {
                p.rect = r;
                let cols = (((r.w - 2.0 * pad) / cw).floor() as usize).max(2);
                let rows = (((r.h - 2.0 * pad) / ch).floor() as usize).max(1);
                p.resize(rows, cols);
            }
        }
        self.invalidate();
    }

    pub fn invalidate(&self) {
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub fn focus_pane_id(&self) -> Option<PaneId> {
        self.tabs.get(self.active).map(|t| t.focus)
    }

    pub fn focus_pane(&self) -> Option<&Pane> {
        self.focus_pane_id().and_then(|id| self.panes.get(&id))
    }

    pub fn focus_pane_mut(&mut self) -> Option<&mut Pane> {
        let id = self.focus_pane_id()?;
        self.panes.get_mut(&id)
    }

    pub fn pane_at(&self, x: f32, y: f32) -> Option<PaneId> {
        self.rects.iter().find(|(_, r)| r.contains(x, y)).map(|(id, _)| *id)
    }

    // ------------------------------------------------------------------ panes & tabs

    fn effective_for(&self, profile: &Profile) -> EffectiveProfile {
        self.settings.effective(profile)
    }

    fn initial_size(&self) -> (usize, usize) {
        if let Some(p) = self.focus_pane() {
            (p.rows.max(5), p.cols.max(10))
        } else {
            (self.settings.initial_rows as usize, self.settings.initial_cols as usize)
        }
    }

    fn spawn_pane(
        &mut self,
        profile: &Profile,
        cwd: Option<String>,
        override_cmd: Option<&str>,
        size: (usize, usize),
    ) -> Result<PaneId, String> {
        let eff = self.effective_for(profile);
        let id = crate::pane::next_id();
        let pane = Pane::spawn(id, &eff, cwd, override_cmd, size.0, size.1, self.pane_notify())?;
        self.panes.insert(id, pane);
        Ok(id)
    }

    fn resolve_profile(&self, name: Option<&str>) -> Profile {
        match name.and_then(|n| self.settings.profile(n)) {
            Some(p) => p.clone(),
            None => self.settings.default_profile().clone(),
        }
    }

    fn focus_cwd(&self) -> Option<String> {
        self.focus_pane().and_then(|p| p.term.lock().unwrap().cwd.clone())
    }

    pub fn new_tab(&mut self, profile: Option<&str>, cwd: Option<String>, cmd: Option<&str>) {
        let prof = self.resolve_profile(profile);
        let cwd = cwd.or_else(|| self.focus_cwd());
        let size = self.initial_size();
        match self.spawn_pane(&prof, cwd, cmd, size) {
            Ok(pid) => {
                let tab = Tab {
                    id: self.next_tab,
                    root: Node::Leaf(pid),
                    focus: pid,
                    zoomed: None,
                    custom_title: None,
                    broadcast: false,
                    color: prof.tab_color.as_deref().and_then(wt_term::Rgb::from_hex),
                    kind: TabKind::Terminal,
                };
                self.next_tab += 1;
                self.tabs.push(tab);
                self.active = self.tabs.len() - 1;
                self.relayout();
                self.update_window_title();
            }
            Err(e) => self.toast(&format!("Failed to start {}: {}", prof.name, e)),
        }
    }

    /// Turn consoles Windows handed over into tabs. Returns how many were adopted.
    pub fn adopt_handoffs(&mut self) -> usize {
        let mut n = 0;
        for h in crate::handoff::take_pending() {
            let prof = self.settings.default_profile().clone();
            let eff = self.effective_for(&prof);
            let id = crate::pane::next_id();
            let (rows, cols) = self.initial_size();
            match Pane::attach(id, &eff, rows, cols, self.pane_notify(), h) {
                Ok(pane) => {
                    self.panes.insert(id, pane);
                    let tab = Tab {
                        id: self.next_tab,
                        root: Node::Leaf(id),
                        focus: id,
                        zoomed: None,
                        custom_title: None,
                        broadcast: false,
                        color: prof.tab_color.as_deref().and_then(wt_term::Rgb::from_hex),
                        kind: TabKind::Terminal,
                    };
                    self.next_tab += 1;
                    self.tabs.push(tab);
                    self.active = self.tabs.len() - 1;
                    n += 1;
                }
                Err(e) => self.toast(&format!("Could not take over a console: {e}")),
            }
        }
        if n > 0 {
            self.relayout();
            self.update_window_title();
            self.invalidate();
        }
        n
    }

    pub fn split(&mut self, dir: SplitDirection, profile: Option<&str>, cmd: Option<&str>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let target = tab.focus;
        let (axis, second) = match dir {
            SplitDirection::Right => (Axis::Horizontal, true),
            SplitDirection::Left => (Axis::Horizontal, false),
            SplitDirection::Down => (Axis::Vertical, true),
            SplitDirection::Up => (Axis::Vertical, false),
            SplitDirection::Auto => {
                let r = self.panes.get(&target).map(|p| p.rect).unwrap_or_default();
                let (cw, ch) = self.cell_size();
                if r.w / cw >= r.h / ch {
                    (Axis::Horizontal, true)
                } else {
                    (Axis::Vertical, true)
                }
            }
        };
        let prof = match profile {
            Some(n) => self.resolve_profile(Some(n)),
            None => self.panes.get(&target).map(|p| p.eff.profile.clone()).unwrap_or_else(|| self.settings.default_profile().clone()),
        };
        let cwd = self.focus_cwd();
        let mut size = self.initial_size();
        match axis {
            Axis::Horizontal => size.1 = (size.1 / 2).max(10),
            Axis::Vertical => size.0 = (size.0 / 2).max(4),
        }
        match self.spawn_pane(&prof, cwd, cmd, size) {
            Ok(pid) => {
                let tab = &mut self.tabs[self.active];
                tab.zoomed = None;
                tab.root.split_leaf(target, pid, axis, second);
                tab.focus = pid;
                self.relayout();
            }
            Err(e) => self.toast(&format!("Failed to start {}: {}", prof.name, e)),
        }
    }

    /// A wake-up channel for a new pane of this window.
    fn pane_notify(&self) -> std::sync::Arc<Notify> {
        Notify::for_window(self.hwnd.0 as isize)
    }

    /// The reader threads may post again: called when their wake-up is being served.
    pub fn clear_wakes(&self) {
        self.notify.pending.store(false, std::sync::atomic::Ordering::Release);
        for p in self.panes.values() {
            p.notify.pending.store(false, std::sync::atomic::Ordering::Release);
        }
    }

    /// Can this tab leave for another window? (The settings page belongs to its window.)
    pub fn can_detach(&self, ti: usize) -> bool {
        self.tabs.get(ti).is_some_and(|t| t.kind == TabKind::Terminal)
    }

    /// Lift a tab out with its panes still running. The window may be left with no tab at all;
    /// the caller then closes it.
    pub fn take_tab(&mut self, ti: usize) -> Option<Detached> {
        if !self.can_detach(ti) {
            return None;
        }
        let tab = self.tabs.remove(ti);
        let mut ids = Vec::new();
        tab.root.leaves(&mut ids);
        let panes: Vec<Pane> = ids.iter().filter_map(|id| self.panes.remove(id)).collect();
        self.drag_tab = None;
        self.pressed = Hit::None;
        self.hover = Hit::None;
        self.last_mouse_cell = None;
        if self.active > ti || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1).min(self.tabs.len().saturating_sub(1));
        }
        self.relayout();
        self.update_window_title();
        self.invalidate();
        Some(Detached { tab, panes })
    }

    /// Take in a tab from another window, as the tab at `at`, and show it.
    pub fn adopt_tab(&mut self, d: Detached, at: usize) {
        let Detached { mut tab, panes } = d;
        for mut p in panes {
            p.notify.hwnd.store(self.hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
            p.selection = None;
            p.sel_drag = SelDrag::None;
            p.hover = None;
            p.find = None;
            self.panes.insert(p.id, p);
        }
        tab.id = self.next_tab;
        self.next_tab += 1;
        let at = at.min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.active = at;
        self.drop_hint = None;
        self.relayout();
        self.process_events();
        self.update_window_title();
        self.invalidate();
    }

    /// Is this point (client coordinates) on the strip a dragged tab can be dropped on?
    pub fn over_tab_strip(&self, x: f32, y: f32) -> bool {
        let slack = 10.0 * self.scale();
        !self.fullscreen && x >= 0.0 && x < self.width && y >= -slack && y < self.titlebar_h() + slack
    }

    /// The tab position a drop at `x` lands on.
    pub fn drop_index(&self, x: f32) -> usize {
        let l = self.tab_layout();
        l.tabs.iter().position(|r| x < r.x + r.w / 2.0).unwrap_or(l.tabs.len())
    }

    pub fn close_pane(&mut self, id: PaneId) {
        let Some(ti) = self.tabs.iter().position(|t| t.root.contains(id)) else {
            self.panes.remove(&id);
            return;
        };
        self.panes.remove(&id); // drops the PTY, killing the process
        let tab = self.tabs.remove(ti);
        match tab.root.clone().remove(id) {
            None => {
                if self.tabs.is_empty() {
                    self.quit = true;
                    self.request_close_window();
                    return;
                }
                if self.active >= ti && self.active > 0 {
                    self.active -= 1;
                }
                self.active = self.active.min(self.tabs.len() - 1);
            }
            Some(root) => {
                let mut leaves = Vec::new();
                root.leaves(&mut leaves);
                let focus = if tab.focus == id { leaves.first().copied().unwrap_or(tab.focus) } else { tab.focus };
                let zoomed = tab.zoomed.filter(|z| *z != id);
                self.tabs.insert(ti, Tab { root, focus, zoomed, ..tab });
            }
        }
        self.relayout();
        self.update_window_title();
    }

    pub fn close_tab(&mut self, ti: usize) {
        if ti >= self.tabs.len() {
            return;
        }
        let mut ids = Vec::new();
        self.tabs[ti].root.leaves(&mut ids);
        if self.tabs.len() == 1 {
            self.quit = true;
            self.request_close_window();
            return;
        }
        for id in ids {
            self.panes.remove(&id);
        }
        self.tabs.remove(ti);
        if self.active > ti || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1).min(self.tabs.len() - 1);
        }
        self.relayout();
        self.update_window_title();
    }

    pub fn request_close_window(&self) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(self.hwnd),
                windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(1), // 1 = already confirmed
            );
        }
    }

    pub fn switch_tab(&mut self, i: usize) {
        if i < self.tabs.len() && i != self.active {
            self.active = i;
            self.overlay = Overlay::None;
            self.relayout();
            self.update_window_title();
        }
    }

    pub fn set_focus(&mut self, id: PaneId) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        if tab.focus == id || !tab.root.contains(id) {
            return;
        }
        let old = tab.focus;
        tab.focus = id;
        // Focus-reporting apps care.
        for (pid, on) in [(old, false), (id, true)] {
            if let Some(p) = self.panes.get(&pid) {
                if p.term.lock().unwrap().modes.focus_events {
                    p.write(if on { b"\x1b[I" } else { b"\x1b[O" });
                }
            }
        }
        self.update_window_title();
        self.invalidate();
    }

    pub fn tab_title(&self, i: usize) -> String {
        let t = &self.tabs[i];
        if t.kind == TabKind::Settings {
            return "Settings".into();
        }
        if let Some(c) = &t.custom_title {
            return c.clone();
        }
        self.panes.get(&t.focus).map(|p| p.title()).unwrap_or_default()
    }

    pub fn update_window_title(&self) {
        if self.tabs.is_empty() {
            return;
        }
        let t = self.tab_title(self.active);
        let w = crate::util::wide(if t.is_empty() { "wt-rs" } else { &t });
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(self.hwnd, windows::core::PCWSTR(w.as_ptr()));
        }
    }

    pub fn toast(&mut self, msg: &str) {
        self.toast = Some((msg.to_string(), Instant::now()));
        self.invalidate();
    }

    /// What to remember about the open tabs (see `session`).
    pub fn session(&self) -> crate::session::Session {
        let tabs = self
            .tabs
            .iter()
            .filter(|t| t.kind == TabKind::Terminal)
            .map(|t| {
                let pane = self.panes.get(&t.focus);
                let mut leaves = Vec::new();
                t.root.leaves(&mut leaves);
                crate::session::SessionTab {
                    profile: pane.map(|p| p.eff.profile.guid.clone()).unwrap_or_default(),
                    cwd: pane.and_then(|p| p.term.lock().unwrap().cwd.clone()),
                    title: t.custom_title.clone(),
                    color: t.color.map(|c| c.to_hex()),
                    layout: if leaves.len() > 1 { Some(self.session_node(&t.root)) } else { None },
                    focus: leaves.iter().position(|l| *l == t.focus).unwrap_or(0),
                }
            })
            .collect();
        crate::session::Session { tabs, active: self.active }
    }

    fn session_node(&self, n: &Node) -> crate::session::SessionNode {
        use crate::session::SessionNode;
        match n {
            Node::Leaf(id) => {
                let p = self.panes.get(id);
                SessionNode::Leaf {
                    profile: p.map(|p| p.eff.profile.guid.clone()).unwrap_or_default(),
                    cwd: p.and_then(|p| p.term.lock().unwrap().cwd.clone()),
                }
            }
            Node::Split { axis, ratio, a, b } => SessionNode::Split {
                axis: if *axis == Axis::Horizontal { "h" } else { "v" }.into(),
                ratio: *ratio,
                a: Box::new(self.session_node(a)),
                b: Box::new(self.session_node(b)),
            },
        }
    }

    /// Start the panes of a remembered layout (panes that cannot start are dropped).
    fn restore_node(&mut self, n: &crate::session::SessionNode, size: (usize, usize)) -> Option<Node> {
        use crate::session::SessionNode;
        match n {
            SessionNode::Leaf { profile, cwd } => {
                let prof = self.resolve_profile(if profile.is_empty() { None } else { Some(profile.as_str()) });
                let cwd = cwd.clone().filter(|c| std::path::Path::new(c).is_dir());
                self.spawn_pane(&prof, cwd, None, size).ok().map(Node::Leaf)
            }
            SessionNode::Split { axis, ratio, a, b } => {
                let horizontal = axis != "v";
                let child = if horizontal { (size.0, (size.1 / 2).max(10)) } else { ((size.0 / 2).max(4), size.1) };
                let na = self.restore_node(a, child);
                let nb = self.restore_node(b, child);
                match (na, nb) {
                    (Some(x), Some(y)) => Some(Node::Split {
                        axis: if horizontal { Axis::Horizontal } else { Axis::Vertical },
                        ratio: ratio.clamp(0.1, 0.9),
                        a: Box::new(x),
                        b: Box::new(y),
                    }),
                    (x, y) => x.or(y),
                }
            }
        }
    }

    /// Open the remembered tabs. Returns false if none could be started.
    pub fn restore_session(&mut self, s: &crate::session::Session) -> bool {
        let before = self.tabs.len();
        for st in &s.tabs {
            let n = self.tabs.len();
            let profile = if st.profile.is_empty() { None } else { Some(st.profile.as_str()) };
            // a directory that has since been deleted must not stop the tab from opening
            let cwd = st.cwd.clone().filter(|c| std::path::Path::new(c).is_dir());
            let size = self.initial_size();
            let root = st.layout.as_ref().and_then(|l| self.restore_node(l, size));
            match root {
                Some(root) => {
                    let mut leaves = Vec::new();
                    root.leaves(&mut leaves);
                    let focus = leaves.get(st.focus).or(leaves.first()).copied().unwrap_or(NO_PANE);
                    let color = None;
                    let tab = Tab {
                        id: self.next_tab,
                        root,
                        focus,
                        zoomed: None,
                        custom_title: None,
                        broadcast: false,
                        color,
                        kind: TabKind::Terminal,
                    };
                    self.next_tab += 1;
                    self.tabs.push(tab);
                }
                None => self.new_tab(profile, cwd, None),
            }
            if self.tabs.len() > n {
                let t = self.tabs.last_mut().unwrap();
                t.custom_title = st.title.clone();
                t.color = st.color.as_deref().and_then(wt_term::Rgb::from_hex);
            }
        }
        if self.tabs.len() > before {
            self.active = (before + s.active).min(self.tabs.len() - 1);
            self.relayout();
            self.update_window_title();
            true
        } else {
            false
        }
    }

    pub fn tab_panes(&self, ti: usize) -> Vec<PaneId> {
        let mut v = Vec::new();
        if let Some(t) = self.tabs.get(ti) {
            t.root.leaves(&mut v);
        }
        v
    }

    // ------------------------------------------------------------------ input helpers

    /// Send bytes to the focused pane (or every pane in a broadcast tab).
    pub fn send_input(&mut self, bytes: &[u8]) {
        self.last_input = Instant::now();
        self.blink_on = true;
        let Some(tab) = self.tabs.get(self.active) else { return };
        let ids: Vec<PaneId> = if tab.broadcast { self.tab_panes(self.active) } else { vec![tab.focus] };
        for id in ids {
            if let Some(p) = self.panes.get_mut(&id) {
                if id == self.tabs[self.active].focus {
                    p.clear_selection();
                }
                p.write(bytes);
                p.term.lock().unwrap().scroll_to_bottom();
            }
        }
        self.invalidate();
    }

    pub fn current_mods() -> Mods {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let down = |vk: VIRTUAL_KEY| unsafe { (GetKeyState(vk.0 as i32) as u16 & 0x8000) != 0 };
        Mods { shift: down(VK_SHIFT), ctrl: down(VK_CONTROL), alt: down(VK_MENU) }
    }

    // ------------------------------------------------------------------ actions

    pub fn run_cmd(&mut self, c: Cmd) {
        match c {
            Cmd::Act(a) => self.run_action(a),
            Cmd::SetScheme(name) => {
                let scheme = self.settings.scheme(&name);
                if let Some(p) = self.focus_pane_mut() {
                    p.eff.scheme = scheme.clone();
                    p.term.lock().unwrap().set_theme(theme_from_scheme(&scheme));
                }
                self.toast(&format!("Color scheme: {name}"));
            }
            Cmd::ReloadSettings => self.reload_settings(true),
            Cmd::SetKey { profile, key, raw } => self.set_setting(profile.as_deref(), &key, &raw),
            Cmd::AddProfile => self.add_profile_cmd(),
            Cmd::SchemeAction { op, name } => self.scheme_action(&op, &name),
            Cmd::DuplicateProfile(id) => self.duplicate_profile_cmd(&id),
            Cmd::DeleteProfile(id) => self.delete_profile_cmd(&id),
            Cmd::ResetShortcuts => self.reset_shortcuts_cmd(),
            Cmd::CheckUpdates => self.toast(crate::update::start(self.hwnd)),
            Cmd::About => {
                self.toast(&format!("wt-rs {} - a terminal written in Rust, with its own console host", env!("CARGO_PKG_VERSION")))
            }
            Cmd::ToggleDefaultTerminal => {
                let msg = crate::defterm::toggle();
                self.toast(&msg);
            }
            Cmd::CloseWindowNow => {
                self.quit = true;
                self.request_close_window();
            }
            Cmd::CloseTabAt(i) => self.close_tab(i),
            Cmd::MigrateAsk => match wt_config::migrate::plan_from(None) {
                Ok((source, plan)) => {
                    self.overlay = Overlay::Confirm {
                        message: format!("Bring over {} from {}? Your settings.json is kept as a copy.", plan.summary(), source.label),
                        yes: Cmd::MigrateNow,
                    };
                    self.invalidate();
                }
                Err(e) => self.toast(&e),
            },
            Cmd::MigrateNow => {
                match wt_config::migrate::plan_from(None).and_then(|(_, plan)| wt_config::migrate::apply(&plan).map(|_| plan)) {
                    Ok(plan) => {
                        self.reload_settings(false);
                        let extra = if plan.notes.is_empty() {
                            String::new()
                        } else {
                            format!(" {} notes are in migration-report.txt.", plan.notes.len())
                        };
                        self.toast(&format!("Brought over {}.{extra}", plan.summary()));
                    }
                    Err(e) => self.toast(&format!("Nothing was changed: {e}")),
                }
            }
            Cmd::MoveTabToNewWindow(i) => {
                if self.tabs.len() > 1 {
                    if let Some(d) = self.take_tab(i) {
                        crate::wnd::open_detached(d, self.hwnd);
                    }
                }
            }
            Cmd::CloseOthersExcept(keep) => {
                let ids: Vec<PaneId> = (0..self.tabs.len()).filter(|i| *i != keep).flat_map(|i| self.tab_panes(i)).collect();
                for id in ids {
                    self.panes.remove(&id);
                }
                if keep < self.tabs.len() {
                    let t = self.tabs.remove(keep);
                    self.tabs = vec![t];
                    self.active = 0;
                }
                self.relayout();
                self.update_window_title();
            }
            Cmd::RenameTabAt(i) => {
                if i < self.tabs.len() {
                    let cur = self.tab_title(i);
                    self.overlay = Overlay::Rename { text: cur, tab: i };
                    self.invalidate();
                }
            }
            Cmd::TabColorMenu(i) => {
                if i < self.tabs.len() {
                    let mut items: Vec<(String, Cmd)> = vec![("Automatic (from the colour scheme)".into(), Cmd::SetTabColor(i, None))];
                    for (name, hex) in TAB_COLORS {
                        items.push(((*name).to_string(), Cmd::SetTabColor(i, wt_term::Rgb::from_hex(hex))));
                    }
                    self.overlay =
                        Overlay::List { title: "Tab colour".into(), query: String::new(), show_input: false, items, sel: 0, anchor: None };
                    self.invalidate();
                }
            }
            Cmd::SetTabColor(i, c) => {
                if let Some(t) = self.tabs.get_mut(i) {
                    t.color = c;
                    self.invalidate();
                }
            }
            Cmd::DuplicateTabAt(i) => {
                if let Some(t) = self.tabs.get(i) {
                    let prof = self.panes.get(&t.focus).map(|p| p.eff.profile.guid.clone());
                    let cwd = self.panes.get(&t.focus).and_then(|p| p.term.lock().unwrap().cwd.clone());
                    self.new_tab(prof.as_deref(), cwd, None);
                }
            }
            Cmd::PasteConfirmed(text) => self.paste_text(&text, true),
        }
    }

    pub fn run_action(&mut self, a: Action) {
        use Action::*;
        match a {
            NewTab { profile } => self.new_tab(profile.as_deref(), None, None),
            NewWindow => crate::wnd::spawn_new_window(self.focus_cwd()),
            DuplicateTab => self.run_cmd(Cmd::DuplicateTabAt(self.active)),
            CloseTab => {
                if self.settings.confirm_close_all_tabs && self.tab_panes(self.active).len() > 1 {
                    self.overlay =
                        Overlay::Confirm { message: "Close this tab and all of its panes?".into(), yes: Cmd::CloseTabAt(self.active) };
                    self.invalidate();
                } else {
                    self.close_tab(self.active)
                }
            }
            ClosePane => {
                if let Some(id) = self.focus_pane_id() {
                    self.close_pane(id)
                }
            }
            CloseOtherTabs => {
                self.overlay = Overlay::Confirm { message: "Close all other tabs?".into(), yes: Cmd::CloseOthersExcept(self.active) };
                self.invalidate();
            }
            NextTab => {
                if !self.tabs.is_empty() {
                    self.switch_tab((self.active + 1) % self.tabs.len())
                }
            }
            PrevTab => {
                if !self.tabs.is_empty() {
                    self.switch_tab((self.active + self.tabs.len() - 1) % self.tabs.len())
                }
            }
            SwitchToTab(i) => self.switch_tab(i),
            SplitPane { direction, profile } => self.split(direction, profile.as_deref(), None),
            MoveFocus(d) => {
                let Some(from) = self.focus_pane_id() else { return };
                let target = match d {
                    Direction::Previous | Direction::Next => {
                        let leaves = self.tab_panes(self.active);
                        let i = leaves.iter().position(|x| *x == from).unwrap_or(0);
                        let n = leaves.len();
                        Some(leaves[if d == Direction::Next { (i + 1) % n } else { (i + n - 1) % n }])
                    }
                    _ => neighbor(&self.rects, from, d),
                };
                if let Some(t) = target {
                    self.set_focus(t);
                }
            }
            ResizePane(d) => {
                if let Some(id) = self.focus_pane_id() {
                    let tab = &mut self.tabs[self.active];
                    if tab.root.resize(id, d, 0.05) {
                        self.relayout();
                    }
                }
            }
            SwapPane(d) => {
                if let Some(from) = self.focus_pane_id() {
                    if let Some(to) = neighbor(&self.rects, from, d) {
                        self.tabs[self.active].root.swap(from, to);
                        self.relayout();
                    }
                }
            }
            TogglePaneZoom => {
                let tab = &mut self.tabs[self.active];
                tab.zoomed = if tab.zoomed.is_some() { None } else { Some(tab.focus) };
                self.relayout();
            }
            ToggleBroadcast => {
                let on = {
                    let tab = &mut self.tabs[self.active];
                    tab.broadcast = !tab.broadcast;
                    tab.broadcast
                };
                self.toast(if on { "Broadcasting input to all panes in this tab" } else { "Broadcast input off" });
            }
            ToggleFullscreen => crate::wnd::toggle_fullscreen(self),
            Copy => self.copy_selection(),
            Paste => self.paste(),
            SelectAll => {
                if let Some(p) = self.focus_pane_mut() {
                    let (lo, hi) = p.term.lock().unwrap().id_range();
                    let cols = p.cols;
                    let mut s = Selection::new(Point { row: lo, col: 0 }, SelMode::Cells);
                    s.head = Point { row: hi.saturating_sub(1), col: cols.saturating_sub(1) };
                    p.selection = Some(s);
                }
                self.invalidate();
            }
            Find => {
                if let Some(p) = self.focus_pane_mut() {
                    if p.find.is_none() {
                        p.find = Some(FindState {
                            query: String::new(),
                            case_sensitive: false,
                            matches: vec![],
                            current: None,
                            computed_gen: 0,
                        });
                    }
                }
                self.overlay = Overlay::Find;
                self.invalidate();
            }
            FindNext => self.find_step(true),
            FindPrev => self.find_step(false),
            ScrollLines(n) => {
                if let Some(p) = self.focus_pane() {
                    p.term.lock().unwrap().scroll_view(-n as isize);
                }
                self.invalidate();
            }
            ScrollPage(d) => {
                if let Some(p) = self.focus_pane() {
                    let rows = p.rows as isize;
                    p.term.lock().unwrap().scroll_view(-(d as isize) * (rows - 1).max(1));
                }
                self.invalidate();
            }
            ScrollToTop => {
                if let Some(p) = self.focus_pane() {
                    p.term.lock().unwrap().scroll_view(isize::MAX / 2);
                }
                self.invalidate();
            }
            ScrollToBottom => {
                if let Some(p) = self.focus_pane() {
                    p.term.lock().unwrap().scroll_to_bottom();
                }
                self.invalidate();
            }
            ScrollToMark(d) => self.scroll_to_mark(d == Direction::Next),
            ClearBuffer => {
                if let Some(p) = self.focus_pane_mut() {
                    p.clear_selection();
                    let mut t = p.term.lock().unwrap();
                    t.advance(b"\x1b[3J\x1b[2J\x1b[H");
                }
                self.invalidate();
            }
            ResetTerminal => {
                if let Some(p) = self.focus_pane() {
                    p.term.lock().unwrap().full_reset();
                }
                self.invalidate();
            }
            ZoomIn => self.set_zoom(self.zoom_pt + 1.0),
            ZoomOut => self.set_zoom(self.zoom_pt - 1.0),
            ResetZoom => self.set_zoom(0.0),
            OpenSettings => crate::wnd::open_settings_file(self.hwnd),
            SettingsMenu => self.open_settings_tab(),
            CommandPalette => self.open_palette(),
            RenameTab => self.run_cmd(Cmd::RenameTabAt(self.active)),
            TabColor => self.run_cmd(Cmd::TabColorMenu(self.active)),
            SendInput(s) => self.send_input(s.as_bytes()),
            Quit => {
                self.quit = false;
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(self.hwnd),
                        windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
            }
            Unbound => {}
        }
    }

    pub fn set_zoom(&mut self, z: f32) {
        self.zoom_pt = z.clamp(-8.0, 40.0);
        let spec = font_spec(&self.settings, self.zoom_pt);
        if self.renderer.set_font(&spec).is_ok() {
            self.relayout();
        }
    }

    pub fn copy_selection(&mut self) {
        let text = self.focus_pane().and_then(|p| p.selection_text());
        if let Some(mut t) = text {
            if self.settings.trim_block_selection {
                t = t.lines().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n");
            }
            if clipboard::set_text(self.hwnd, &t) {
                self.toast("Copied");
            }
        }
    }

    pub fn paste(&mut self) {
        if let Some(t) = clipboard::get_text(self.hwnd) {
            self.paste_text(&t, false);
        }
    }

    pub fn paste_text(&mut self, text: &str, confirmed: bool) {
        if text.is_empty() {
            return;
        }
        let bracketed = self.focus_pane().is_some_and(|p| p.term.lock().unwrap().modes.bracketed_paste);
        let multiline = text.contains('\n') || text.contains('\r');
        if !confirmed && multiline && !bracketed && self.settings.warn_about_multi_line_paste {
            let n = text.lines().count();
            self.overlay = Overlay::Confirm {
                message: format!("Paste {n} lines into the terminal?  (Enter = paste, Esc = cancel)"),
                yes: Cmd::PasteConfirmed(text.to_string()),
            };
            self.invalidate();
            return;
        }
        let bytes = prepare_paste(text, bracketed, self.settings.remove_trailing_whitespace_on_paste);
        self.send_input(&bytes);
    }

    fn find_step(&mut self, forward: bool) {
        let mut target: Option<(PaneId, u64)> = None;
        if let Some(p) = self.focus_pane_mut() {
            p.refresh_find();
            if let Some(f) = p.find.as_mut() {
                if f.matches.is_empty() {
                    return;
                }
                let n = f.matches.len();
                let cur = f.current.unwrap_or(if forward { n - 1 } else { 0 });
                let next = if forward { (cur + 1) % n } else { (cur + n - 1) % n };
                f.current = Some(next);
                target = Some((p.id, f.matches[next].row));
            }
        }
        if let Some((id, row)) = target {
            if let Some(p) = self.panes.get(&id) {
                p.term.lock().unwrap().scroll_to_row_id(row);
            }
        }
        self.invalidate();
    }

    fn scroll_to_mark(&mut self, forward: bool) {
        let Some(p) = self.focus_pane() else { return };
        let mut t = p.term.lock().unwrap();
        let g = t.grid();
        let cur_id = g.base + (g.screen_top() as u64).saturating_sub(t.display_offset.min(g.scrollback_len()) as u64);
        let prompts: Vec<u64> = t.marks.iter().filter(|m| m.kind == MarkKind::PromptStart).map(|m| m.row).collect();
        let target = if forward {
            prompts.iter().copied().find(|r| *r > cur_id + 1)
        } else {
            prompts.iter().rev().copied().find(|r| *r + 1 < cur_id + 1 && *r < cur_id)
        };
        match target {
            Some(r) => t.scroll_to_row_id(r),
            None => {
                if forward {
                    t.scroll_to_bottom()
                }
            }
        }
        drop(t);
        self.invalidate();
    }

    // ------------------------------------------------------------------ palette

    pub fn open_palette(&mut self) {
        use Action::*;
        let mut items: Vec<(String, Cmd)> = Vec::new();
        let a = |s: &str, act: Action| (s.to_string(), Cmd::Act(act));
        items.push(a("New tab", NewTab { profile: None }));
        for p in self.settings.profiles.iter().filter(|p| !p.hidden) {
            items.push((format!("New tab: {}", p.name), Cmd::Act(NewTab { profile: Some(p.guid.clone()) })));
        }
        items.push(a("Split pane (auto)", SplitPane { direction: SplitDirection::Auto, profile: None }));
        items.push(a("Split pane right", SplitPane { direction: SplitDirection::Right, profile: None }));
        items.push(a("Split pane down", SplitPane { direction: SplitDirection::Down, profile: None }));
        for p in self.settings.profiles.iter().filter(|p| !p.hidden) {
            items.push((
                format!("Split pane: {}", p.name),
                Cmd::Act(SplitPane { direction: SplitDirection::Auto, profile: Some(p.guid.clone()) }),
            ));
        }
        items.push(a("Close pane", ClosePane));
        items.push(a("Close tab", CloseTab));
        items.push(a("Close other tabs", CloseOtherTabs));
        items.push(a("Duplicate tab", DuplicateTab));
        items.push(a("Rename tab", RenameTab));
        items.push(a("Set tab colour", TabColor));
        items.push(a("New window", NewWindow));
        items.push(a("Toggle pane zoom", TogglePaneZoom));
        items.push(a("Toggle broadcast input to all panes", ToggleBroadcast));
        items.push(a("Toggle fullscreen", ToggleFullscreen));
        items.push(a("Swap pane left", SwapPane(Direction::Left)));
        items.push(a("Swap pane right", SwapPane(Direction::Right)));
        items.push(a("Swap pane up", SwapPane(Direction::Up)));
        items.push(a("Swap pane down", SwapPane(Direction::Down)));
        items.push(a("Find", Find));
        items.push(a("Copy", Copy));
        items.push(a("Paste", Paste));
        items.push(a("Select all", SelectAll));
        items.push(a("Clear buffer", ClearBuffer));
        items.push(a("Reset terminal", ResetTerminal));
        items.push(a("Scroll to previous prompt", ScrollToMark(Direction::Previous)));
        items.push(a("Scroll to next prompt", ScrollToMark(Direction::Next)));
        items.push(a("Increase font size", ZoomIn));
        items.push(a("Decrease font size", ZoomOut));
        items.push(a("Reset font size", ResetZoom));
        items.push(a("Open settings file", OpenSettings));
        items.push(a("Settings", SettingsMenu));
        items.push(("Check for updates".into(), Cmd::CheckUpdates));
        items.push(("Reload settings".into(), Cmd::ReloadSettings));
        for s in &self.settings.schemes {
            items.push((format!("Color scheme: {}", s.name), Cmd::SetScheme(s.name.clone())));
        }
        items.push(a("Quit", Quit));
        self.overlay =
            Overlay::List { title: "Command palette".into(), query: String::new(), show_input: true, items, sel: 0, anchor: None };
        self.invalidate();
    }

    /// The new-tab dropdown: profiles (with their shortcuts), then Settings, Command palette and About.
    pub fn open_profile_menu(&mut self) {
        use crate::menu::{profile_icon, MenuIcon, MenuItem};
        let hues = self.chrome().hues;
        let mut items: Vec<MenuItem> = Vec::new();
        for (n, p) in self.settings.profiles.iter().filter(|p| !p.hidden).enumerate() {
            let hint = self.shortcut_for(&Action::NewTab { profile: Some(format!("#{}", n + 1)) });
            let hue = hues[n % hues.len()];
            items.push(
                MenuItem::new(p.name.clone(), profile_icon(p, hue), Cmd::Act(Action::NewTab { profile: Some(p.guid.clone()) })).hint(hint),
            );
        }
        items.push(MenuItem::separator());
        items.push(
            MenuItem::new("Settings", MenuIcon::Glyph("\u{E713}"), Cmd::Act(Action::SettingsMenu))
                .hint(self.shortcut_for(&Action::SettingsMenu)),
        );
        items.push(
            MenuItem::new("Command palette", MenuIcon::Glyph("\u{E721}"), Cmd::Act(Action::CommandPalette))
                .hint(self.shortcut_for(&Action::CommandPalette)),
        );
        items.push(MenuItem::new("Check for updates", MenuIcon::Glyph("\u{E895}"), Cmd::CheckUpdates));
        items.push(MenuItem::new("About", MenuIcon::Glyph("\u{E946}"), Cmd::About));
        let anchor = self.tab_layout().dropdown;
        self.open_menu(items, anchor);
    }

    /// The tab context menu.
    pub fn open_tab_menu(&mut self, ti: usize, anchor: Rect) {
        use crate::menu::{MenuIcon, MenuItem};
        let sc = |a: Action| self.shortcut_for(&a);
        let items = vec![
            MenuItem::new("Rename tab", MenuIcon::Glyph("\u{E8AC}"), Cmd::RenameTabAt(ti)).hint(sc(Action::RenameTab)),
            MenuItem::new("Tab colour", MenuIcon::Glyph("\u{E790}"), Cmd::TabColorMenu(ti)).hint(sc(Action::TabColor)),
            MenuItem::new("Duplicate tab", MenuIcon::Glyph("\u{E8C8}"), Cmd::DuplicateTabAt(ti)).hint(sc(Action::DuplicateTab)),
            MenuItem::new("Move to new window", MenuIcon::Glyph("\u{E8A7}"), Cmd::MoveTabToNewWindow(ti)),
            MenuItem::separator(),
            MenuItem::new("Close tab", MenuIcon::Glyph("\u{E711}"), Cmd::CloseTabAt(ti)),
            MenuItem::new("Close other tabs", MenuIcon::Glyph("\u{E8BB}"), Cmd::CloseOthersExcept(ti)),
        ];
        self.open_menu(items, anchor);
    }

    // ------------------------------------------------------------------ settings reload

    pub fn poll_settings(&mut self) {
        let m = std::fs::metadata(Settings::settings_path()).and_then(|m| m.modified()).ok();
        if m.is_some() && m != self.settings_mtime {
            self.settings_mtime = m;
            self.reload_settings(false);
        }
    }

    pub fn reload_settings(&mut self, announce: bool) {
        let (new, warnings) = Settings::load();
        self.settings_mtime = std::fs::metadata(Settings::settings_path()).and_then(|m| m.modified()).ok();
        if let Some(w) = warnings.first() {
            self.toast(w);
            return;
        }
        let (was_translucent, was_gpu, was_backdrop) = (self.is_translucent(), self.settings.render_gpu, self.settings.backdrop_kind());
        self.settings = new;
        crate::wnd::set_blink_timer(self.hwnd, self.settings.cursor_blink_rate);
        wt_conpty::set_reload_environment(self.settings.reload_environment_variables);
        self.bindings = build_bindings(&self.settings);
        let spec = font_spec(&self.settings, self.zoom_pt);
        let _ = self.renderer.set_font(&spec);
        let ids: Vec<PaneId> = self.panes.keys().copied().collect();
        for id in ids {
            let guid = self.panes[&id].eff.profile.guid.clone();
            let prof = self.settings.profile(&guid).cloned().unwrap_or_else(|| self.panes[&id].eff.profile.clone());
            let eff = self.settings.effective(&prof);
            if let Some(p) = self.panes.get_mut(&id) {
                let mut t = p.term.lock().unwrap();
                t.set_theme(theme_from_scheme(&eff.scheme));
                t.set_default_cursor(cursor_from_config(eff.cursor_shape), eff.cursor_blink);
                t.set_max_scrollback(eff.history_size);
                drop(t);
                p.eff = eff;
            }
        }
        // the render target's alpha mode, the GPU/software choice and the DWM backdrop follow the settings:
        // rebuild the target only when one of them changed (not on every slider tick)
        if was_translucent != self.is_translucent() || was_gpu != self.settings.render_gpu || was_backdrop != self.settings.backdrop_kind()
        {
            self.release_target();
        }
        self.relayout();
        if announce {
            self.toast("Settings reloaded");
        }
    }

    // ------------------------------------------------------------------ wake-up processing

    /// Handle side effects raised by terminals (bell, title, clipboard, notifications).
    pub fn process_events(&mut self) {
        let mut title_dirty = false;
        let mut toasts: Vec<String> = Vec::new();
        let mut clip: Option<Vec<u8>> = None;
        let mut bell = false;
        let focus_id = self.focus_pane_id();
        for (id, p) in self.panes.iter_mut() {
            let mut t = p.term.lock().unwrap();
            if t.title_changed {
                t.title_changed = false;
                title_dirty = true;
            }
            if t.bell {
                t.bell = false;
                bell = true;
                p.bell = Some(*id) != focus_id || p.bell;
            }
            if let Some(c) = t.clipboard_set.take() {
                clip = Some(c);
            }
            if let Some((title, body)) = t.notification.take() {
                toasts.push(if title.is_empty() { body } else { format!("{title}: {body}") });
            }
        }
        if bell {
            self.ring_bell();
        }
        if let Some(c) = clip {
            if let Ok(s) = String::from_utf8(c) {
                clipboard::set_text(self.hwnd, &s);
            }
        }
        for t in toasts {
            self.toast(&t);
            crate::wnd::flash_if_inactive(self);
        }
        if title_dirty {
            self.update_window_title();
        }
        // Keep the find results fresh.
        if let Some(p) = self.focus_pane_mut() {
            p.refresh_find();
        }
    }

    fn ring_bell(&mut self) {
        let style = self.settings.bell_style.clone();
        if style == "none" {
            return;
        }
        if style == "audible" || style == "all" {
            unsafe {
                let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(windows::Win32::UI::WindowsAndMessaging::MB_OK);
            }
        }
        if style == "window" || style == "taskbar" || style == "all" {
            crate::wnd::flash_if_inactive(self);
        }
    }

    pub fn on_pane_exit(&mut self, id: PaneId, code: u32) {
        if let Some(path) = self.handoff_dump.clone() {
            if let Some(p) = self.panes.get(&id) {
                let t = p.term.lock().unwrap();
                let mut s = String::new();
                for y in 0..t.rows {
                    let r = t.view_row(y);
                    s.push_str(t.row_text(&r, 0, r.cells.len() - 1).trim_end());
                    s.push('\n');
                }
                s.push_str(&format!("[exit {code}]\n"));
                let _ = std::fs::write(path, s);
            }
            unsafe { windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0) };
            return;
        }
        let mode = self.panes.get(&id).map(|p| p.eff.profile.close_on_exit.clone()).unwrap_or_default();
        let close = match mode.as_str() {
            "always" => true,
            "never" => false,
            _ => code == 0,
        };
        if close {
            self.close_pane(id);
        } else if let Some(p) = self.panes.get_mut(&id) {
            p.exited = Some(code);
            let msg = format!("\r\n\x1b[2m[process exited with code {code} — press any key to close this pane]\x1b[0m\r\n");
            p.term.lock().unwrap().advance(msg.as_bytes());
            self.invalidate();
        }
    }

    /// How long a notification stays, from the settings.
    pub fn toast_ms(&self) -> u64 {
        (self.settings.notification_time.clamp(0.5, 30.0) * 1000.0) as u64
    }

    pub fn expire_toast(&mut self) -> bool {
        if let Some((_, t)) = &self.toast {
            if t.elapsed() > Duration::from_millis(self.toast_ms()) {
                self.toast = None;
                return true;
            }
        }
        false
    }
}
