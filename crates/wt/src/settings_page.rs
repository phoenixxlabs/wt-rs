//! The settings page: a tab with a navigation sidebar and, per page, a column of setting cards
//! (switches, dropdowns, sliders, steppers, text fields) plus a colour-scheme gallery.
//! Every change is written straight to settings.json (comments kept) and applied at once.

use crate::app::{App, Cmd, Overlay, Tab, TabKind, NO_PANE};
use crate::layout::Node;
use crate::menu::{MenuIcon, MenuItem};
use crate::render::*;
use crate::ui::Chrome;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use wt_term::Rgb;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Page {
    #[default]
    Startup,
    Interaction,
    Appearance,
    Schemes,
    Rendering,
    Shortcuts,
    /// Editing the colour scheme at this index of `Settings::schemes`.
    SchemeEdit(usize),
    /// Index into `Settings::profiles`.
    Profile(usize),
}

#[derive(Clone, Debug)]
pub enum Ctl {
    Header,
    Toggle(bool),
    /// (label, raw JSON) options and the label of the current one.
    Choice(Vec<(String, String)>, String),
    Slider {
        min: f32,
        max: f32,
        step: f32,
        value: f32,
        suffix: &'static str,
        decimals: usize,
    },
    Stepper {
        min: f32,
        max: f32,
        step: f32,
        value: f32,
        decimals: usize,
    },
    Text(String),
    Button(String, Cmd),
    Note(String),
    /// A colour as `#RRGGBB` (edited as text, shown with a swatch).
    Color(String),
    /// A key binding: shown text, the command (JSON) and the chord as stored.
    Shortcut {
        shown: String,
        command: String,
        chord: String,
    },
}

#[derive(Clone, Debug)]
pub struct Row {
    pub title: String,
    pub desc: String,
    pub key: &'static str,
    /// Some(guid) for a per-profile setting.
    pub profile: Option<String>,
    pub ctl: Ctl,
}

impl Row {
    fn new(title: &str, desc: &str, key: &'static str, ctl: Ctl) -> Row {
        Row { title: title.into(), desc: desc.into(), key, profile: None, ctl }
    }
    fn header(title: &str) -> Row {
        Row { title: title.into(), desc: String::new(), key: "", profile: None, ctl: Ctl::Header }
    }
    fn focusable(&self) -> bool {
        !matches!(self.ctl, Ctl::Header | Ctl::Note(_))
    }
}

#[derive(Default)]
pub struct SettingsUi {
    pub page: Page,
    pub scroll: f32,
    pub nav_scroll: f32,
    /// Row with the keyboard focus (index into the page's rows).
    pub focus: usize,
    pub hover: Hot,
    /// Text being edited: (row index, text so far).
    pub edit: Option<(usize, String)>,
    /// Slider being dragged.
    pub drag: Option<usize>,
    /// Shortcut row waiting for the next key press.
    pub capture: Option<usize>,
    /// Profile whose Delete button was pressed once.
    pub confirm_delete: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Hot {
    #[default]
    None,
    Nav(usize),
    OpenJson,
    Row(usize),
    Dec(usize),
    Inc(usize),
    Scheme(usize),
    SchemeEdit(usize),
    NewScheme,
    AddProfile,
}

pub(crate) struct RowGeo {
    pub(crate) card: Rect,
    pub(crate) ctl: Rect,
    pub(crate) dec: Rect,
    pub(crate) inc: Rect,
    pub(crate) track: Rect,
}

pub(crate) struct Geo {
    pub(crate) add_profile: Rect,
    pub(crate) nav: Rect,
    pub(crate) nav_items: Vec<(Page, Rect)>,
    pub(crate) open_json: Rect,
    pub(crate) content: Rect,
    pub(crate) rows: Vec<RowGeo>,
    pub(crate) schemes: Vec<(usize, Rect)>,
    pub(crate) total_h: f32,
    pub(crate) title_y: f32,
}

fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

fn strs(vals: &[&str]) -> Vec<(String, String)> {
    vals.iter().map(|v| (v.to_string(), q(v))).collect()
}

const FONTS: [&str; 8] =
    ["Cascadia Mono", "Cascadia Code", "Consolas", "JetBrains Mono", "Fira Code", "Courier New", "Lucida Console", "Source Code Pro"];

impl App {
    pub fn active_is_settings(&self) -> bool {
        self.tabs.get(self.active).is_some_and(|t| t.kind == TabKind::Settings)
    }

    /// Open the settings tab (or switch to it when it is already open).
    pub fn open_settings_tab(&mut self) {
        if let Some(i) = self.tabs.iter().position(|t| t.kind == TabKind::Settings) {
            self.switch_tab(i);
            return;
        }
        let tab = Tab {
            id: self.next_tab,
            root: Node::Leaf(NO_PANE),
            focus: NO_PANE,
            zoomed: None,
            custom_title: None,
            group: None,
            broadcast: false,
            color: None,
            kind: TabKind::Settings,
        };
        self.next_tab += 1;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.overlay = Overlay::None;
        self.settings_ui = SettingsUi::default();
        self.relayout();
        self.update_window_title();
    }

    // ------------------------------------------------------------------ model

    fn pages(&self) -> Vec<(Page, String)> {
        let mut v = vec![
            (Page::Startup, "Startup".to_string()),
            (Page::Interaction, "Interaction".to_string()),
            (Page::Appearance, "Appearance".to_string()),
            (Page::Schemes, "Color schemes".to_string()),
            (Page::Rendering, "Rendering".to_string()),
            (Page::Shortcuts, "Shortcuts".to_string()),
        ];
        for (i, p) in self.settings.profiles.iter().enumerate() {
            if !p.hidden {
                v.push((Page::Profile(i), p.name.clone()));
            }
        }
        v
    }

    fn scheme_options(&self) -> Vec<(String, String)> {
        self.settings.schemes.iter().map(|c| (c.name.clone(), q(&c.name))).collect()
    }

