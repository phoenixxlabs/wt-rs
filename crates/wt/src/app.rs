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

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct Tab {
    #[allow(dead_code)]
    pub id: u32,
    pub root: Node,
    pub focus: PaneId,
    pub zoomed: Option<PaneId>,
    pub custom_title: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TabKind {
    Terminal,
    Settings,
}

/// The pane id a settings tab carries; it is never in `App::panes`.
pub const NO_PANE: PaneId = u32::MAX;

#[derive(Clone, Debug)]
pub enum GroupAction {
    Menu,
    Create,
    AddTabs,
    Add(u32),
    Join(Option<String>),
    Rename,
    NewTab,
    Ungroup,
    Visit,
}

#[derive(Clone, Debug)]
pub enum NameTarget {
    Session,
    Tab,
    Group(String),
}

#[derive(Clone, Debug)]
pub enum Cmd {
    Act(Action),
    SetScheme(String),
    ReloadSettings,
    CloseWindowNow,
    KeepRunning,
    ConfirmKeepRunning,
    Recovery(crate::recovery::Action),
    ConfirmRecovery(String, crate::recovery::Action),
    CloseTabAt(usize),
    MoveTabToNewWindow(usize),
    ChoosePosition(u32, bool),
    PlaceBefore(u32, bool, Option<u32>),
    /// Look at what Windows Terminal has and ask before bringing it over.
    MigrateAsk,
    MigrateNow,
    CloseOthersExcept(u32),
    CloseSelected(u32),
    CloseBatch(Vec<(u32, Vec<PaneId>)>),
    RenameTabAt(usize),
    Group(u32, GroupAction),
    ResetTitle(u32),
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
    DetectShells,
    ProfilesMenu,
    GroupsMenu,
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
    InlineEdit(crate::groups::InlineEdit),
    Sessions(Box<crate::sessions_ui::Panel>),
    None,
    Layout {
        sel: usize,
        opened: Option<Instant>,
    },
    Find,
    Rename {
        selected: bool,
        text: String,
        tab: u32,
        target: NameTarget,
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
        profiles: Option<crate::menu::ProfileFlyout>,
        tab: Option<u32>,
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
    GroupHeader(usize),
    NewTab,
    Dropdown,
    Groups,
    Layout,
    Min,
    Max,
    Close,
    RailGrip,
    Caption,
}

pub struct TabLayout {
    pub first_slot: usize,
    pub slot_count: usize,
    pub headers: Vec<(usize, Rect)>,
    pub tabs: Vec<Rect>,
    pub closes: Vec<Rect>,
    pub plus: Rect,
    pub dropdown: Rect,
    pub min: Rect,
    pub max: Rect,
    pub close: Rect,
}

#[derive(Clone, Copy)]
pub struct TabDrag {
    pub id: u32,
    pub group: bool,
    pub target: Option<GroupDrop>,
    pub moved: bool,
    pub ctrl_click: Option<bool>,
    pub first_visible: Option<usize>,
    pub start: (f32, f32),
    pub slot: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GroupDrop {
    New,
    Remove,
    On(u32),
}

pub struct App {
    pub folded: std::collections::HashSet<String>,
    pub pending_fold: Option<(u32, Instant)>,
    pub marked: std::collections::BTreeSet<u32>,
    pub hwnd: HWND,
    pub settings: Settings,
    pub recovery: crate::recovery::Recovery,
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
    pub tab_hint: Option<(usize, Instant, bool)>,
    pub pressed: Hit,
    pub rects: Vec<(PaneId, Rect)>,
    pub dividers: Vec<Divider>,
    pub rail_drag: Option<crate::bar::RailDrag>,
    pub sizing_window: bool,
    pub drag_divider: Option<Divider>,
    pub drag_tab: Option<TabDrag>,
    /// Set while a tab is dragged far enough off the strip: the window procedure lifts it out.
    pub tear_request: Option<usize>,
    /// Where a tab dragged over this window would land (drawn as a marker in the strip).
    pub drop_hint: Option<usize>,
    /// Fullscreen remembers the placement and style it came from.
    pub saved_placement: Option<windows::Win32::UI::WindowsAndMessaging::WINDOWPLACEMENT>,
    pub saved_style: isize,
    pub animation_timer: bool,
    pub blink_on: bool,
    pub focused: bool,
    pub zoom_pt: f32,
    pub toast: Option<(String, Instant)>,
    shell_scan: Option<std::sync::mpsc::Receiver<Vec<Profile>>>,
    last_scan: Instant,
    announce_scan: bool,
    pub watch: Option<crate::watch::Watch>,
    pub claude_watch: Option<crate::watch::Watch>,
    pub settings_mtime: Option<SystemTime>,
    pub settings_ui: crate::settings_page::SettingsUi,
    /// Test hook: write the first handed-off session's screen here when it ends, then quit.
    pub handoff_dump: Option<std::path::PathBuf>,
    /// Frame-rate readout state (see `Settings::show_fps`).
    pub output_since: Option<Instant>,
    pub last_frame: Option<Instant>,
    pub fps: std::cell::Cell<(u32, u32, Instant)>, // (frames this window, last fps, window start)
    pub swallow_char: bool,
    pub high_surrogate: Option<u16>,
    pub wheel: crate::events::Wheel,
    pub zoom_wheel: i32,
    pub menu_wheel: i32,
    pub tab_wheel: i32,
    pub layout_click: Option<MouseButton>,
    pub ctrl_down: bool,
    pub last_input: Instant,
    pub mouse_pos: (f32, f32),
    pub mouse_buttons_down: u8,
    pub pending_click: Option<(PaneId, usize, usize, Mods, MouseEncoding)>,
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
            recovery: Default::default(),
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
            tab_hint: None,
            pressed: Hit::None,
            rects: Vec::new(),
            dividers: Vec::new(),
            rail_drag: None,
            sizing_window: false,
            drag_divider: None,
            marked: Default::default(),
            folded: Default::default(),
            pending_fold: None,
            drag_tab: None,
            tear_request: None,
            drop_hint: None,
            saved_placement: None,
            saved_style: 0,
            animation_timer: false,
            blink_on: true,
            focused: true,
            zoom_pt: 0.0,
            toast: None,
            shell_scan: None,
            last_scan: Instant::now(),
            announce_scan: false,
            watch: None,
            claude_watch: None,
            settings_mtime: mtime,
            settings_ui: Default::default(),
            handoff_dump: None,
            output_since: None,
            last_frame: None,
            fps: std::cell::Cell::new((0, 0, Instant::now())),
            swallow_char: false,
            high_surrogate: None,
            wheel: Default::default(),
            zoom_wheel: 0,
            menu_wheel: 0,
            tab_wheel: 0,
            layout_click: None,
            ctrl_down: false,
            last_input: Instant::now(),
            mouse_pos: (0.0, 0.0),
            mouse_buttons_down: 0,
            pending_click: None,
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

    pub fn tab_edge(&self) -> &str {
        match self.settings.tab_position.as_str() {
            edge @ ("left" | "right" | "bottom") if !self.fullscreen && !self.tabs_hidden() => edge,
            _ => "top",
        }
    }

    pub fn vertical_tabs(&self) -> bool {
        matches!(self.tab_edge(), "left" | "right")
    }

    /// Top tabs can share the caption or use a dedicated row below it.
    pub fn separate_tab_row(&self) -> bool {
        self.tab_edge() == "top" && !self.settings.show_tabs_in_titlebar && !self.tabs_hidden() && !self.fullscreen
    }

    pub fn tab_row_h(&self) -> f32 {
        (36.0 * self.scale()).round()
    }

    pub(crate) fn header_height(&self) -> f32 {
        if self.fullscreen || self.tabs_hidden() || self.vertical_tabs() || !self.tabs.iter().any(|t| t.group.is_some()) {
            0.
        } else {
            (25. * self.scale()).round()
        }
    }
    pub fn titlebar_h(&self) -> f32 {
        self.caption_h()
            + if self.tab_edge() == "top" { self.header_height() } else { 0. }
            + if self.separate_tab_row() { self.tab_row_h() } else { 0.0 }
    }

    pub fn content_rect(&self) -> Rect {
        let tb = self.titlebar_h();
        let side = if self.vertical_tabs() { self.rail_width() } else { 0. };
        let bottom = if self.tab_edge() == "bottom" { self.tab_row_h() + self.header_height() } else { 0. };
        Rect::new(if self.tab_edge() == "left" { side } else { 0. }, tb, self.width - side, (self.height - tb - bottom).max(1.))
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
        let bottom = self.tab_edge() == "bottom";
        let extra = self.header_height();
        let separate = bottom || self.separate_tab_row();
        let (row_y, tb) = if bottom {
            (self.height - self.tab_row_h() - extra, self.tab_row_h())
        } else if separate {
            (cap, self.tab_row_h())
        } else {
            (0.0, cap)
        };
        let btn_w = (46.0 * s).round();
        let close = Rect::new(self.width - btn_w, 0.0, btn_w, cap);
        let max = Rect::new(close.x - btn_w, 0.0, btn_w, cap);
        let min = Rect::new(max.x - btn_w, 0.0, btn_w, cap);
        let left = (8.0 * s).round();
        let plus_w = (36.0 * s).round();
        let dd_w = (28.0 * s).round();
        // A closed category occupies one slot, even if it contains the active shell.
        let slots: Vec<_> =
            (0..self.tabs.len()).filter(|&i| i == 0 || !self.folded_at(i) || self.tabs[i].group != self.tabs[i - 1].group).collect();
        let focus = match &self.overlay {
            Overlay::InlineEdit(e) if e.panel.is_none() => self.tabs.iter().position(|t| t.id == e.id).unwrap_or(self.active),
            _ => self.active,
        };
        let active = slots.partition_point(|&i| i <= focus).saturating_sub(1);
        if self.vertical_tabs() {
            let rail = self.rail_width();
            let x = if self.tab_edge() == "left" { 0. } else { self.width - rail };
            let h = self.tab_row_h();
            let plus = Rect::new(x + left, cap, plus_w, h);
            let dropdown = Rect::new(plus.x + plus_w, cap, dd_w, h);
            let count = (((self.height - cap - h) / h).floor() as usize).max(1);
            // Count category headings as rows. Repeat the heading if we scroll
            // into the middle of a long group, keeping the active terminal visible.
            let heading = |i: usize| self.tabs[i].group.is_some() && !self.folded_at(i);
            let mut first = active;
            let mut used = 1 + usize::from(slots.get(first).is_some_and(|&i| heading(i)));
            while first > 0 {
                let prev = slots[first - 1];
                used += 1 + usize::from(heading(prev) && self.tabs[prev].group != self.tabs[slots[first]].group);
                if used > count {
                    break;
                }
                first -= 1;
            }
            if let Some(start) = self.drag_tab.and_then(|d| d.first_visible) {
                first = start.min(slots.len().saturating_sub(1));
            }
            let mut tabs = vec![Rect::new(0., 0., 0., 0.); self.tabs.len()];
            let mut closes = tabs.clone();
            let mut headers = Vec::new();
            let mut row = 0;
            for (pos, &i) in slots.iter().enumerate().skip(first) {
                if row >= count {
                    break;
                }
                let grouped = self.tabs[i].group.is_some();
                if grouped
                    && (pos == first || self.tabs[slots[pos - 1]].group != self.tabs[i].group)
                    && (count > 1
                        || self.folded_at(i)
                        || matches!(&self.overlay, Overlay::InlineEdit(e) if matches!(e.target,NameTarget::Group(_))))
                {
                    headers.push((i, Rect::new(x + left, cap + h * (row + 1) as f32, rail - 2. * left, h - 2. * s)));
                    row += 1;
                }
                if self.folded_at(i) || row >= count {
                    continue;
                }
                let indent = if grouped && rail > 118. * s {
                    16. * s
                } else if grouped {
                    7. * s
                } else {
                    0.
                };
                let r = Rect::new(x + left + indent, cap + h * (row + 1) as f32, rail - 2. * left - indent, h - 2. * s);
                row += 1;
                tabs[i] = r;
                closes[i] = Rect::new(r.x + r.w - 26. * s, r.y + (r.h - 20. * s) / 2., 20. * s, 20. * s);
            }
            return TabLayout { first_slot: first, slot_count: slots.len(), headers, tabs, closes, plus, dropdown, min, max, close };
        }
        let drag_min = (48.0 * s).round();
        let right_edge = if separate { self.width - (8.0 * s).round() } else { self.groups_button().x };
        let avail = (right_edge - left - plus_w - dd_w - if separate { 0.0 } else { drag_min }).max(60.0 * s);
        let count = ((avail / (60. * s).round()).floor() as usize).max(1);
        let first = active.saturating_sub(count - 1);
        let visible = &slots[first..slots.len().min(first + count)];
        let mode = self.settings.tab_width_mode.as_str();
        let titles: Vec<_> = visible
            .iter()
            .map(|&i| {
                if self.folded_at(i) {
                    self.renderer.text_width(self.tabs[i].group.as_deref().unwrap_or_default(), &self.renderer.ui_bold)
                } else if mode == "titleLength" || (mode == "compact" && i == focus) {
                    self.renderer.text_width(&self.tab_title(i), &self.renderer.ui)
                } else {
                    0.
                }
            })
            .collect();
        let widths = crate::geom::tab_widths(mode, active - first, &titles, avail, s);
        let mut tabs = vec![Rect::new(0., 0., 0., 0.); self.tabs.len()];
        let mut closes = tabs.clone();
        let mut headers: Vec<(usize, Rect)> = Vec::new();
        let ty = row_y + extra + (4. * s).round();
        let height = tb + extra - (ty - row_y);
        let mut x = left;
        for (&i, w) in visible.iter().zip(widths) {
            if self.folded_at(i) {
                headers.push((i, Rect::new(x, row_y + 3. * s, w, extra + height)));
            } else {
                let r = Rect::new(x, ty, w, height);
                let cs = (20. * s).round();
                closes[i] = Rect::new(r.x + r.w - cs - (6. * s).round(), r.y + (r.h - cs) / 2. - 1., cs, cs);
                tabs[i] = r;
                if extra > 0. && self.tabs[i].group.is_some() {
                    if let Some((_, header)) = headers.last_mut().filter(|(idx, _)| self.tabs[*idx].group == self.tabs[i].group) {
                        header.w += w;
                    } else {
                        headers.push((i, Rect::new(x, row_y + 3. * s, w, extra)));
                    }
                }
            }
            x += w;
        }
        let plus = Rect::new(x + (4. * s).round(), ty, plus_w, height);
        let dropdown = Rect::new(plus.x + plus.w, ty, dd_w, plus.h);
        TabLayout { first_slot: first, slot_count: slots.len(), headers, tabs, closes, plus, dropdown, min, max, close }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Hit {
        if self.rail_grip().is_some_and(|r| r.contains(x, y)) {
            return Hit::RailGrip;
        }
        if self.fullscreen || self.content_rect().contains(x, y) {
            return Hit::None;
        }
        if self.layout_button().contains(x, y) {
            return Hit::Layout;
        }
        if self.groups_button().contains(x, y) {
            return Hit::Groups;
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
        if let Some(&(i, _)) = l.headers.iter().find(|(_, r)| r.contains(x, y)) {
            return Hit::GroupHeader(i);
        }
        for i in 0..l.tabs.len() {
            if l.tabs[i].contains(x, y) {
                let show_close = i == self.active || matches!(self.hover,Hit::Tab(j)|Hit::TabClose(j) if j==i);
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
        self.arm_animation();
        self.schedule_save();
        self.folded.retain(|g| self.tabs.iter().any(|t| t.group.as_ref() == Some(g)));
        if matches!(&self.overlay,Overlay::InlineEdit(e) if !self.tabs.iter().any(|t|t.id==e.id && !matches!(&e.target,NameTarget::Group(name) if t.group.as_ref()!=Some(name))))
        {
            self.overlay = Overlay::None;
        }
        // A shell may exit while a context menu is open. Never dispatch an indexed
        // action to a different tab after the strip shifts underneath it.
        if let Overlay::Menu { tab: Some(id), items, .. } = &self.overlay {
            if items.iter().any(|it| matches!(it.cmd,Some(Cmd::CloseTabAt(i)) if self.tabs.get(i).map(|t|t.id)!=Some(*id))) {
                self.overlay = Overlay::None;
            }
        }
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
                let (rows, cols) = crate::geom::grid_size((r.w, r.h), pad, (cw, ch));
                // Preview the frame while the pointer moves. Feeding every
                // intermediate grid to a TUI interleaves redraws at old widths
                // with reflow at new ones, especially through a live host.
                if !self.sizing_window && self.drag_divider.is_none() && self.rail_drag.is_none() {
                    p.resize(rows, cols);
                }
            }
        }
        self.invalidate();
    }

    pub fn invalidate(&self) {
        // Hidden self-test HWNDs can discard their update region.
        if crate::wnd::TEST_MODE.get() {
            crate::wnd::TEST_INVALIDATIONS.set(crate::wnd::TEST_INVALIDATIONS.get().wrapping_add(1));
        }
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
        let pane = Pane::spawn(id, &eff, cwd, override_cmd, size.0, size.1, self.pane_notify(), None)?;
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
        // A selected profile's home may be in a different filesystem (e.g. WSL).
        let cwd = cwd.or_else(|| if profile.is_some() && prof.starting_directory.is_some() { None } else { self.focus_cwd() });
        // Start the shell at the actual client size, even when the previous tab was split.
        let area = self.content_rect();
        let pad = (prof.padding.unwrap_or(self.settings.padding) * self.scale()).round();
        let size = crate::geom::grid_size((area.w, area.h), pad, self.cell_size());
        match self.spawn_pane(&prof, cwd, cmd, size) {
            Ok(pid) => {
                let tab = Tab {
                    id: self.next_tab,
                    root: Node::Leaf(pid),
                    focus: pid,
                    zoomed: None,
                    custom_title: None,
                    group: None,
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
                        group: None,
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

    pub fn visible_output(&self) -> bool {
        use std::sync::atomic::Ordering::Acquire;
        self.notify.pending.load(Acquire)
            || self.rects.iter().any(|(id, _)| self.panes.get(id).is_some_and(|p| p.notify.pending.load(Acquire)))
    }

    /// Drain notifications before reading the panes. A concurrent producer
    /// can then signal again. Hidden output only needs a frame for UI changes.
    pub fn flush_output(&mut self) -> bool {
        use std::sync::atomic::Ordering::AcqRel;
        let mut visible = self.notify.pending.swap(false, AcqRel);
        let mut any = visible;
        for (id, p) in &self.panes {
            if p.notify.pending.swap(false, AcqRel) {
                any = true;
                visible |= self.rects.iter().any(|(v, _)| id == v);
            }
        }
        if !any {
            return false;
        }
        self.process_events() || visible
    }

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
        self.marked.remove(&tab.id);
        let mut ids = Vec::new();
        tab.root.leaves(&mut ids);
        let panes: Vec<Pane> = ids.iter().filter_map(|id| self.panes.remove(id)).collect();
        self.drag_tab = None;
        self.pressed = Hit::None;
        self.hover = Hit::None;
        self.pending_click = None;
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
            p.clear_selection();
            p.hover = None;
            p.find = None;
            self.panes.insert(p.id, p);
        }
        self.pending_fold = None;
        if let Some(group) = &tab.group {
            self.folded.remove(group);
        }
        tab.id = self.next_tab;
        self.next_tab += 1;
        let at = at.min(self.tabs.len());
        self.tabs.insert(at, tab);
        self.active = at;
        self.pack_groups();
        self.drop_hint = None;
        self.relayout();
        self.process_events();
        self.update_window_title();
        self.invalidate();
    }

    /// Is this point (client coordinates) on the strip a dragged tab can be dropped on?
    pub fn over_tab_strip(&self, x: f32, y: f32) -> bool {
        let slack = 10.0 * self.scale();
        if self.fullscreen {
            return false;
        }
        let c = self.content_rect();
        match self.tab_edge() {
            "left" => x >= 0. && x < c.x + slack && y >= c.y && y < self.height,
            "right" => x >= c.w - slack && x < self.width && y >= c.y && y < self.height,
            "bottom" => {
                x >= 0. && x < self.width && y > self.height - self.tab_row_h() - self.header_height() - slack && y < self.height + slack
            }
            _ => x >= 0.0 && x < self.width && y >= -slack && y < self.titlebar_h() + slack,
        }
    }

    /// The tab position a drop at `x` lands on.
    pub fn drop_index(&self, x: f32, y: f32) -> usize {
        self.drop_index_in(&self.tab_layout(), x, y)
    }

    pub(crate) fn drop_index_in(&self, l: &TabLayout, x: f32, y: f32) -> usize {
        let mut end = 0;
        for (i, tab) in l.tabs.iter().enumerate() {
            let folded = self.folded_at(i);
            let r = if tab.w > 0. {
                tab
            } else if folded {
                let Some((_, r)) = l.headers.iter().find(|(idx, _)| *idx == i) else { continue };
                r
            } else {
                continue;
            };
            if if self.vertical_tabs() { y < r.y + r.h / 2. } else { x < r.x + r.w / 2. } {
                return i;
            }
            end = i + 1;
            if folded {
                while end < self.tabs.len() && self.tabs[end].group == self.tabs[i].group {
                    end += 1;
                }
            }
        }
        end
    }

    // A slot is a boundary in the original strip, before removing the moving tabs.
    pub fn place_tabs(&mut self, id: u32, whole: bool, slot: usize) {
        let Some(source) = self.tabs.iter().find(|t| t.id == id) else { return };
        let group = source.group.clone();
        if whole && group.is_none() {
            return;
        }
        let moving = |t: &Tab| if whole { t.group == group } else { t.id == id };
        self.place_block(moving, slot);
        self.pack_groups();
    }

    pub(crate) fn place_block(&mut self, moving: impl Fn(&Tab) -> bool, slot: usize) {
        let at = self.tabs.iter().take(slot).filter(|t| !moving(t)).count();
        let selected = self.tabs[self.active].id;
        let (block, mut rest): (Vec<_>, Vec<_>) = self.tabs.drain(..).partition(moving);
        self.schedule_save();
        rest.splice(at..at, block);
        self.tabs = rest;
        self.active = self.tabs.iter().position(|t| t.id == selected).unwrap();
        self.hover = Hit::None;
        self.dismiss_tab_hint();
        self.invalidate();
    }

    fn choose_position(&mut self, id: u32, whole: bool) {
        let Some(source) = self.tabs.iter().find(|t| t.id == id) else { return };
        let mut items = Vec::new();
        for (i, t) in self.tabs.iter().enumerate() {
            if t.id == id || (whole && t.group == source.group) {
                continue;
            }
            let group = t.group.as_ref().map_or(String::new(), |g| format!("{g} / "));
            items.push((format!("{}   Before {group}{}", items.len() + 1, self.tab_title(i)), Cmd::PlaceBefore(id, whole, Some(t.id))));
        }
        items.push((format!("{}   At the end", items.len() + 1), Cmd::PlaceBefore(id, whole, None)));
        let title =
            if whole { format!("Move group  /  {}", source.group.as_deref().unwrap_or_default()) } else { "Move tab to position".into() };
        self.overlay = Overlay::List { title, query: String::new(), show_input: true, items, sel: 0, anchor: None };
        self.invalidate();
    }

    /// Capture only the panes being closed. Never hold a PTY in history.
    fn closed_layout(&self, include: impl Fn(&Tab) -> bool, single: Option<PaneId>) -> Option<crate::session::Session> {
        if self.recovery.off || !self.settings.session_recovery || crate::wnd::TEST_MODE.get() {
            return None;
        }
        let mut s = crate::session::Session::default();
        for (i, t) in self.tabs.iter().enumerate().filter(|(_, t)| t.kind == TabKind::Terminal && include(t)) {
            if i == self.active {
                s.active = s.tabs.len();
            }
            let mut tab = t.clone();
            if let Some(id) = single {
                tab.root = Node::Leaf(id);
                tab.focus = id;
            }
            s.tabs.push(self.session_tab(&tab, &Pane::recovery_dir));
        }
        if s.tabs.is_empty() {
            return None;
        }
        crate::claude::capture(&mut s);
        Some(s)
    }

    pub fn close_pane(&mut self, id: PaneId) {
        let Some(ti) = self.tabs.iter().position(|t| t.root.contains(id)) else {
            self.panes.remove(&id);
            return;
        };
        if self.panes.len() == 1 && !crate::wnd::TEST_MODE.with(|t| t.get()) {
            self.checkpoint(false);
        }
        let closed =
            if self.tabs.len() > 1 || self.panes.len() > 1 { self.closed_layout(|t| t.id == self.tabs[ti].id, Some(id)) } else { None };
        self.panes.remove(&id); // disconnect the console before writing history
        self.remember_closed(closed);
        let tab = self.tabs.remove(ti);
        match tab.root.clone().remove(id) {
            None => {
                self.marked.remove(&tab.id);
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

    // Capture stable tab and pane IDs. A confirmation must never target a new
    // shell that took an old slot while the prompt was open.
    fn ask_close_batch(&mut self, ids: &[u32]) {
        let targets: Vec<_> =
            self.tabs.iter().enumerate().filter(|(_, t)| ids.contains(&t.id)).map(|(i, t)| (t.id, self.tab_panes(i))).collect();
        if targets.is_empty() || targets.len() != ids.len() || targets.len() == self.tabs.len() {
            return;
        }
        self.overlay = Overlay::Confirm {
            message: if targets.len() == 1 {
                "Close this tab and all its panes?".into()
            } else {
                format!("Close {} tabs and all their panes?", targets.len())
            },
            yes: Cmd::CloseBatch(targets),
        };
        self.invalidate();
    }

    fn close_batch(&mut self, targets: &[(u32, Vec<PaneId>)]) {
        let closing = |t: &Tab| targets.iter().any(|(id, _)| *id == t.id);
        if targets.is_empty()
            || targets.len() >= self.tabs.len()
            || targets.iter().any(|(id, panes)| self.tabs.iter().position(|t| t.id == *id).is_none_or(|i| self.tab_panes(i) != *panes))
        {
            self.toast("Tabs changed. Please select them again.");
            return;
        }
        let closed = self.closed_layout(closing, None);
        let old_active = self.active;
        let old_tabs = std::mem::take(&mut self.tabs);
        self.active = old_tabs[..old_active].iter().filter(|t| !closing(t)).count();
        self.tabs = old_tabs.iter().filter(|t| !closing(t)).cloned().collect();
        self.active = self.active.min(self.tabs.len() - 1);
        // Persist survivors before releasing any PTYs. On failure both the
        // layout and every running process are still available for a retry.
        if !self.checkpoint(false) {
            self.tabs = old_tabs;
            self.active = old_active;
            self.toast("Could not save the remaining layout. No tabs were closed.");
            return;
        }
        for (id, panes) in targets {
            self.marked.remove(id);
            for pane in panes {
                self.panes.remove(pane);
            }
        }
        self.remember_closed(closed);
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
        let closed = self.closed_layout(|t| t.id == self.tabs[ti].id, None);
        for id in ids {
            self.panes.remove(&id);
        }
        self.remember_closed(closed);
        self.marked.remove(&self.tabs.remove(ti).id);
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
        self.schedule_save();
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

    // Preserve the order of first appearance and the order inside each category.
    pub(crate) fn pack_groups(&mut self) {
        if !self.tabs.iter().any(|t| t.group.is_some()) {
            return;
        }
        let selected = self.tabs[self.active].id;
        let mut first = std::collections::HashMap::new();
        let keys: std::collections::HashMap<_, _> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id, t.group.as_ref().map_or(i, |g| *first.entry(g.as_str()).or_insert(i))))
            .collect();
        self.tabs.sort_by_key(|t| keys[&t.id]);
        self.active = self.tabs.iter().position(|t| t.id == selected).unwrap();
    }
    /// Collect members together without changing the active shell or pane focus.
    pub(crate) fn collect_group(&mut self, name: &str) {
        let Some(first) = self.tabs.iter().position(|t| t.group.as_deref() == Some(name)) else { return };
        let selected = self.tabs[self.active].id;
        self.schedule_save();
        self.tabs[first..].sort_by_key(|t| t.group.as_deref() != Some(name));
        self.active = self.tabs.iter().position(|t| t.id == selected).unwrap();
        self.invalidate();
    }

    pub fn commit_name(&mut self, id: u32, target: &NameTarget, text: &str) {
        if matches!(target, NameTarget::Session) {
            self.save_session_name(text);
            return;
        }
        let Some(i) = self.tabs.iter().position(|t| t.id == id && t.kind == TabKind::Terminal) else { return };
        let name = text.trim();
        self.schedule_save();
        match target {
            NameTarget::Session => unreachable!(),
            NameTarget::Tab => self.tabs[i].custom_title = (!name.is_empty()).then(|| name.to_owned()),
            _ if name.is_empty() => {
                self.toast("Enter a group name");
                return;
            }
            NameTarget::Group(old) => {
                if old != name && self.tabs.iter().any(|t| t.group.as_deref() == Some(name)) {
                    self.toast("That group already exists");
                    return;
                }
                for t in &mut self.tabs {
                    if t.group.as_ref() == Some(old) {
                        t.group = Some(name.into())
                    }
                }
                if self.folded.remove(old) {
                    self.folded.insert(name.into());
                }
                self.collect_group(name);
            }
        }
        self.update_window_title();
        self.invalidate();
    }

    pub fn open_groups(&mut self) {
        self.dismiss_tab_hint();
        if let Some(t) = self
            .tabs
            .iter()
            .find(|t| self.marked.contains(&t.id))
            .or_else(|| self.tabs.get(self.active))
            .filter(|t| t.kind == TabKind::Terminal)
        {
            self.group_action(t.id, GroupAction::Menu);
        } else {
            let mut p = crate::sessions_ui::Panel::groups("Choose a terminal to manage".into());
            for (i, t) in self.tabs.iter().enumerate().filter(|(_, t)| t.kind == TabKind::Terminal) {
                p.tab(self.tab_title(i), t.group.as_deref(), "Manage", Cmd::Group(t.id, GroupAction::Menu));
            }
            self.overlay = p.open();
            self.invalidate();
        }
    }

    fn group_action(&mut self, id: u32, action: GroupAction) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id && t.kind == TabKind::Terminal) else { return };
        let group = self.tabs[i].group.clone();
        match action {
            GroupAction::Menu => {
                let count = self.selected_ids(id).len();
                let context = if count > 1 {
                    format!("{count} tabs selected")
                } else {
                    format!("{}  \u{2022}  {}", group.as_deref().unwrap_or("Ungrouped"), self.tab_title(i))
                };
                let mut p = crate::sessions_ui::Panel::groups(context);
                let command = |action| Cmd::Group(id, action);
                if count > 1 {
                    p.action("\u{E710}", format!("Group {count} tabs"), command(GroupAction::Create));
                    p.action("\u{E8F1}", format!("Remove {count} from groups"), command(GroupAction::Join(None)));
                } else {
                    if group.is_some() {
                        p.action("\u{E8A1}", "Add open tabs", command(GroupAction::AddTabs));
                        p.action("\u{E710}", "New tab in group", command(GroupAction::NewTab));
                        p.action("\u{E8F0}", "Move group", Cmd::ChoosePosition(id, true));
                        p.action("\u{E8AC}", "Rename group", command(GroupAction::Rename));
                        p.action("\u{E8F1}", "Remove tab from group", command(GroupAction::Join(None)));
                    }
                    p.action("\u{E8B7}", "New Group", command(GroupAction::Create));
                    if group.is_some() {
                        p.action("\u{E738}", "Ungroup all tabs", command(GroupAction::Ungroup));
                    }
                }
                let mut groups = std::collections::BTreeMap::new();
                for (idx, tab) in self.tabs.iter().enumerate().filter(|(_, t)| t.kind == TabKind::Terminal) {
                    groups.entry(tab.group.as_ref()).or_insert_with(Vec::new).push((idx, tab.id));
                }
                let mut groups: Vec<_> = groups.into_iter().collect();
                groups.sort_by_key(|(name, members)| (name.is_none(), members[0].0));
                for (name, members) in groups {
                    if let Some(group_name) = name {
                        let n = members.len();
                        p.entry(
                            "\u{E8B7}",
                            group_name.clone(),
                            if n == 1 { "1 terminal".into() } else { format!("{n} terminals") },
                            "Manage",
                            Cmd::Group(members[0].1, GroupAction::Menu),
                        );
                    }
                    for (idx, member) in members {
                        p.tab(
                            self.tab_title(idx),
                            name.map(String::as_str),
                            if idx == self.active { "Active" } else { "Switch" },
                            Cmd::Group(member, GroupAction::Visit),
                        );
                    }
                    if let Some(dest) = name.filter(|n| count > 1 || group.as_ref() != Some(*n)) {
                        let label = if count > 1 { format!("Move {count} tabs to {dest}") } else { format!("Move this tab to {dest}") };
                        p.entry("\u{E8B7}", label, "Change group".into(), "Move", command(GroupAction::Join(Some(dest.clone()))));
                    }
                }
                self.overlay = p.open();
            }
            GroupAction::AddTabs => {
                let Some(name) = group else { return };
                let mut p = crate::sessions_ui::Panel::groups(format!("Add open tabs to {name}"));
                p.action("\u{E73E}", "Done", Cmd::Group(id, GroupAction::Menu));
                for (idx, tab) in
                    self.tabs.iter().enumerate().filter(|(_, t)| t.kind == TabKind::Terminal && t.group.as_ref() != Some(&name))
                {
                    p.tab(
                        self.tab_title(idx),
                        tab.group.as_deref(),
                        if tab.group.is_some() { "Move" } else { "Add" },
                        Cmd::Group(id, GroupAction::Add(tab.id)),
                    );
                }
                if p.rows.len() == 1 {
                    self.toast("All open terminal tabs are in this group");
                    return;
                }
                p.sel = 1;
                self.overlay = p.open();
            }
            GroupAction::Add(member) => {
                let Some(name) = group else { return };
                self.assign_group(&[member], Some(name));
                self.group_action(id, GroupAction::AddTabs);
            }
            GroupAction::Create => {
                self.create_group(&self.selected_ids(id));
            }
            GroupAction::Rename => {
                if let Some(name) = group {
                    self.start_group_edit(id, name);
                }
            }
            GroupAction::Join(name) => {
                self.assign_group(&self.selected_ids(id), name);
            }
            GroupAction::Ungroup => {
                for t in &mut self.tabs {
                    if t.group == group {
                        t.group = None
                    }
                }
                self.relayout();
            }
            GroupAction::Visit => {
                if let Some(name) = group {
                    self.folded.remove(&name);
                }
                self.switch_tab(i);
            }
            GroupAction::NewTab => {
                if let Some(name) = group {
                    let n = self.tabs.len();
                    let profile = self.panes.get(&self.tabs[i].focus).map(|p| p.eff.profile.guid.clone());
                    let cwd = self.panes.get(&self.tabs[i].focus).and_then(|p| p.term.lock().unwrap().cwd.clone());
                    self.new_tab(profile.as_deref(), cwd, None);
                    if self.tabs.len() > n {
                        self.folded.remove(&name);
                        self.tabs[self.active].group = Some(name.clone());
                        self.collect_group(&name);
                    }
                }
            }
        }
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
        self.arm_animation();
        self.toast = Some((msg.to_string(), Instant::now()));
        self.invalidate();
    }

    /// What to remember about the open tabs (see `session`).
    pub fn session(&self) -> crate::session::Session {
        let mut snapshot = self.session_with_dirs(&Pane::recovery_dir);
        crate::claude::capture(&mut snapshot);
        snapshot
    }

    pub(crate) fn session_with_dirs(&self, dir: &impl Fn(&Pane) -> Option<String>) -> crate::session::Session {
        let tabs = self.tabs.iter().filter(|t| t.kind == TabKind::Terminal).map(|t| self.session_tab(t, dir)).collect();
        let active = self.tabs.iter().take(self.active).filter(|t| t.kind == TabKind::Terminal).count();
        crate::session::Session { tabs, active }
    }

    fn session_tab(&self, t: &Tab, dir: &impl Fn(&Pane) -> Option<String>) -> crate::session::SessionTab {
        let pane = self.panes.get(&t.focus);
        let mut leaves = Vec::new();
        t.root.leaves(&mut leaves);
        crate::session::SessionTab {
            claude: Vec::new(),
            roots: leaves.iter().map(|id| self.panes.get(id).filter(|p| p.exited.is_none()).map_or(0, |p| p.shell_pid)).collect(),
            profile: pane.map(|p| p.eff.profile.guid.clone()).unwrap_or_default(),
            cwd: pane.and_then(dir),
            title: t.custom_title.clone(),
            group: t.group.clone(),
            folded: t.group.as_ref().is_some_and(|g| self.folded.contains(g)),
            color: t.color.map(|c| c.to_hex()),
            layout: if leaves.len() > 1 { Some(self.session_node(&t.root, dir)) } else { None },
            focus: leaves.iter().position(|l| *l == t.focus).unwrap_or(0),
        }
    }

    fn session_node(&self, n: &Node, dir: &impl Fn(&Pane) -> Option<String>) -> crate::session::SessionNode {
        use crate::session::SessionNode;
        match n {
            Node::Leaf(id) => {
                let p = self.panes.get(id);
                SessionNode::Leaf { profile: p.map(|p| p.eff.profile.guid.clone()).unwrap_or_default(), cwd: p.and_then(dir) }
            }
            Node::Split { axis, ratio, a, b } => SessionNode::Split {
                axis: if *axis == Axis::Horizontal { "h" } else { "v" }.into(),
                ratio: *ratio,
                a: Box::new(self.session_node(a, dir)),
                b: Box::new(self.session_node(b, dir)),
            },
        }
    }

    fn approve_restore(&self, profile: &Profile) -> bool {
        use windows::core::{w, HSTRING};
        use windows::Win32::UI::WindowsAndMessaging::*;
        if !crate::session::needs_consent(&crate::pane::expand_env(&profile.commandline)) {
            return true;
        }
        if crate::wnd::TEST_MODE.get() {
            return false;
        }
        let text = format!("Start the saved profile \"{}\"?\n\nThis can run a custom command or connect to a remote system over SSH. Choose No to open a local shell instead.", profile.name);
        // WM_COPYDATA is synchronous. A long decision must not make a
        // forwarding launcher time out and attempt the same restore again.
        unsafe {
            if InSendMessage().as_bool() {
                let _ = ReplyMessage(windows::Win32::Foundation::LRESULT(1));
            }
            MessageBoxW(Some(self.hwnd), &HSTRING::from(text), w!("Restore session"), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) == IDYES
        }
    }

    fn local_restore_pane(&mut self, cwd: Option<String>, size: (usize, usize)) -> Option<PaneId> {
        let profile = Profile {
            name: "Command Prompt".into(),
            guid: wt_config::profiles::guid_for("Command Prompt"),
            commandline: r#""%SystemRoot%\System32\cmd.exe" /d"#.into(),
            ..Default::default()
        };
        self.spawn_pane(&profile, cwd, None, size).ok()
    }

    /// Start the panes of a remembered layout (panes that cannot start are dropped).
    fn restore_node<'a>(
        &mut self,
        n: &crate::session::SessionNode,
        size: (usize, usize),
        resumes: &mut impl Iterator<Item = Result<Option<&'a crate::claude::Resume>, ()>>,
    ) -> Option<Node> {
        use crate::session::SessionNode;
        match n {
            SessionNode::Leaf { profile, cwd } => {
                let prof = self.resolve_profile(if profile.is_empty() { None } else { Some(profile.as_str()) });
                let cwd = cwd.clone().filter(|c| crate::recovery::local_dir(c) && std::path::Path::new(c).is_dir());
                let resume = resumes.next()?.ok()?;
                let cmd = resume.and_then(|r| r.command());
                if resume.is_some() && cmd.is_none() {
                    self.toast("Claude or its project is unavailable. Opened the shell profile instead.");
                }
                if cmd.is_none() && !self.approve_restore(&prof) {
                    return self.local_restore_pane(cwd, size).map(Node::Leaf);
                }
                let cwd = cmd.as_ref().and_then(|_| resume.map(|r| r.cwd.clone())).or(cwd);
                self.spawn_pane(&prof, cwd, cmd.as_deref(), size).ok().map(Node::Leaf)
            }
            SessionNode::Split { axis, ratio, a, b } => {
                let horizontal = axis != "v";
                let child = if horizontal { (size.0, (size.1 / 2).max(10)) } else { ((size.0 / 2).max(4), size.1) };
                let na = self.restore_node(a, child, resumes);
                let nb = self.restore_node(b, child, resumes);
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
        let mut already_open = false;
        let mut seen = if s.tabs.iter().any(|t| !t.claude.is_empty()) { crate::claude::Resume::running_ids() } else { Default::default() };
        let mut active = before;
        for (i, st) in s.tabs.iter().enumerate() {
            if i == s.active {
                active = self.tabs.len();
            }
            let n = self.tabs.len();
            let size = self.initial_size();
            let mut launch = (0..).map(|leaf| {
                let resume = st.claude.iter().find(|r| r.leaf == leaf);
                if resume.is_some_and(|r| !seen.insert(r.id.clone())) {
                    already_open = true;
                    Err(())
                } else {
                    Ok(resume)
                }
            });
            let single;
            let layout = if let Some(root) = &st.layout {
                root
            } else {
                single = crate::session::SessionNode::Leaf { profile: st.profile.clone(), cwd: st.cwd.clone() };
                &single
            };
            let root = self.restore_node(layout, size, &mut launch);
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
                        group: None,
                        broadcast: false,
                        color,
                        kind: TabKind::Terminal,
                    };
                    self.next_tab += 1;
                    self.tabs.push(tab);
                }
                None => continue,
            }
            if self.tabs.len() > n {
                let t = self.tabs.last_mut().unwrap();
                t.custom_title = st.title.clone();
                t.group = st.group.clone();
                t.color = st.color.as_deref().and_then(wt_term::Rgb::from_hex);
            }
        }
        if already_open {
            self.toast("Claude session already open. Skipped duplicate panes.");
        }
        if self.tabs.len() > before {
            // Restore collapsed groups on startup without folding unrelated tabs
            // when a named save is appended to a live window.
            if before == 0 {
                self.folded.extend(s.tabs.iter().filter(|t| t.folded).filter_map(|t| t.group.clone()));
            }
            self.active = active.min(self.tabs.len() - 1);
            self.pack_groups();
            self.relayout();
            self.update_window_title();
            true
        } else {
            already_open && before > 0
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
        // Synthetic mouse messages must not inherit the user's keyboard state.
        if crate::wnd::TEST_MODE.get() {
            return Mods { shift: false, ctrl: false, alt: false };
        }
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
            Cmd::Recovery(action) => self.recovery_action(action),
            Cmd::ConfirmRecovery(message, action) => {
                self.overlay = Overlay::Confirm { message, yes: Cmd::Recovery(action) };
                self.invalidate();
            }
            Cmd::ProfilesMenu => self.show_profile_flyout(true),
            Cmd::GroupsMenu => self.open_groups(),
            Cmd::DetectShells => self.scan_shells(true),
            Cmd::CheckUpdates => self.toast(crate::update::start(self.hwnd)),
            Cmd::About => {
                self.toast(&format!("wt-rs {} - a terminal written in Rust, with its own console host", env!("CARGO_PKG_VERSION")))
            }
            Cmd::ToggleDefaultTerminal => {
                let msg = crate::defterm::toggle();
                self.toast(&msg);
            }
            Cmd::KeepRunning => {
                self.overlay = Overlay::Confirm {
                    message: "Keep all jobs and connections, including SSH, running in the tray?".into(),
                    yes: Cmd::ConfirmKeepRunning,
                };
                self.invalidate();
            }
            Cmd::ConfirmKeepRunning => {
                self.checkpoint(false);
                crate::tray::minimize(self.hwnd);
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
                let ids: Vec<_> = self.tabs.iter().map(|t| t.id).filter(|id| *id != keep).collect();
                self.ask_close_batch(&ids);
            }
            Cmd::CloseSelected(id) => {
                let ids = self.selected_ids(id);
                if ids.len() > 1 {
                    self.ask_close_batch(&ids);
                }
            }
            Cmd::CloseBatch(targets) => self.close_batch(&targets),
            Cmd::ChoosePosition(id, whole) => self.choose_position(id, whole),
            Cmd::PlaceBefore(id, whole, before) => {
                let at = match before {
                    Some(target) => self.tabs.iter().position(|t| t.id == target),
                    None => Some(self.tabs.len()),
                };
                if let Some(at) = at {
                    self.place_tabs(id, whole, at)
                }
            }
            Cmd::Group(id, action) => self.group_action(id, action),
            Cmd::ResetTitle(id) => self.commit_name(id, &NameTarget::Tab, ""),
            Cmd::RenameTabAt(i) => {
                if self.tabs.get(i).is_some_and(|t| t.kind == TabKind::Terminal) {
                    let id = self.tabs[i].id;
                    let cur = self.tab_title(i);
                    if self.tabs_hidden() || self.fullscreen {
                        self.overlay = Overlay::Rename { selected: true, text: cur, tab: id, target: NameTarget::Tab };
                        self.invalidate();
                    } else {
                        if let Some(name) = &self.tabs[i].group {
                            self.folded.remove(name);
                        }
                        self.start_inline_edit(id, NameTarget::Tab, cur);
                    }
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
                    self.schedule_save();
                    self.invalidate();
                }
            }
            Cmd::DuplicateTabAt(i) => {
                if let Some(t) = self.tabs.get(i) {
                    let prof = self.panes.get(&t.focus).map(|p| p.eff.profile.guid.clone());
                    let cwd = self.panes.get(&t.focus).and_then(|p| p.term.lock().unwrap().cwd.clone());
                    let group = t.group.clone();
                    let n = self.tabs.len();
                    self.new_tab(prof.as_deref(), cwd, None);
                    if self.tabs.len() > n {
                        if let Some(name) = group {
                            self.tabs[self.active].group = Some(name.clone());
                            self.collect_group(&name);
                        }
                    }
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
                if let Some(tab) = self.tabs.get(self.active) {
                    self.run_cmd(Cmd::CloseOthersExcept(tab.id));
                }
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
            Copy => {
                self.copy_selection();
            }
            Paste => self.paste(),
            SelectAll => {
                if let Some(p) = self.focus_pane_mut() {
                    let (lo, hi) = p.term.lock().unwrap().id_range();
                    let cols = p.cols;
                    let mut s = Selection::new(Point { row: lo, col: 0 }, SelMode::Cells);
                    s.head = Point { row: hi.saturating_sub(1), col: cols.saturating_sub(1) };
                    p.selection = Some(s);
                    p.auto_copied = false;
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
            TabPosition => self.open_layout(),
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

    pub fn copy_selection(&mut self) -> bool {
        let text = self.focus_pane().and_then(|p| p.selection_text());
        if let Some(mut t) = text {
            if self.settings.trim_block_selection {
                t = t.lines().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n");
            }
            if clipboard::set_text(self.hwnd, &t) {
                self.toast("Copied");
                return true;
            }
            self.toast("Clipboard busy. Your selection is still available.");
        }
        false
    }

    pub(crate) fn copy_and_clear(&mut self) {
        if self.copy_selection() {
            if let Some(p) = self.focus_pane_mut() {
                p.clear_selection();
            }
        }
        self.invalidate();
    }

    pub fn paste(&mut self) {
        match clipboard::get_text(self.hwnd) {
            Some(t) if !t.is_empty() => self.paste_text(&t, false),
            _ => self.toast("No clipboard text available"),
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
        items.push(a("Layout: move tab bar", TabPosition));
        items.push(a("Rename tab", RenameTab));
        if let Some(tab) = self.tabs.get(self.active).filter(|t| t.kind == TabKind::Terminal) {
            items.push(("Session groups: group tabs".into(), Cmd::Group(tab.id, GroupAction::Menu)));
        }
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
        items.push(("Recently Closed".into(), Cmd::Recovery(crate::recovery::Action::Recent(false))));
        items.push(("Sessions: restore, save or manage".into(), Cmd::Recovery(crate::recovery::Action::Menu)));
        items.push(("Save session".into(), Cmd::Recovery(crate::recovery::Action::Save)));
        items.push(("Resume last closed window".into(), Cmd::Recovery(crate::recovery::Action::Restore(String::new()))));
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
    fn scan_shells(&mut self, manual: bool) {
        self.announce_scan |= manual;
        if self.shell_scan.is_none() {
            self.last_scan = Instant::now();
            let (tx, rx) = std::sync::mpsc::channel();
            let hwnd = self.hwnd.0 as isize;
            self.shell_scan = std::thread::Builder::new()
                .name("shell detection".into())
                .spawn(move || {
                    if tx.send(profiles::detect()).is_ok() {
                        crate::wnd::post_event(hwnd, crate::wnd::SHELLS_READY);
                    }
                })
                .ok()
                .map(|_| rx);
            if self.shell_scan.is_none() && manual {
                self.toast("Could not start shell detection");
            }
        }
    }
    pub(crate) fn poll_shells(&mut self) {
        if let Some(rx) = &self.shell_scan {
            let result = rx.try_recv();
            if matches!(result, Err(std::sync::mpsc::TryRecvError::Empty)) {
                return;
            }
            self.shell_scan = None;
            let announce = std::mem::take(&mut self.announce_scan);
            let Ok(found) = result else {
                if announce {
                    self.toast("Shell detection failed")
                }
                return;
            };
            let before = self.settings.profiles.len();
            self.settings.add_detected_profiles(found);
            let count = self.settings.profiles.len() - before;
            if count > 0 {
                self.toast(&format!("Detected {count} new {}. Reopen the profile menu.", if count == 1 { "shell" } else { "shells" }));
                self.invalidate();
            } else if announce {
                self.toast("No new shells found");
            }
        }
    }

    pub(crate) fn profile_menu_items(&mut self) -> Vec<crate::menu::MenuItem> {
        self.poll_shells();
        if self.last_scan.elapsed() >= Duration::from_secs(30) {
            self.scan_shells(false);
        }
        self.dismiss_tab_hint();
        use crate::menu::{profile_icon, MenuItem};
        let hues = self.chrome().hues;
        let mut items: Vec<MenuItem> = Vec::new();
        for (n, p) in self.settings.profiles.iter().filter(|p| !p.hidden).enumerate() {
            let hint = self.shortcut_for(&Action::NewTab { profile: Some(format!("#{}", n + 1)) });
            let hue = hues[n % hues.len()];
            items.push(
                MenuItem::new(p.name.clone(), profile_icon(p, hue), Cmd::Act(Action::NewTab { profile: Some(p.guid.clone()) })).hint(hint),
            );
        }
        items
    }

    pub fn open_profile_menu(&mut self) {
        use crate::menu::{MenuIcon, MenuItem};
        let mut items = self.profile_menu_items();
        items.push(MenuItem::separator());
        items.push(
            MenuItem::new("Settings", MenuIcon::Glyph("\u{E713}"), Cmd::Act(Action::SettingsMenu))
                .hint(self.shortcut_for(&Action::SettingsMenu)),
        );
        items.push(
            MenuItem::new("Command palette", MenuIcon::Glyph("\u{E721}"), Cmd::Act(Action::CommandPalette))
                .hint(self.shortcut_for(&Action::CommandPalette)),
        );
        items.push(MenuItem::new("Detect installed shells", MenuIcon::Glyph("\u{E72C}"), Cmd::DetectShells));
        items.push(MenuItem::new("Recently Closed", MenuIcon::Glyph("\u{E81C}"), Cmd::Recovery(crate::recovery::Action::Recent(false))));
        items.push(MenuItem::new("Saved sessions", MenuIcon::Glyph("\u{E81C}"), Cmd::Recovery(crate::recovery::Action::Menu)));
        items.push(MenuItem::new("Check for updates", MenuIcon::Glyph("\u{E895}"), Cmd::CheckUpdates));
        items.push(MenuItem::new("About", MenuIcon::Glyph("\u{E946}"), Cmd::About));
        let anchor = self.tab_layout().dropdown;
        self.open_menu(items, anchor);
        self.fit_profile_menu();
    }

    // Empty strip space is HTCAPTION for left-button window dragging. Keep
    // a separate title row and hidden-strip windows on the system menu.
    pub fn empty_strip_at(&self, x: f32, y: f32) -> bool {
        !self.tabs_hidden()
            && self.over_tab_strip(x, y)
            && (!self.separate_tab_row() || y >= self.caption_h())
            && self.hit_test(x, y) == Hit::Caption
    }

    pub fn open_strip_menu(&mut self, x: f32, y: f32) {
        use crate::menu::{MenuIcon::Glyph, MenuItem};
        self.dismiss_tab_hint();
        let action = |name, glyph, a: Action| {
            let hint = self.shortcut_for(&a);
            MenuItem::new(name, Glyph(glyph), Cmd::Act(a)).hint(hint)
        };
        let items = vec![
            action("New tab", "\u{E710}", Action::NewTab { profile: None }),
            MenuItem::new("New tab with profile", Glyph("\u{E756}"), Cmd::ProfilesMenu).hint("\u{203A}"),
            action("New window", "\u{E8A7}", Action::NewWindow),
            MenuItem::separator(),
            MenuItem::new("Session groups", Glyph("\u{E8B7}"), Cmd::GroupsMenu).hint("\u{203A}"),
            action("Tab position", "\u{E8A1}", Action::TabPosition),
            MenuItem::new("Recently Closed", Glyph("\u{E81C}"), Cmd::Recovery(crate::recovery::Action::Recent(false))).hint("\u{203A}"),
            MenuItem::new("Saved sessions", Glyph("\u{E81C}"), Cmd::Recovery(crate::recovery::Action::Menu)).hint("\u{203A}"),
            MenuItem::separator(),
            MenuItem::new("Keep sessions running in tray", Glyph("\u{E74B}"), Cmd::KeepRunning),
            action("Settings", "\u{E713}", Action::SettingsMenu),
        ];
        self.open_menu(items, Rect::new(x, y, 0., 0.));
    }

    /// The tab context menu.
    pub fn open_tab_menu(&mut self, ti: usize, anchor: Rect) {
        use crate::menu::{MenuIcon, MenuItem};
        let Some(tab) = self.tabs.get(ti) else { return };
        let id = tab.id;
        let mut items = Vec::new();
        let mut add = |label: &str, glyph, cmd, hint: &str| items.push(MenuItem::new(label, MenuIcon::Glyph(glyph), cmd).hint(hint));
        if tab.kind == TabKind::Terminal {
            add("Rename", "\u{E8AC}", Cmd::RenameTabAt(ti), "");
            add("Colour", "\u{E790}", Cmd::TabColorMenu(ti), "");
            add("Duplicate", "\u{E8C8}", Cmd::DuplicateTabAt(ti), "");
            if tab.custom_title.is_some() {
                add("Reset tab name", "\u{E7A7}", Cmd::ResetTitle(id), "");
            }
            add("Session groups", "\u{E8B7}", Cmd::Group(id, GroupAction::Menu), "\u{203A}");
            if tab.group.is_some() {
                add("New tab in group", "\u{E710}", Cmd::Group(id, GroupAction::NewTab), "");
                add("Move group...", "\u{E8F1}", Cmd::ChoosePosition(id, true), "Shift + drag");
            }
        }
        if self.tabs.len() > 1 {
            add("Move tab...", "\u{E7C2}", Cmd::ChoosePosition(id, false), "Drag");
        }
        if self.can_detach(ti) && self.tabs.len() > 1 {
            add("Move to new window", "\u{E8A7}", Cmd::MoveTabToNewWindow(ti), "");
        }
        add("Tab position", "\u{E8A1}", Cmd::Act(Action::TabPosition), &self.shortcut_for(&Action::TabPosition));
        add("Close tab", "\u{E711}", Cmd::CloseTabAt(ti), "");
        if self.marked.len() > 1 && self.marked.len() < self.tabs.len() && self.marked.contains(&id) {
            add("Close selected tabs", "\u{E711}", Cmd::CloseSelected(id), "");
        }
        if self.tabs.len() > 1 {
            add("Close other tabs", "\u{E8BB}", Cmd::CloseOthersExcept(id), "");
        }
        self.overlay = Overlay::Menu { profiles: None, tab: Some(id), items, sel: 0, anchor };
        self.invalidate();
    }

    // ------------------------------------------------------------------ settings reload

    pub fn reload_settings(&mut self, announce: bool) {
        let loaded = Settings::load();
        self.settings_mtime = std::fs::metadata(Settings::settings_path()).and_then(|m| m.modified()).ok();
        self.apply_settings(loaded, announce);
    }

    pub(crate) fn apply_settings(&mut self, (new, warnings): (Settings, Vec<String>), announce: bool) {
        if let Some(w) = warnings.first() {
            self.toast(w);
            return;
        }
        let (was_translucent, was_gpu, was_backdrop) = (self.is_translucent(), self.settings.render_gpu, self.settings.backdrop_kind());
        let old_font = font_spec(&self.settings, self.zoom_pt);
        self.settings = new;
        crate::wnd::set_blink_timer(self.hwnd, self.settings.cursor_blink_rate);
        wt_conpty::set_reload_environment(self.settings.reload_environment_variables);
        self.bindings = build_bindings(&self.settings);
        let spec = font_spec(&self.settings, self.zoom_pt);
        if spec != old_font {
            let _ = self.renderer.set_font(&spec);
        }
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
        self.update_window_title();
        if announce {
            self.toast("Settings reloaded");
        }
    }

    // ------------------------------------------------------------------ wake-up processing

    /// Handle side effects raised by terminals (bell, title, clipboard, notifications).
    pub fn process_events(&mut self) -> bool {
        let mut directory_changed = false;
        let mut progress_changed = false;
        let mut title_dirty = false;
        let mut toasts: Vec<String> = Vec::new();
        let mut clip: Option<Vec<u8>> = None;
        let mut bell = false;
        let focus_id = self.focus_pane_id();
        for (id, p) in self.panes.iter_mut() {
            let mut t = p.term.lock().unwrap();
            if p.last_cwd != t.cwd {
                p.last_cwd.clone_from(&t.cwd);
                directory_changed = true;
            }
            if t.progress != p.last_progress {
                progress_changed = true;
                p.last_progress = t.progress;
            }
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
        if directory_changed {
            self.schedule_save();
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
        progress_changed || title_dirty || bell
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

    /// Only retire the old pane after the new process has started. A fresh ID
    /// keeps delayed exit notifications from targeting the replacement.
    pub fn restart_exited(&mut self, id: PaneId) -> bool {
        let Some(old) = self.panes.get(&id).filter(|p| p.exited.is_some()) else { return false };
        let cwd = old
            .term
            .lock()
            .unwrap()
            .cwd
            .clone()
            .filter(|d| crate::recovery::local_dir(d) && std::path::Path::new(d).is_dir())
            .or_else(|| old.launch_dir.clone());
        let next = crate::pane::next_id();
        // A migrated pane can carry a one-off resume command. Restart only
        // the current profile, never a stale command from the old window.
        let Some(profile) = self.settings.profile(&old.eff.profile.guid) else {
            self.toast("This profile no longer exists. Open a new tab to choose another.");
            return false;
        };
        if !self.approve_restore(profile) {
            return false;
        }
        let eff = self.settings.effective(profile);
        let result = Pane::spawn(next, &eff, cwd, None, old.rows, old.cols, self.pane_notify(), Some(old));
        let pane = match result {
            Ok(pane) => pane,
            Err(e) => {
                self.toast(&format!("Could not restart profile: {e}"));
                return false;
            }
        };
        for tab in &mut self.tabs {
            tab.root.swap(id, next);
            if tab.focus == id {
                tab.focus = next;
            }
            if tab.zoomed == Some(id) {
                tab.zoomed = Some(next);
            }
        }
        self.panes.insert(next, pane);
        self.panes.remove(&id);
        self.relayout();
        self.update_window_title();
        self.checkpoint(false);
        self.invalidate();
        true
    }

    pub fn on_pane_exit(&mut self, id: PaneId, code: u32) {
        // A late or repeated exit can arrive after a close, move or restart.
        if self.panes.get(&id).is_none_or(|p| p.exited.is_some()) {
            return;
        }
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
            let msg = format!("\r\n\x1b[2m[process exited with code {code} — Enter to restart profile, Esc to close]\x1b[0m\r\n");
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