    pub(crate) fn page_rows(&self, page: Page) -> Vec<Row> {
        let s = &self.settings;
        let on_off = |v: bool| Ctl::Toggle(v);
        let mut r: Vec<Row> = Vec::new();
        match page {
            Page::Startup => {
                let profiles: Vec<(String, String)> =
                    s.profiles.iter().filter(|p| !p.hidden).map(|p| (p.name.clone(), q(&p.guid))).collect();
                r.push(Row::new(
                    "Default profile",
                    "The profile that opens when you start wt-rs or press the + button.",
                    "defaultProfile",
                    Ctl::Choice(profiles, s.default_profile().name.clone()),
                ));
                r.push(Row::new(
                    "Launch mode",
                    "How the window opens.",
                    "launchMode",
                    Ctl::Choice(strs(&["default", "maximized", "fullscreen", "focus"]), s.launch_mode.clone()),
                ));
                r.push(Row::new(
                    "Fresh environment for new tabs",
                    "Give each new tab your current Windows environment variables instead of copying the ones wt-rs was launched with.",
                    "compatibility.reloadEnvironmentVariables",
                    on_off(s.reload_environment_variables),
                ));
                r.push(Row::new(
                    "Automatic session recovery",
                    "Keep protected layouts for the last 12 closed windows on this PC.",
                    "sessionRecovery",
                    on_off(s.session_recovery),
                ));
                r.push(Row::new(
                    "Restore tabs on launch",
                    "With recovery on, closing ends shells without asking. Reopen the layout with fresh shells on launch.",
                    "restoreLayout",
                    on_off(s.restore_layout),
                ));
                r.push(Row::new(
                    "Initial columns",
                    "Width of a new window, in characters.",
                    "initialCols",
                    Ctl::Stepper { min: 40.0, max: 400.0, step: 5.0, value: s.initial_cols as f32, decimals: 0 },
                ));
                r.push(Row::new(
                    "Initial rows",
                    "Height of a new window, in lines.",
                    "initialRows",
                    Ctl::Stepper { min: 10.0, max: 200.0, step: 2.0, value: s.initial_rows as f32, decimals: 0 },
                ));
                r.push(Row::header("Default terminal application"));
                if !wt_config::migrate::sources().is_empty() {
                    r.push(Row::new(
                        "Windows Terminal",
                        "Bring over its profiles, colour schemes, shortcuts and settings. You are shown what would come before anything changes, and your settings.json is kept as a copy.",
                        "",
                        Ctl::Button("Migrate".into(), Cmd::MigrateAsk),
                    ));
                }
                r.push(Row::new(
                    "Default terminal",
                    "Where console programs open. If a handoff fails, Windows uses its own console.",
                    "",
                    Ctl::Note(crate::defterm::status_label().to_string()),
                ));
                r.push(Row::new(
                    "Use wt-rs as the default terminal",
                    "Needs the Windows Terminal app installed (Microsoft's console helper does the handoff).",
                    "",
                    Ctl::Button(crate::defterm::button_label().into(), Cmd::ToggleDefaultTerminal),
                ));
            }
            Page::Interaction => {
                r.push(Row::header("Selection and clipboard"));
                r.push(Row::new(
                    "Copy on select",
                    "Copy text to the clipboard as soon as you select it.",
                    "copyOnSelect",
                    on_off(s.copy_on_select),
                ));
                r.push(Row::new(
                    "Trim block selections",
                    "Drop trailing spaces when copying a rectangular selection.",
                    "trimBlockSelection",
                    on_off(s.trim_block_selection),
                ));
                r.push(Row::new(
                    "Trim trailing spaces on paste",
                    "",
                    "removeTrailingWhitespaceOnPaste",
                    on_off(s.remove_trailing_whitespace_on_paste),
                ));
                r.push(Row::new(
                    "Warn before pasting several lines",
                    "Ask before a multi-line paste reaches the shell.",
                    "warnAboutMultiLinePaste",
                    on_off(s.warn_about_multi_line_paste),
                ));
                r.push(Row::new(
                    "Word delimiters",
                    "Characters that end a word when you double-click.",
                    "wordDelimiters",
                    Ctl::Text(s.word_delimiters.clone()),
                ));
                r.push(Row::header("Mouse and window"));
                r.push(Row::new("Focus follows mouse", "Hovering a pane focuses it.", "focusFollowMouse", on_off(s.focus_follow_mouse)));
                r.push(Row::new("Open links with Ctrl+click", "", "smartUrlOpen", on_off(s.smart_url_open)));
                r.push(Row::new(
                    "Snap window to the character grid",
                    "Resizing the window rounds it to whole characters.",
                    "snapToGridOnResize",
                    on_off(s.snap_to_grid_on_resize),
                ));
                r.push(Row::new("Confirm closing a tab with several panes", "", "confirmCloseAllTabs", on_off(s.confirm_close_all_tabs)));
                r.push(Row::new(
                    "Scroll speed",
                    "Lines moved per mouse-wheel notch, as a multiple of the default.",
                    "scrollSensitivity",
                    Ctl::Slider { min: 0.25, max: 5.0, step: 0.25, value: s.scroll_sensitivity, suffix: "x", decimals: 2 },
                ));
                r.push(Row::new(
                    "History size",
                    "Lines of scrollback kept per pane.",
                    "historySize",
                    Ctl::Stepper { min: 1000.0, max: 200_000.0, step: 1000.0, value: s.history_size as f32, decimals: 0 },
                ));
                r.push(Row::new(
                    "Bell",
                    "What a bell character does.",
                    "bellStyle",
                    Ctl::Choice(strs(&["none", "audible", "window", "taskbar", "all"]), s.bell_style.clone()),
                ));
            }
            Page::Appearance => {
                r.push(Row::header("Window"));
                r.push(Row::new(
                    "Theme",
                    "The light or dark look of the tab bar and menus.",
                    "theme",
                    Ctl::Choice(strs(&["dark", "light", "system"]), s.theme.clone()),
                ));
                r.push(Row::new(
                    "Window backdrop",
                    "A Windows 11 material behind translucent areas.",
                    "backdrop",
                    Ctl::Choice(strs(&["none", "mica", "acrylic", "tabbed"]), s.backdrop.clone()),
                ));
                r.push(Row::new(
                    "Window opacity",
                    "How see-through the window is.",
                    "windowOpacity",
                    Ctl::Slider { min: 20.0, max: 100.0, step: 5.0, value: s.window_opacity as f32, suffix: "%", decimals: 0 },
                ));
                r.push(Row::new(
                    "Always show the tab bar",
                    "Off hides it while only one tab is open.",
                    "alwaysShowTabs",
                    on_off(s.always_show_tabs),
                ));
                r.push(Row::new(
                    "Tabs in the title bar",
                    "Off puts the tabs in their own row below the title bar.",
                    "showTabsInTitlebar",
                    on_off(s.show_tabs_in_titlebar),
                ));
                r.push(Row::new(
                    "Minimize to the tray",
                    "Minimising hides the window and leaves an icon in the notification area.",
                    "minimizeToTray",
                    on_off(s.minimize_to_tray),
                ));
                r.push(Row::new(
                    "Tab position",
                    "Place tabs along an edge of the window. Side tabs keep titles horizontal.",
                    "tabPosition",
                    Ctl::Choice(strs(&["top", "left", "right", "bottom"]), s.tab_position.clone()),
                ));
                r.push(Row::new(
                    "Sidebar width",
                    "Drag the inner edge of a side tab bar to resize it. Double-click to reset.",
                    "sidebarWidth",
                    Ctl::Stepper { min: 96., max: 16384., step: 8., value: s.sidebar_width as f32, decimals: 0 },
                ));
                r.push(Row::new(
                    "Tab width",
                    "Width of tabs along the top or bottom.",
                    "tabWidthMode",
                    Ctl::Choice(strs(&["equal", "titleLength", "compact"]), s.tab_width_mode.clone()),
                ));
                r.push(Row::new(
                    "Padding",
                    "Space between the window edge and the text.",
                    "padding",
                    Ctl::Stepper { min: 0.0, max: 48.0, step: 2.0, value: s.padding, decimals: 0 },
                ));
                r.push(Row::new(
                    "Dim inactive panes",
                    "How much panes without focus are dimmed.",
                    "inactivePaneDim",
                    Ctl::Slider { min: 0.0, max: 0.9, step: 0.05, value: s.inactive_pane_dim, suffix: "", decimals: 2 },
                ));
                r.push(Row::header("Text"));
                let mut fonts: Vec<(String, String)> = FONTS.iter().map(|f| (f.to_string(), q(f))).collect();
                if !FONTS.contains(&s.font.face.as_str()) {
                    fonts.insert(0, (s.font.face.clone(), q(&s.font.face)));
                }
                r.push(Row::new("Font face", "Pick a monospaced font.", "font.face", Ctl::Choice(fonts, s.font.face.clone())));
                r.push(Row::new(
                    "Font size",
                    "In points.",
                    "font.size",
                    Ctl::Stepper { min: 6.0, max: 48.0, step: 1.0, value: s.font.size, decimals: 0 },
                ));
                r.push(Row::new(
                    "Line height",
                    "",
                    "font.lineHeight",
                    Ctl::Stepper { min: 0.8, max: 2.0, step: 0.05, value: s.font.line_height, decimals: 2 },
                ));
                r.push(Row::new(
                    "Font ligatures",
                    "Join characters like -> and => into one symbol (fonts that have them).",
                    "font.ligatures",
                    on_off(s.font.ligatures),
                ));
                r.push(Row::header("Cursor"));
                let shapes = [
                    ("Bar", "bar"),
                    ("Underscore", "underscore"),
                    ("Filled box", "filledBox"),
                    ("Empty box", "emptyBox"),
                    ("Double underscore", "doubleUnderscore"),
                    ("Vintage", "vintageCursor"),
                ];
                let cur = shapes
                    .iter()
                    .find(|(_, raw)| q(raw) == serde_json::to_string(&s.cursor_shape).unwrap_or_default())
                    .map(|(l, _)| l.to_string())
                    .unwrap_or_default();
                r.push(Row::new(
                    "Cursor shape",
                    "",
                    "cursorShape",
                    Ctl::Choice(shapes.iter().map(|(l, raw)| (l.to_string(), q(raw))).collect(), cur),
                ));
                r.push(Row::new("Cursor blinks", "", "cursorBlink", on_off(s.cursor_blink)));
                r.push(Row::new(
                    "Blink speed",
                    "Milliseconds between on and off.",
                    "cursorBlinkRate",
                    Ctl::Stepper { min: 100.0, max: 2000.0, step: 50.0, value: s.cursor_blink_rate as f32, decimals: 0 },
                ));
                r.push(Row::header("Colours of the window"));
                r.push(Row::new(
                    "Accent colour",
                    "Markers, outlines and progress. A hex colour such as #3E8EF7. Empty = taken from the colour scheme.",
                    "accentColor",
                    Ctl::Color(s.accent_color.clone()),
                ));
                r.push(Row::new(
                    "Title bar colour",
                    "Empty = worked out from the colour scheme.",
                    "titlebarColor",
                    Ctl::Color(s.titlebar_color.clone()),
                ));
                r.push(Row::new(
                    "Tab colours",
                    "Each tab its own colour from the scheme, all of them the accent, or none. A colour you give a tab always wins.",
                    "tabColors",
                    Ctl::Choice(strs(&["scheme", "accent", "none"]), s.tab_colors.clone()),
                ));
                r.push(Row::new(
                    "Glow on the active tab",
                    "The colour wash and halo. Off leaves a plain line.",
                    "tabGlow",
                    on_off(s.tab_glow),
                ));
                r.push(Row::header("Motion"));
                r.push(Row::new(
                    "Animations",
                    "The notification's fade and the moving progress bar. Off holds them still.",
                    "animations",
                    on_off(s.animations),
                ));
                r.push(Row::new(
                    "Notifications stay for",
                    "Seconds.",
                    "notificationTime",
                    Ctl::Stepper { min: 0.5, max: 15.0, step: 0.5, value: s.notification_time, decimals: 1 },
                ));
                r.push(Row::header("Dragging tabs"));
                r.push(Row::new(
                    "Drag a tab out into a window",
                    "Off: tabs only change places in their strip. The tab menu's Move to new window still works.",
                    "tabTearOff",
                    on_off(s.tab_tear_off),
                ));
                r.push(Row::new(
                    "Carried window",
                    "How solid a tab's window is while you carry it. 100% = no see-through.",
                    "tabDragOpacity",
                    Ctl::Slider { min: 20.0, max: 100.0, step: 5.0, value: s.tab_drag_opacity as f32, suffix: "%", decimals: 0 },
                ));
                r.push(Row::new(
                    "Over a tab strip",
                    "How solid it is while it can be dropped in.",
                    "tabDropOpacity",
                    Ctl::Slider { min: 20.0, max: 100.0, step: 5.0, value: s.tab_drop_opacity as f32, suffix: "%", decimals: 0 },
                ));
                r.push(Row::new(
                    "Drop marker colour",
                    "The mark that shows where the tab lands. Empty = the accent.",
                    "dropMarkerColor",
                    Ctl::Color(s.drop_marker_color.clone()),
                ));
            }
            Page::Schemes => {}
            Page::SchemeEdit(i) => {
                let Some(sc) = s.schemes.get(i) else { return r };
                let tag = format!("scheme:{}", sc.name);
                let g = |mut row: Row| {
                    row.profile = Some(tag.clone());
                    row
                };
                let builtin = wt_config::Settings::is_builtin_scheme(&sc.name);
                let overridden = wt_config::Settings::user_scheme_names().contains(&sc.name);
                r.push(Row::new(
                    "Use as the default scheme",
                    "",
                    "",
                    Ctl::Button(
                        if sc.name == s.color_scheme { "In use" } else { "Use" }.into(),
                        Cmd::SchemeAction { op: "default".into(), name: sc.name.clone() },
                    ),
                ));
                r.push(Row::new(
                    "Duplicate",
                    "Make a copy you can change freely.",
                    "",
                    Ctl::Button("Duplicate".into(), Cmd::SchemeAction { op: "duplicate".into(), name: sc.name.clone() }),
                ));
                let (label, desc, btn) = if builtin {
                    ("Reset to the built-in colours", "Drops your edits of this scheme.", "Reset")
                } else {
                    ("Delete this scheme", "", "Delete")
                };
                if !builtin || overridden {
                    r.push(Row::new(
                        label,
                        desc,
                        "",
                        Ctl::Button(btn.into(), Cmd::SchemeAction { op: "remove".into(), name: sc.name.clone() }),
                    ));
                }
                r.push(Row::header("Colors"));
                if !builtin {
                    r.push(g(Row::new("Name", "", "name", Ctl::Text(sc.name.clone()))));
                }
                r.push(g(Row::new("Foreground", "Default text colour.", "foreground", Ctl::Color(sc.foreground.clone()))));
                r.push(g(Row::new("Background", "", "background", Ctl::Color(sc.background.clone()))));
                r.push(g(Row::new(
                    "Cursor",
                    "Empty = same as the text.",
                    "cursorColor",
                    Ctl::Color(sc.cursor_color.clone().unwrap_or_default()),
                )));
                r.push(g(Row::new(
                    "Selection",
                    "Empty = automatic.",
                    "selectionBackground",
                    Ctl::Color(sc.selection_background.clone().unwrap_or_default()),
                )));
                r.push(Row::header("The 16 palette colors"));
                let names: [(&'static str, &str, &String); 16] = [
                    ("black", "Black", &sc.black),
                    ("red", "Red", &sc.red),
                    ("green", "Green", &sc.green),
                    ("yellow", "Yellow", &sc.yellow),
                    ("blue", "Blue", &sc.blue),
                    ("purple", "Purple", &sc.purple),
                    ("cyan", "Cyan", &sc.cyan),
                    ("white", "White", &sc.white),
                    ("brightBlack", "Bright black", &sc.bright_black),
                    ("brightRed", "Bright red", &sc.bright_red),
                    ("brightGreen", "Bright green", &sc.bright_green),
                    ("brightYellow", "Bright yellow", &sc.bright_yellow),
                    ("brightBlue", "Bright blue", &sc.bright_blue),
                    ("brightPurple", "Bright purple", &sc.bright_purple),
                    ("brightCyan", "Bright cyan", &sc.bright_cyan),
                    ("brightWhite", "Bright white", &sc.bright_white),
                ];
                for (key, label, val) in names {
                    r.push(g(Row::new(label, "", key, Ctl::Color(val.clone()))));
                }
            }
            Page::Shortcuts => {
                r.push(Row::new(
                    "Reset all shortcuts",
                    "Go back to the built-in key bindings.",
                    "",
                    Ctl::Button("Reset".into(), Cmd::ResetShortcuts),
                ));
                r.push(Row::header("Click a shortcut, then press the new keys (Delete removes it, Esc cancels)"));
                for b in &s.actions {
                    if b.is_unbound() {
                        continue;
                    }
                    for c in b.chords() {
                        r.push(Row::new(
                            &wt_config::keys::describe_command(&b.command),
                            "",
                            "",
                            Ctl::Shortcut { shown: c.display(), command: b.command.to_string(), chord: c.config_string() },
                        ));
                    }
                }
            }
            Page::Rendering => {
                r.push(Row::new(
                    "GPU rendering",
                    "Draw with the graphics card. Turn off to use the processor instead: much less memory, slower frames on huge windows.",
                    "renderGpu",
                    on_off(s.render_gpu),
                ));
                r.push(Row::new(
                    "Release idle memory",
                    "Pause idle cursor blinking and release graphics resources when minimised or hidden.",
                    "trimIdleMemory",
                    on_off(s.trim_idle_memory),
                ));
                r.push(Row::new(
                    "Show frame rate",
                    "A live readout in the corner. Also keeps repainting, to measure what your display can sustain.",
                    "showFps",
                    on_off(s.show_fps),
                ));
            }
            Page::Profile(i) => {
                let Some(p) = s.profiles.get(i) else { return r };
                let g = |mut row: Row| {
                    row.profile = Some(p.guid.clone());
                    row
                };
                r.push(g(Row::new("Name", "", "name", Ctl::Text(p.name.clone()))));
                r.push(g(Row::new("Command line", "The program this profile starts.", "commandline", Ctl::Text(p.commandline.clone()))));
                r.push(g(Row::new(
                    "Starting directory",
                    "Leave empty for the current folder.",
                    "startingDirectory",
                    Ctl::Text(p.starting_directory.clone().unwrap_or_default()),
                )));
                let mut schemes = vec![("(use the default)".to_string(), "null".to_string())];
                schemes.extend(self.scheme_options());
                r.push(g(Row::new(
                    "Color scheme",
                    "",
                    "colorScheme",
                    Ctl::Choice(schemes, p.color_scheme.clone().unwrap_or_else(|| "(use the default)".into())),
                )));
                r.push(g(Row::new(
                    "Tab title",
                    "Overrides shell titles. Leave blank to follow the shell. Renamed tabs keep their own name.",
                    "tabTitle",
                    Ctl::Text(p.tab_title.clone().unwrap_or_default()),
                )));
                r.push(g(Row::new(
                    "Icon",
                    "An emoji or a few characters, or the path of a picture (.png, .ico).",
                    "icon",
                    Ctl::Text(p.icon.clone().unwrap_or_default()),
                )));
                r.push(g(Row::new(
                    "Tab color",
                    "A hex colour such as #3E8EF7. Empty = automatic.",
                    "tabColor",
                    Ctl::Text(p.tab_color.clone().unwrap_or_default()),
                )));
                r.push(g(Row::new(
                    "Opacity",
                    "",
                    "opacity",
                    Ctl::Slider {
                        min: 20.0,
                        max: 100.0,
                        step: 5.0,
                        value: p.opacity.unwrap_or(s.window_opacity) as f32,
                        suffix: "%",
                        decimals: 0,
                    },
                )));
                let closes = strs(&["graceful", "always", "never"]);
                r.push(g(Row::new("Close when the program exits", "", "closeOnExit", Ctl::Choice(closes, p.close_on_exit.clone()))));
                r.push(g(Row::new("Hide from the menu", "", "hidden", on_off(p.hidden))));
                r.push(Row::header("Manage"));
                r.push(Row::new(
                    "Duplicate this profile",
                    "Make a copy you can change.",
                    "",
                    Ctl::Button("Duplicate".into(), Cmd::DuplicateProfile(p.guid.clone())),
                ));
                let armed = self.settings_ui.confirm_delete.as_deref() == Some(p.guid.as_str());
                r.push(Row::new(
                    "Delete this profile",
                    "A profile Windows detected (PowerShell, Git Bash...) is hidden instead, as it would come back.",
                    "",
                    Ctl::Button((if armed { "Click again" } else { "Delete" }).into(), Cmd::DeleteProfile(p.guid.clone())),
                ));
            }
        }
        r
    }

    // ------------------------------------------------------------------ layout

    pub(crate) fn settings_geo(&self) -> Geo {
        let s = self.scale();
        let area = self.content_rect();
        let ui = &self.settings_ui;
        let nav_w = (270.0 * s).round().min(area.w * 0.4);
        let nav = Rect::new(area.x, area.y, nav_w, area.h);
        let mut nav_items = Vec::new();
        let mut y = area.y + 16.0 * s - ui.nav_scroll;
        let mut shown_profiles_header = false;
        for (p, _) in self.pages() {
            if matches!(p, Page::Profile(_)) && !shown_profiles_header {
                shown_profiles_header = true;
                y += 30.0 * s;
            }
            nav_items.push((p, Rect::new(nav.x + 10.0 * s, y, nav.w - 20.0 * s, 38.0 * s)));
            y += 40.0 * s;
        }
        let add_profile = Rect::new(nav.x + 10.0 * s, y, nav.w - 20.0 * s, 38.0 * s);
        let open_json = Rect::new(nav.x + 10.0 * s, area.y + area.h - 50.0 * s, nav.w - 20.0 * s, 38.0 * s);
        let content = Rect::new(nav.x + nav.w, area.y, area.w - nav.w, area.h);
        let pad = 44.0 * s;
        let cw = (content.w - pad * 2.0).clamp(240.0 * s, 860.0 * s);
        let x0 = content.x + pad;
        let title_y = content.y + 24.0 * s - ui.scroll;
        let mut y = title_y + 64.0 * s;
        let mut rows = Vec::new();
        let mut schemes = Vec::new();
        if ui.page == Page::Schemes {
            let gap = 12.0 * s;
            let cols = if cw > 560.0 * s { 2 } else { 1 };
            let card_w = (cw - gap * (cols - 1) as f32) / cols as f32;
            let card_h = 96.0 * s;
            for i in 0..self.settings.schemes.len() {
                let (c, r) = (i % cols, i / cols);
                schemes.push((i, Rect::new(x0 + c as f32 * (card_w + gap), y + r as f32 * (card_h + gap), card_w, card_h)));
            }
            // the last card is "new scheme"
            {
                let i = self.settings.schemes.len();
                let (c, r) = (i % cols, i / cols);
                schemes.push((i, Rect::new(x0 + c as f32 * (card_w + gap), y + r as f32 * (card_h + gap), card_w, card_h * 0.6)));
            }
            let nrows = (self.settings.schemes.len() + 1).div_ceil(cols);
            y += nrows as f32 * (card_h + gap);
        } else {
            for row in self.page_rows(ui.page) {
                if matches!(row.ctl, Ctl::Header) {
                    y += 14.0 * s;
                    rows.push(RowGeo {
                        card: Rect::new(x0, y, cw, 30.0 * s),
                        ctl: Rect::default(),
                        dec: Rect::default(),
                        inc: Rect::default(),
                        track: Rect::default(),
                    });
                    y += 36.0 * s;
                    continue;
                }
                let h = if row.desc.is_empty() { 56.0 * s } else { 72.0 * s };
                let card = Rect::new(x0, y, cw, h);
                let (cwid, pad_r) = match &row.ctl {
                    Ctl::Toggle(_) => (96.0 * s, 16.0 * s),
                    Ctl::Choice(..) => (230.0 * s, 16.0 * s),
                    Ctl::Slider { .. } => (270.0 * s, 16.0 * s),
                    Ctl::Stepper { .. } => (170.0 * s, 16.0 * s),
                    Ctl::Text(_) | Ctl::Color(_) => (280.0 * s, 16.0 * s),
                    Ctl::Button(..) => (110.0 * s, 16.0 * s),
                    Ctl::Note(_) => (280.0 * s, 16.0 * s),
                    Ctl::Shortcut { .. } => (230.0 * s, 16.0 * s),
                    Ctl::Header => (0.0, 0.0),
                };
                let ch_h = 32.0 * s;
                let ctl = Rect::new(card.x + card.w - cwid - pad_r, card.y + (card.h - ch_h) / 2.0, cwid, ch_h);
                let bw = 32.0 * s;
                let dec = Rect::new(ctl.x, ctl.y, bw, ctl.h);
                let inc = Rect::new(ctl.x + ctl.w - bw, ctl.y, bw, ctl.h);
                let track = Rect::new(ctl.x, ctl.y, ctl.w - 64.0 * s, ctl.h);
                rows.push(RowGeo { card, ctl, dec, inc, track });
                y += h + 6.0 * s;
            }
        }
        let total_h = (y + ui.scroll) - content.y + 40.0 * s;
        Geo { nav, nav_items, add_profile, open_json, content, rows, schemes, total_h, title_y }
    }

    fn clamp_scroll(&mut self) {
        let geo = self.settings_geo();
        let max = (geo.total_h - geo.content.h).max(0.0);
        self.settings_ui.scroll = self.settings_ui.scroll.clamp(0.0, max);
    }

    fn ensure_visible(&mut self, row: usize) {
        let geo = self.settings_geo();
        let Some(g) = geo.rows.get(row) else { return };
        let s = self.scale();
        if g.card.y < geo.content.y + 70.0 * s {
            self.settings_ui.scroll -= geo.content.y + 70.0 * s - g.card.y;
        } else if g.card.y + g.card.h > geo.content.y + geo.content.h - 20.0 * s {
            self.settings_ui.scroll += g.card.y + g.card.h - (geo.content.y + geo.content.h - 20.0 * s);
        }
        self.clamp_scroll();
    }

    // ------------------------------------------------------------------ drawing

    pub fn draw_settings_page(&self, t: &Target, ch: &Chrome) {
        let s = self.scale();
        let geo = self.settings_geo();
        let ui = &self.settings_ui;
        let fmt = &self.renderer.ui;
        // surfaces
        t.fill_bg(geo.content, ch.base);
        t.fill_bg(geo.nav, ch.frame.blend(ch.base, 0.5));
        t.fill_rect_a(Rect::new(geo.nav.x + geo.nav.w - 1.0, geo.nav.y, 1.0, geo.nav.h), ch.fg, 0.08);

        // navigation
        t.push_clip(Rect::new(geo.nav.x, geo.nav.y, geo.nav.w, geo.open_json.y - geo.nav.y));
        let pages = self.pages();
        let mut drew_header = false;
        for (idx, (page, r)) in geo.nav_items.iter().enumerate() {
            if matches!(page, Page::Profile(_)) && !drew_header {
                drew_header = true;
                self.renderer.text(
                    t,
                    "Profiles",
                    &self.renderer.ui_small,
                    Rect::new(r.x + 12.0 * s, r.y - 30.0 * s, r.w, 26.0 * s),
                    color(ch.fg_dim),
                );
            }
            let selected = *page == ui.page || (*page == Page::Schemes && matches!(ui.page, Page::SchemeEdit(_)));
            let hot = ui.hover == Hot::Nav(idx);
            if selected {
                t.rounded(*r, 5.0 * s, color_a(ch.fg, 0.09));
                t.rounded(Rect::new(r.x + 1.0 * s, r.y + (r.h - 18.0 * s) / 2.0, 3.0 * s, 18.0 * s), 1.5 * s, color(ch.accent));
            } else if hot {
                t.rounded(*r, 5.0 * s, color_a(ch.fg, 0.05));
            }
            let ic = Rect::new(r.x + 12.0 * s, r.y + (r.h - 20.0 * s) / 2.0, 20.0 * s, 20.0 * s);
            let glyph = match page {
                Page::Startup => Some("\u{E7E8}"),
                Page::Interaction => Some("\u{E962}"),
                Page::Appearance => Some("\u{E771}"),
                Page::Schemes => Some("\u{E790}"),
                Page::Rendering => Some("\u{E7F4}"),
                Page::Shortcuts => Some("\u{E765}"),
                Page::Profile(_) | Page::SchemeEdit(_) => None,
            };
            if let Some(g) = glyph {
                self.renderer.centered(t, g, &self.renderer.icons, ic, color(ch.fg));
            } else if let Page::Profile(pi) = page {
                if let Some(p) = self.settings.profiles.get(*pi) {
                    self.draw_menu_icon(t, ic, &crate::menu::profile_icon(p, ch.hues[pi % ch.hues.len()]), ch.fg);
                }
            }
            let label = &pages[idx].1;
            self.renderer.text(
                t,
                &self.fit_text(label, fmt, r.w - 56.0 * s),
                fmt,
                Rect::new(r.x + 44.0 * s, r.y, r.w - 50.0 * s, r.h),
                color(ch.fg),
            );
        }
        {
            let r = geo.add_profile;
            if ui.hover == Hot::AddProfile {
                t.rounded(r, 5.0 * s, color_a(ch.fg, 0.05));
            }
            self.renderer.centered(
                t,
                "\u{E710}",
                &self.renderer.icons,
                Rect::new(r.x + 12.0 * s, r.y + (r.h - 20.0 * s) / 2.0, 20.0 * s, 20.0 * s),
                color(ch.fg),
            );
            self.renderer.text(t, "Add a new profile", fmt, Rect::new(r.x + 44.0 * s, r.y, r.w - 50.0 * s, r.h), color(ch.fg));
        }
        t.pop_clip();
        // "Open JSON file" at the bottom of the sidebar
        let oj = geo.open_json;
        if ui.hover == Hot::OpenJson {
            t.rounded(oj, 5.0 * s, color_a(ch.fg, 0.07));
        }
        self.renderer.centered(
            t,
            "\u{E70F}",
            &self.renderer.icons,
            Rect::new(oj.x + 12.0 * s, oj.y + (oj.h - 20.0 * s) / 2.0, 20.0 * s, 20.0 * s),
            color(ch.fg),
        );
        self.renderer.text(t, "Open JSON file", fmt, Rect::new(oj.x + 44.0 * s, oj.y, oj.w - 50.0 * s, oj.h), color(ch.fg));

        // content
        t.push_clip(geo.content);
        let title = match ui.page {
            Page::SchemeEdit(i) => self.settings.schemes.get(i).map(|c| c.name.clone()).unwrap_or_default(),
            _ => pages.iter().find(|(p, _)| *p == ui.page).map(|(_, n)| n.clone()).unwrap_or_default(),
        };
        let x0 = geo.content.x + 44.0 * s;
        self.renderer.text(
            t,
            &title,
            &self.renderer.ui_title,
            Rect::new(x0, geo.title_y, geo.content.w - 88.0 * s, 56.0 * s),
            color(ch.fg),
        );

        if ui.page == Page::Schemes {
            self.draw_scheme_cards(t, ch, &geo);
        } else {
            let rows = self.page_rows(ui.page);
            for (i, (row, g)) in rows.iter().zip(geo.rows.iter()).enumerate() {
                if g.card.y > geo.content.y + geo.content.h || g.card.y + g.card.h < geo.content.y {
                    continue;
                }
                self.draw_row(t, ch, i, row, g);
            }
        }
        t.pop_clip();

        // scrollbar
        let max = (geo.total_h - geo.content.h).max(0.0);
        if max > 0.0 {
            let track_h = geo.content.h - 8.0 * s;
            let thumb_h = (track_h * geo.content.h / geo.total_h).max(30.0 * s);
            let y = geo.content.y + 4.0 * s + (track_h - thumb_h) * (ui.scroll / max);
            t.rounded(Rect::new(geo.content.x + geo.content.w - 8.0 * s, y, 4.0 * s, thumb_h), 2.0 * s, color_a(ch.fg, 0.28));
        }
    }

    fn draw_row(&self, t: &Target, ch: &Chrome, i: usize, row: &Row, g: &RowGeo) {
        let s = self.scale();
        let ui = &self.settings_ui;
        let fmt = &self.renderer.ui;
        if matches!(row.ctl, Ctl::Header) {
            self.renderer.text(t, &row.title, &self.renderer.ui_head, g.card, color(ch.fg));
            return;
        }
        let focused = ui.focus == i;
        let hot_row = matches!(ui.hover, Hot::Row(j) | Hot::Dec(j) | Hot::Inc(j) if j == i);
        t.rounded(g.card, 6.0 * s, color_a(ch.fg, if hot_row { 0.075 } else { 0.05 }));
        t.stroke_rounded(
            g.card,
            6.0 * s,
            if focused { color(ch.accent) } else { color_a(ch.fg, 0.09) },
            if focused { 1.5 * s } else { 1.0 },
        );
        // title + description
        let text_w = (g.ctl.x - g.card.x - 28.0 * s).max(60.0);
        if row.desc.is_empty() {
            self.renderer.text(
                t,
                &self.fit_text(&row.title, fmt, text_w),
                fmt,
                Rect::new(g.card.x + 16.0 * s, g.card.y, text_w, g.card.h),
                color(ch.fg),
            );
        } else {
            self.renderer.text(
                t,
                &self.fit_text(&row.title, fmt, text_w),
                fmt,
                Rect::new(g.card.x + 16.0 * s, g.card.y + 10.0 * s, text_w, 24.0 * s),
                color(ch.fg),
            );
            let small = &self.renderer.ui_small;
            self.renderer.text(
                t,
                &self.fit_text(&row.desc, small, text_w),
                small,
                Rect::new(g.card.x + 16.0 * s, g.card.y + 34.0 * s, text_w, 24.0 * s),
                color(ch.fg_dim),
            );
        }
        let c = g.ctl;
        match &row.ctl {
            Ctl::Toggle(on) => {
                let sw = Rect::new(c.x + c.w - 44.0 * s, c.y + (c.h - 22.0 * s) / 2.0, 40.0 * s, 22.0 * s);
                self.renderer.text(t, if *on { "On" } else { "Off" }, fmt, Rect::new(c.x, c.y, c.w - 52.0 * s, c.h), color(ch.fg));
                let rtl = Rect::new(c.x, c.y, c.w - 52.0 * s, c.h);
                let _ = rtl;
                if *on {
                    t.rounded(sw, 11.0 * s, color(ch.accent));
                } else {
                    t.rounded(sw, 11.0 * s, color_a(ch.fg, 0.04));
                    t.stroke_rounded(Rect::new(sw.x + 0.5, sw.y + 0.5, sw.w - 1.0, sw.h - 1.0), 11.0 * s, color_a(ch.fg, 0.55), 1.0);
                }
                let d = 12.0 * s;
                let kx = if *on { sw.x + sw.w - d - 5.0 * s } else { sw.x + 5.0 * s };
                t.rounded(
                    Rect::new(kx, sw.y + (sw.h - d) / 2.0, d, d),
                    d / 2.0,
                    if *on { color(Rgb(255, 255, 255)) } else { color_a(ch.fg, 0.8) },
                );
            }
            Ctl::Choice(_, cur) => {
                let hot = ui.hover == Hot::Row(i);
                t.rounded(c, 5.0 * s, color_a(ch.fg, if hot { 0.11 } else { 0.07 }));
                t.stroke_rounded(c, 5.0 * s, color_a(ch.fg, 0.14), 1.0);
                self.renderer.text(
                    t,
                    &self.fit_text(cur, fmt, c.w - 44.0 * s),
                    fmt,
                    Rect::new(c.x + 12.0 * s, c.y, c.w - 40.0 * s, c.h),
                    color(ch.fg),
                );
                self.renderer.centered(
                    t,
                    "\u{E70D}",
                    &self.renderer.icons,
                    Rect::new(c.x + c.w - 32.0 * s, c.y, 24.0 * s, c.h),
                    color(ch.fg_dim),
                );
            }
            Ctl::Slider { min, max, value, suffix, decimals, .. } => {
                let frac = ((value - min) / (max - min)).clamp(0.0, 1.0);
                let ty = g.track.y + g.track.h / 2.0;
                let tr = Rect::new(g.track.x + 8.0 * s, ty - 2.0 * s, g.track.w - 16.0 * s, 4.0 * s);
                t.rounded(tr, 2.0 * s, color_a(ch.fg, 0.22));
                t.rounded(Rect::new(tr.x, tr.y, tr.w * frac, tr.h), 2.0 * s, color(ch.accent));
                let d = 18.0 * s;
                let kx = tr.x + tr.w * frac - d / 2.0;
                let dragging = ui.drag == Some(i);
                t.rounded(Rect::new(kx, ty - d / 2.0, d, d), d / 2.0, color_a(ch.fg, 0.9));
                t.rounded(
                    Rect::new(kx + 4.0 * s, ty - d / 2.0 + 4.0 * s, d - 8.0 * s, d - 8.0 * s),
                    (d - 8.0 * s) / 2.0,
                    color(if dragging { ch.accent.blend(Rgb(255, 255, 255), 0.25) } else { ch.accent }),
                );
                let label = format!("{:.*}{}", decimals, value, suffix);
                self.renderer.text(t, &label, fmt, Rect::new(g.track.x + g.track.w + 8.0 * s, c.y, 60.0 * s, c.h), color(ch.fg_dim));
            }
            Ctl::Stepper { value, decimals, .. } => {
                for (rect, glyph, hot) in [(g.dec, "\u{E738}", ui.hover == Hot::Dec(i)), (g.inc, "\u{E710}", ui.hover == Hot::Inc(i))] {
                    t.rounded(rect, 5.0 * s, color_a(ch.fg, if hot { 0.13 } else { 0.07 }));
                    t.stroke_rounded(rect, 5.0 * s, color_a(ch.fg, 0.14), 1.0);
                    self.renderer.centered(t, glyph, &self.renderer.icons, rect, color(ch.fg));
                }
                let mid = Rect::new(g.dec.x + g.dec.w, c.y, c.w - g.dec.w * 2.0, c.h);
                self.renderer.centered(t, &format!("{:.*}", decimals, value), fmt, mid, color(ch.fg));
            }
            Ctl::Text(val) | Ctl::Color(val) => {
                let editing = ui.edit.as_ref().is_some_and(|(r, _)| *r == i);
                t.rounded(c, 5.0 * s, color_a(ch.fg, if editing { 0.12 } else { 0.07 }));
                t.stroke_rounded(
                    c,
                    5.0 * s,
                    if editing { color(ch.accent) } else { color_a(ch.fg, 0.14) },
                    if editing { 1.5 * s } else { 1.0 },
                );
                let mut inner = Rect::new(c.x + 10.0 * s, c.y, c.w - 20.0 * s, c.h);
                if matches!(row.ctl, Ctl::Color(_)) {
                    let shown = if editing { ui.edit.as_ref().map(|e| e.1.clone()).unwrap_or_default() } else { val.clone() };
                    let sw = Rect::new(c.x + 8.0 * s, c.y + 6.0 * s, 20.0 * s, c.h - 12.0 * s);
                    match wt_term::Rgb::from_hex(shown.trim()) {
                        Some(rgb) => {
                            t.rounded(sw, 4.0 * s, color(rgb));
                            t.stroke_rounded(sw, 4.0 * s, color_a(ch.fg, 0.3), 1.0);
                        }
                        None => t.stroke_rounded(sw, 4.0 * s, color_a(ch.fg, 0.3), 1.0),
                    }
                    inner = Rect::new(c.x + 38.0 * s, c.y, c.w - 48.0 * s, c.h);
                }
                if editing {
                    let txt = &ui.edit.as_ref().unwrap().1;
                    let shown = self.fit_tail(txt, fmt, inner.w - 4.0);
                    self.renderer.text(t, &shown, fmt, inner, color(ch.fg));
                    if self.blink_on {
                        let cx = inner.x + self.renderer.text_width(&shown, fmt);
                        t.fill_rect(Rect::new(cx, c.y + 7.0 * s, 1.5 * s, c.h - 14.0 * s), ch.fg);
                    }
                } else {
                    let (txt, col) =
                        if val.is_empty() { ("(empty)".to_string(), ch.fg_dim) } else { (self.fit_text(val, fmt, inner.w), ch.fg) };
                    self.renderer.text(t, &txt, fmt, inner, color(col));
                }
            }
            Ctl::Button(label, _) => {
                let hot = ui.hover == Hot::Row(i);
                t.rounded(c, 5.0 * s, color(if hot { ch.accent.blend(Rgb(255, 255, 255), 0.15) } else { ch.accent }));
                self.renderer.centered(t, label, fmt, c, color(Rgb(255, 255, 255)));
            }
            Ctl::Note(txt) => {
                let w = self.renderer.text_width(txt, fmt).min(c.w);
                self.renderer.text(t, &self.fit_text(txt, fmt, c.w), fmt, Rect::new(c.x + c.w - w, c.y, w + 4.0, c.h), color(ch.fg_dim));
            }
            Ctl::Shortcut { shown, .. } => {
                let capturing = ui.capture == Some(i);
                t.rounded(c, 5.0 * s, color_a(ch.fg, if capturing { 0.12 } else { 0.07 }));
                t.stroke_rounded(
                    c,
                    5.0 * s,
                    if capturing { color(ch.accent) } else { color_a(ch.fg, 0.14) },
                    if capturing { 1.5 * s } else { 1.0 },
                );
                let (txt, col) = if capturing { ("Press the new shortcut...", ch.accent) } else { (shown.as_str(), ch.fg) };
                self.renderer.centered(t, txt, fmt, c, color(col));
            }
            Ctl::Header => {}
        }
    }

    /// The end of `text` that fits in `max_w` (so the caret stays visible while typing).
    fn fit_tail(&self, text: &str, fmt: &windows::Win32::Graphics::DirectWrite::IDWriteTextFormat, max_w: f32) -> String {
        let mut start = 0;
        let chars: Vec<char> = text.chars().collect();
        while start < chars.len() && self.renderer.text_width(&chars[start..].iter().collect::<String>(), fmt) > max_w {
            start += 1;
        }
        chars[start..].iter().collect()
    }

    fn draw_scheme_cards(&self, t: &Target, ch: &Chrome, geo: &Geo) {
        let s = self.scale();
        let ui = &self.settings_ui;
        for (i, r) in &geo.schemes {
            if r.y > geo.content.y + geo.content.h || r.y + r.h < geo.content.y {
                continue;
            }
            if *i == self.settings.schemes.len() {
                let hot = ui.hover == Hot::NewScheme;
                t.rounded(*r, 8.0 * s, color_a(ch.fg, if hot { 0.085 } else { 0.04 }));
                t.stroke_rounded(*r, 8.0 * s, color_a(ch.fg, 0.2), 1.0);
                self.renderer.centered(t, "+  New color scheme", &self.renderer.ui, *r, color(ch.fg));
                continue;
            }
            let sc = &self.settings.schemes[*i];
            let selected = sc.name == self.settings.color_scheme;
            let hot = ui.hover == Hot::Scheme(*i);
            t.rounded(*r, 8.0 * s, color_a(ch.fg, if hot { 0.085 } else { 0.05 }));
            t.stroke_rounded(
                *r,
                8.0 * s,
                if selected { color(ch.accent) } else { color_a(ch.fg, 0.09) },
                if selected { 2.0 * s } else { 1.0 },
            );
            // preview tile in the scheme's own colours
            let theme = crate::util::theme_from_scheme(sc);
            let pv = Rect::new(r.x + r.w - 118.0 * s, r.y + 10.0 * s, 108.0 * s, r.h - 20.0 * s);
            t.rounded(pv, 5.0 * s, color(theme.bg));
            self.renderer.text(t, "Aa", &self.renderer.ui_head, Rect::new(pv.x + 10.0 * s, pv.y, 50.0 * s, pv.h * 0.55), color(theme.fg));
            for (k, c) in [1usize, 2, 3, 4, 5, 6].iter().enumerate() {
                let d = 11.0 * s;
                t.rounded(
                    Rect::new(pv.x + 10.0 * s + k as f32 * (d + 3.0 * s), pv.y + pv.h - d - 9.0 * s, d, d),
                    d / 2.0,
                    color(theme.ansi[*c]),
                );
            }
            self.renderer.text(
                t,
                &self.fit_text(&sc.name, &self.renderer.ui, r.w - 150.0 * s),
                &self.renderer.ui,
                Rect::new(r.x + 16.0 * s, r.y + 8.0 * s, r.w - 140.0 * s, 28.0 * s),
                color(ch.fg),
            );
            // the 16 palette colours as a strip
            let sw = ((r.w - 150.0 * s - 16.0 * s) / 16.0).min(14.0 * s);
            for (k, &swatch) in theme.ansi.iter().enumerate() {
                t.rounded(Rect::new(r.x + 16.0 * s + k as f32 * (sw + 1.5 * s), r.y + 44.0 * s, sw, 16.0 * s), 2.0 * s, color(swatch));
            }
            let edit_hot = ui.hover == Hot::SchemeEdit(*i);
            self.renderer.text(
                t,
                "Edit",
                &self.renderer.ui_small,
                Rect::new(r.x + 100.0 * s, r.y + r.h - 28.0 * s, 70.0 * s, 22.0 * s),
                color(if edit_hot { ch.accent } else { ch.fg_dim }),
            );
            if selected {
                self.renderer.text(
                    t,
                    "Default",
                    &self.renderer.ui_small,
                    Rect::new(r.x + 16.0 * s, r.y + r.h - 28.0 * s, 90.0 * s, 22.0 * s),
                    color(ch.accent),
                );
            }
        }
    }

    // ------------------------------------------------------------------ applying values

    /// Write one setting (global, or for one profile) and apply it.
    pub fn set_setting(&mut self, profile: Option<&str>, key: &str, raw: &str) {
        let result = match (profile, key) {
            (Some(p), k) => wt_config::Settings::write_profile_key(p, k, raw),
            (None, k) if k.starts_with("font.") => {
                let f = &self.settings.font;
                let mut v = serde_json::json!({ "face": f.face, "size": f.size, "weight": f.weight, "lineHeight": f.line_height, "ligatures": f.ligatures });
                v[&k[5..]] = serde_json::from_str(raw).unwrap_or(serde_json::Value::Null);
                wt_config::Settings::write_key("font", &v.to_string())
            }
            (None, k) => wt_config::Settings::write_key(k, raw),
        };
        match result {
            Ok(()) => self.reload_settings(false),
            Err(e) => self.toast(&format!("Could not save {key}: {e}")),
        }
    }

    fn commit_ctl(&mut self, row_idx: usize, raw: String) {
        let rows = self.page_rows(self.settings_ui.page);
        let Some(row) = rows.get(row_idx) else { return };
        let profile = row.profile.clone();
        if let Some(name) = profile.as_deref().and_then(|p| p.strip_prefix("scheme:")) {
            let name = name.to_string();
            let key = row.key;
            match wt_config::Settings::set_scheme_key(&name, key, &raw) {
                Ok(()) => {
                    let renamed = key == "name" && serde_json::from_str::<String>(&raw).is_ok_and(|n| n != name);
                    if renamed && self.settings.color_scheme == name {
                        if let Ok(n) = serde_json::from_str::<String>(&raw) {
                            let _ = wt_config::Settings::write_key("colorScheme", &q(&n));
                        }
                    }
                    self.reload_settings(false);
                    if renamed {
                        self.after_scheme_change(serde_json::from_str::<String>(&raw).ok());
                    }
                }
                Err(e) => self.toast(&format!("Could not save the colour: {e}")),
            }
            return;
        }
        self.set_setting(profile.as_deref(), row.key, &raw);
    }

    fn number_raw(v: f32, decimals: usize) -> String {
        if decimals == 0 {
            (v.round() as i64).to_string()
        } else {
            format!("{:.*}", decimals, v)
        }
    }

    fn activate(&mut self, i: usize, geo_ctl: Rect) {
        let rows = self.page_rows(self.settings_ui.page);
        let Some(row) = rows.get(i) else { return };
        self.settings_ui.focus = i;
        if row.key == "tabPosition" {
            self.open_layout();
            return;
        }
        match &row.ctl {
            Ctl::Toggle(on) => self.commit_ctl(i, (!on).to_string()),
            Ctl::Choice(opts, cur) => {
                let key = row.key;
                let profile = row.profile.clone();
                if opts.len() > 10 {
                    let items: Vec<(String, Cmd)> = opts
                        .iter()
                        .map(|(l, raw)| {
                            (
                                if l == cur { format!("●  {l}") } else { format!("    {l}") },
                                Cmd::SetKey { profile: profile.clone(), key: key.to_string(), raw: raw.clone() },
                            )
                        })
                        .collect();
                    let sel = opts.iter().position(|(l, _)| l == cur).unwrap_or(0);
                    self.overlay =
                        Overlay::List { title: row.title.clone(), query: String::new(), show_input: true, items, sel, anchor: None };
                    self.invalidate();
                } else {
                    let items: Vec<MenuItem> = opts
                        .iter()
                        .map(|(l, raw)| {
                            MenuItem::new(
                                l.clone(),
                                if l == cur { MenuIcon::Glyph("\u{E73E}") } else { MenuIcon::None },
                                Cmd::SetKey { profile: profile.clone(), key: key.to_string(), raw: raw.clone() },
                            )
                        })
                        .collect();
                    self.open_menu(items, Rect::new(geo_ctl.x, geo_ctl.y, geo_ctl.w, geo_ctl.h - 4.0));
                }
            }
            Ctl::Text(v) | Ctl::Color(v) => self.settings_ui.edit = Some((i, v.clone())),
            Ctl::Shortcut { .. } => self.settings_ui.capture = Some(i),
            Ctl::Button(_, cmd) => {
                let cmd = cmd.clone();
                self.run_cmd(cmd);
            }
            _ => {}
        }
        self.invalidate();
    }

    /// Buttons on the scheme editor page (and the gallery's "new scheme" card).
    pub fn scheme_action(&mut self, op: &str, name: &str) {
        match op {
            "default" => self.set_setting(None, "colorScheme", &q(name)),
            "duplicate" => match wt_config::Settings::duplicate_scheme(name) {
                Ok(new) => {
                    self.reload_settings(false);
                    self.after_scheme_change(Some(new));
                }
                Err(e) => self.toast(&format!("Could not copy the scheme: {e}")),
            },
            "remove" => {
                let builtin = wt_config::Settings::is_builtin_scheme(name);
                match wt_config::Settings::remove_scheme(name) {
                    Ok(()) => {
                        if !builtin && self.settings.color_scheme == name {
                            let _ = wt_config::Settings::write_key("colorScheme", "\"Campbell\"");
                        }
                        self.reload_settings(false);
                        if builtin {
                            self.after_scheme_change(Some(name.to_string()));
                        } else {
                            self.settings_ui.page = Page::Schemes;
                            self.settings_ui.scroll = 0.0;
                        }
                    }
                    Err(e) => self.toast(&format!("Could not remove it: {e}")),
                }
            }
            _ => {}
        }
        self.invalidate();
    }

    /// Open the editor on the scheme called `name`.
    fn after_scheme_change(&mut self, name: Option<String>) {
        if let Some(n) = name {
            if let Some(i) = self.settings.schemes.iter().position(|c| c.name == n) {
                self.settings_ui.page = Page::SchemeEdit(i);
                self.settings_ui.scroll = 0.0;
                self.settings_ui.focus = 0;
            }
        }
    }

    pub fn add_profile_cmd(&mut self) {
        match wt_config::Settings::add_profile("New profile", "cmd.exe") {
            Ok(guid) => self.after_profile_change(Some(guid)),
            Err(e) => self.toast(&format!("Could not add the profile: {e}")),
        }
    }

    pub fn duplicate_profile_cmd(&mut self, id: &str) {
        match wt_config::Settings::duplicate_profile(id) {
            Ok(guid) => self.after_profile_change(Some(guid)),
            Err(e) => self.toast(&format!("Could not duplicate the profile: {e}")),
        }
    }

    pub fn delete_profile_cmd(&mut self, id: &str) {
        if self.settings_ui.confirm_delete.as_deref() != Some(id) {
            self.settings_ui.confirm_delete = Some(id.to_string());
            self.invalidate();
            return;
        }
        self.settings_ui.confirm_delete = None;
        match wt_config::Settings::remove_profile(id) {
            Ok(()) => {
                self.after_profile_change(None);
                self.settings_ui.page = Page::Startup;
            }
            Err(e) => self.toast(&format!("Could not delete the profile: {e}")),
        }
    }

    pub fn reset_shortcuts_cmd(&mut self) {
        match wt_config::Settings::reset_bindings() {
            Ok(()) => {
                self.reload_settings(false);
                self.toast("Shortcuts reset to the defaults");
            }
            Err(e) => self.toast(&format!("Could not reset the shortcuts: {e}")),
        }
    }

    /// After the profile list changed: reload, and go to the profile `select` if given.
    fn after_profile_change(&mut self, select: Option<String>) {
        self.reload_settings(false);
        if let Some(g) = select {
            if let Some(i) = self.settings.profiles.iter().position(|p| p.guid == g) {
                self.settings_ui.page = Page::Profile(i);
                self.settings_ui.scroll = 0.0;
                self.settings_ui.focus = 0;
            }
        }
        self.invalidate();
    }

    fn finish_edit(&mut self, commit: bool) {
        if let Some((i, text)) = self.settings_ui.edit.take() {
            if commit {
                let rows = self.page_rows(self.settings_ui.page);
                if let Some(row) = rows.get(i) {
                    let is_profile_opt = row.profile.is_some() && matches!(row.key, "startingDirectory" | "tabTitle" | "tabColor" | "icon");
                    let is_scheme = row.profile.as_deref().is_some_and(|p| p.starts_with("scheme:"));
                    if !is_scheme && row.profile.is_none() && matches!(row.ctl, Ctl::Color(_)) {
                        // a colour of the window itself: empty means "work it out"
                        let t = text.trim();
                        if t.is_empty() {
                            self.commit_ctl(i, q(""));
                        } else if let Some(c) = wt_term::Rgb::from_hex(t) {
                            self.commit_ctl(i, q(&format!("#{:02X}{:02X}{:02X}", c.0, c.1, c.2)));
                        } else {
                            self.toast("A colour looks like #1E2030");
                        }
                        self.invalidate();
                        return;
                    }
                    if is_scheme && matches!(row.ctl, Ctl::Color(_)) {
                        let t = text.trim();
                        if t.is_empty() && matches!(row.key, "cursorColor" | "selectionBackground") {
                            self.commit_ctl(i, "null".into());
                        } else if let Some(c) = wt_term::Rgb::from_hex(t) {
                            self.commit_ctl(i, q(&format!("#{:02X}{:02X}{:02X}", c.0, c.1, c.2)));
                        } else {
                            self.toast("A colour looks like #1E2030");
                        }
                        self.invalidate();
                        return;
                    }
                    let raw =
                        if is_profile_opt && text.trim().is_empty() { "null".to_string() } else { q(text.trim_end_matches(['\r', '\n'])) };
                    if row.key == "tabColor" && raw != "null" && wt_term::Rgb::from_hex(text.trim()).is_none() {
                        self.toast("Tab color must look like #3E8EF7");
                    } else if row.key == "name" && text.trim().is_empty() {
                        self.toast("A profile needs a name");
                    } else {
                        self.commit_ctl(i, raw);
                    }
                }
            }
            self.invalidate();
        }
    }

    fn slider_from_x(&mut self, i: usize, x: f32) {
        let geo = self.settings_geo();
        let rows = self.page_rows(self.settings_ui.page);
        let (Some(g), Some(row)) = (geo.rows.get(i), rows.get(i)) else { return };
        if let Ctl::Slider { min, max, step, value, decimals, .. } = &row.ctl {
            let s = self.scale();
            let (x0, w) = (g.track.x + 8.0 * s, g.track.w - 16.0 * s);
            let frac = ((x - x0) / w).clamp(0.0, 1.0);
            let v = ((min + frac * (max - min)) / step).round() * step;
            let v = v.clamp(*min, *max);
            if (v - value).abs() > f32::EPSILON {
                self.commit_ctl(i, Self::number_raw(v, *decimals));
            }
        }
    }

    fn step_value(&mut self, i: usize, dir: f32) {
        let rows = self.page_rows(self.settings_ui.page);
        let Some(row) = rows.get(i) else { return };
        match &row.ctl {
            Ctl::Stepper { min, max, step, value, decimals } => {
                let v = (value + dir * step).clamp(*min, *max);
                if (v - value).abs() > f32::EPSILON {
                    self.commit_ctl(i, Self::number_raw(v, *decimals));
                }
            }
            Ctl::Slider { min, max, step, value, decimals, .. } => {
                let v = (value + dir * step).clamp(*min, *max);
                if (v - value).abs() > f32::EPSILON {
                    self.commit_ctl(i, Self::number_raw(v, *decimals));
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------ input

    fn settings_hit(&self, x: f32, y: f32) -> Hot {
        let geo = self.settings_geo();
        if geo.open_json.contains(x, y) {
            return Hot::OpenJson;
        }
        if x < geo.nav.x + geo.nav.w {
            if y < geo.open_json.y {
                if geo.add_profile.contains(x, y) {
                    return Hot::AddProfile;
                }
                if let Some(i) = geo.nav_items.iter().position(|(_, r)| r.contains(x, y)) {
                    return Hot::Nav(i);
                }
            }
            return Hot::None;
        }
        if !geo.content.contains(x, y) {
            return Hot::None;
        }
        if self.settings_ui.page == Page::Schemes {
            let s = self.scale();
            let n = self.settings.schemes.len();
            return geo
                .schemes
                .iter()
                .find(|(_, r)| r.contains(x, y))
                .map(|(i, r)| {
                    if *i == n {
                        Hot::NewScheme
                    } else if Rect::new(r.x + 100.0 * s, r.y + r.h - 32.0 * s, 70.0 * s, 28.0 * s).contains(x, y) {
                        Hot::SchemeEdit(*i)
                    } else {
                        Hot::Scheme(*i)
                    }
                })
                .unwrap_or(Hot::None);
        }
        let rows = self.page_rows(self.settings_ui.page);
        for (i, (row, g)) in rows.iter().zip(geo.rows.iter()).enumerate() {
            if !row.focusable() || !g.card.contains(x, y) {
                continue;
            }
            if let Ctl::Stepper { .. } = row.ctl {
                if g.dec.contains(x, y) {
                    return Hot::Dec(i);
                }
                if g.inc.contains(x, y) {
                    return Hot::Inc(i);
                }
            }
            return Hot::Row(i);
        }
        Hot::None
    }

    pub fn settings_mouse_move(&mut self, x: f32, y: f32) {
        if let Some(i) = self.settings_ui.drag {
            self.slider_from_x(i, x);
            return;
        }
        let h = self.settings_hit(x, y);
        if h != self.settings_ui.hover {
            self.settings_ui.hover = h;
            self.invalidate();
        }
    }

    pub fn settings_mouse_up(&mut self) {
        self.settings_ui.drag = None;
    }

    pub fn settings_mouse_down(&mut self, x: f32, y: f32) {
        let hit = self.settings_hit(x, y);
        self.settings_ui.capture = None;
        if !matches!(hit, Hot::Row(_)) {
            self.settings_ui.confirm_delete = None;
        }
        // clicking anywhere else finishes a text edit
        if !matches!(hit, Hot::Row(i) if self.settings_ui.edit.as_ref().is_some_and(|(e, _)| *e == i)) {
            self.finish_edit(true);
        }
        match hit {
            Hot::Nav(i) => {
                if let Some((p, _)) = self.pages().get(i) {
                    self.settings_ui.page = *p;
                    self.settings_ui.scroll = 0.0;
                    self.settings_ui.focus = 0;
                }
            }
            Hot::OpenJson => self.run_action(wt_config::Action::OpenSettings),
            Hot::AddProfile => self.run_cmd(Cmd::AddProfile),
            Hot::SchemeEdit(i) => {
                self.settings_ui.page = Page::SchemeEdit(i);
                self.settings_ui.scroll = 0.0;
                self.settings_ui.focus = 0;
            }
            Hot::NewScheme => {
                let base = self.settings.color_scheme.clone();
                self.scheme_action("duplicate", &base);
            }
            Hot::Scheme(i) => {
                if let Some(sc) = self.settings.schemes.get(i) {
                    let name = sc.name.clone();
                    self.set_setting(None, "colorScheme", &q(&name));
                }
            }
            Hot::Dec(i) => self.step_value(i, -1.0),
            Hot::Inc(i) => self.step_value(i, 1.0),
            Hot::Row(i) => {
                let geo = self.settings_geo();
                let rows = self.page_rows(self.settings_ui.page);
                if let (Some(g), Some(row)) = (geo.rows.get(i), rows.get(i)) {
                    if let Ctl::Slider { .. } = row.ctl {
                        if g.track.contains(x, y) || g.ctl.contains(x, y) {
                            self.settings_ui.focus = i;
                            self.settings_ui.drag = Some(i);
                            self.slider_from_x(i, x);
                        }
                    } else if matches!(row.ctl, Ctl::Toggle(_))
                        || g.ctl.contains(x, y)
                        || matches!(row.ctl, Ctl::Text(_) | Ctl::Color(_)) && g.card.contains(x, y)
                    {
                        // a toggle responds across the whole card; other controls only on the control
                        let already_editing = self.settings_ui.edit.as_ref().is_some_and(|(e, _)| *e == i);
                        if !already_editing {
                            self.activate(i, g.ctl);
                        }
                    } else {
                        self.settings_ui.focus = i;
                    }
                }
            }
            Hot::None => {}
        }
        self.invalidate();
    }

    pub fn settings_wheel(&mut self, delta: i32, x: f32) {
        let s = self.scale();
        let geo = self.settings_geo();
        let step = delta as f32 / 120.0 * 64.0 * s * self.settings.scroll_sensitivity.max(0.5);
        if x < geo.nav.x + geo.nav.w {
            let max = ((geo.add_profile.y + geo.add_profile.h + self.settings_ui.nav_scroll) - geo.open_json.y + 20.0 * s).max(0.0);
            self.settings_ui.nav_scroll = (self.settings_ui.nav_scroll - step).clamp(0.0, max);
        } else {
            self.settings_ui.scroll -= step;
            self.clamp_scroll();
        }
        self.invalidate();
    }

    pub fn settings_char(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        if let Some((_, text)) = self.settings_ui.edit.as_mut() {
            text.push(ch);
            self.invalidate();
        }
    }

    /// Keys while the settings tab is active. True = handled (otherwise global shortcuts run).
    pub fn settings_key(&mut self, vk: u16, mods: crate::input::Mods) -> bool {
        let v = VIRTUAL_KEY(vk);
        if let Some(ci) = self.settings_ui.capture {
            self.swallow_char = true;
            if matches!(
                v,
                VK_CONTROL
                    | VK_SHIFT
                    | VK_MENU
                    | VK_LWIN
                    | VK_RWIN
                    | VK_LCONTROL
                    | VK_RCONTROL
                    | VK_LSHIFT
                    | VK_RSHIFT
                    | VK_LMENU
                    | VK_RMENU
            ) {
                return true; // wait for the real key
            }
            let rows = self.page_rows(self.settings_ui.page);
            self.settings_ui.capture = None;
            if v != VK_ESCAPE {
                if let Some(Row { ctl: Ctl::Shortcut { command, chord, .. }, .. }) = rows.get(ci) {
                    let new = if matches!(v, VK_DELETE | VK_BACK) && !mods.ctrl && !mods.alt {
                        Some(None)
                    } else {
                        crate::events::vk_name(vk, mods.shift).map(|k| {
                            Some(
                                wt_config::KeyChord { ctrl: mods.ctrl, shift: mods.shift, alt: mods.alt, win: false, key: k }
                                    .config_string(),
                            )
                        })
                    };
                    if let Some(new) = new {
                        match wt_config::Settings::set_binding(command, chord, new.as_deref()) {
                            Ok(()) => self.reload_settings(false),
                            Err(e) => self.toast(&format!("Could not save the shortcut: {e}")),
                        }
                    } else {
                        self.toast("That key cannot be used in a shortcut");
                    }
                }
            }
            self.invalidate();
            return true;
        }
        // text editing takes nearly everything
        if self.settings_ui.edit.is_some() {
            if mods.ctrl && !mods.alt {
                if vk == b'V' as u16 {
                    if let Some(t) = crate::clipboard::get_text(self.hwnd) {
                        let first = t.lines().next().unwrap_or("").to_string();
                        if let Some((_, text)) = self.settings_ui.edit.as_mut() {
                            text.push_str(&first);
                        }
                    }
                    self.swallow_char = true;
                    self.invalidate();
                    return true;
                }
                return false; // other shortcuts (new tab, ...) still work
            }
            self.swallow_char = matches!(v, VK_RETURN | VK_ESCAPE | VK_BACK | VK_TAB | VK_DELETE);
            match v {
                VK_RETURN => self.finish_edit(true),
                VK_ESCAPE => self.finish_edit(false),
                VK_BACK => {
                    if let Some((_, text)) = self.settings_ui.edit.as_mut() {
                        if mods.ctrl {
                            text.clear();
                        } else {
                            text.pop();
                        }
                    }
                }
                _ => {}
            }
            self.invalidate();
            return true;
        }
        if mods.ctrl || mods.alt {
            return false;
        }
        let rows = self.page_rows(self.settings_ui.page);
        let n = rows.len();
        let focusable: Vec<usize> = (0..n).filter(|&i| rows[i].focusable()).collect();
        let cur = self.settings_ui.focus;
        let pos = focusable.iter().position(|&i| i == cur);
        let mut handled = true;
        self.swallow_char = true;
        match v {
            VK_DOWN | VK_TAB if !mods.shift => {
                if let Some(&next) = focusable.get(pos.map_or(0, |p| p + 1)).or(focusable.first()) {
                    self.settings_ui.focus = next;
                    self.ensure_visible(next);
                }
            }
            VK_UP | VK_TAB => {
                let prev = match pos {
                    Some(p) if p > 0 => focusable.get(p - 1),
                    _ => focusable.last(),
                };
                if let Some(&prev) = prev {
                    self.settings_ui.focus = prev;
                    self.ensure_visible(prev);
                }
            }
            VK_NEXT => {
                self.settings_ui.scroll += self.content_rect().h * 0.8;
                self.clamp_scroll();
            }
            VK_PRIOR => {
                self.settings_ui.scroll -= self.content_rect().h * 0.8;
                self.clamp_scroll();
            }
            VK_HOME => {
                self.settings_ui.scroll = 0.0;
            }
            VK_END => {
                self.settings_ui.scroll = f32::MAX;
                self.clamp_scroll();
            }
            VK_LEFT => self.step_value(cur, -1.0),
            VK_RIGHT => self.step_value(cur, 1.0),
            VK_RETURN | VK_SPACE => {
                let geo = self.settings_geo();
                if let Some(g) = geo.rows.get(cur) {
                    self.activate(cur, g.ctl);
                }
            }
            _ => {
                self.swallow_char = false;
                handled = false;
            }
        }
        self.invalidate();
        handled
    }
}
