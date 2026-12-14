//! Key chords, actions and the default key bindings.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
    Previous,
    Next,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDirection {
    Auto,
    Right,
    Down,
    Left,
    Up,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    NewTab {
        profile: Option<String>,
    },
    NewWindow,
    DuplicateTab,
    CloseTab,
    ClosePane,
    CloseOtherTabs,
    NextTab,
    PrevTab,
    SwitchToTab(usize),
    SplitPane {
        direction: SplitDirection,
        profile: Option<String>,
    },
    MoveFocus(Direction),
    ResizePane(Direction),
    SwapPane(Direction),
    TogglePaneZoom,
    ToggleBroadcast,
    ToggleFullscreen,
    Copy,
    Paste,
    SelectAll,
    Find,
    FindNext,
    FindPrev,
    ScrollLines(i32),
    ScrollPage(i32),
    ScrollToTop,
    ScrollToBottom,
    ScrollToMark(Direction),
    ClearBuffer,
    ResetTerminal,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    OpenSettings,
    /// The in-app settings menu.
    SettingsMenu,
    CommandPalette,
    RenameTab,
    TabPosition,
    /// Open the tab colour picker.
    TabColor,
    SendInput(String),
    Quit,
    Unbound,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
    /// Lower-case canonical key name ("t", "tab", "up", "f11", "plus", ...).
    pub key: String,
}

impl KeyChord {
    pub fn new(key: &str, ctrl: bool, shift: bool, alt: bool) -> KeyChord {
        KeyChord { ctrl, shift, alt, win: false, key: key.to_ascii_lowercase() }
    }

    /// How a shortcut is shown in menus: "Ctrl+Shift+T".
    pub fn display(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".into());
        }
        if self.alt {
            parts.push("Alt".into());
        }
        if self.shift {
            parts.push("Shift".into());
        }
        if self.win {
            parts.push("Win".into());
        }
        let k = match self.key.as_str() {
            "plus" => "+".to_string(),
            "minus" => "-".to_string(),
            "comma" => ",".to_string(),
            "equals" => "=".to_string(),
            "pageup" => "PgUp".to_string(),
            "pagedown" => "PgDn".to_string(),
            s if s.chars().count() == 1 => s.to_uppercase(),
            s => {
                let mut c = s.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            }
        };
        parts.push(k);
        parts.join("+")
    }

    /// The form stored in settings.json: "ctrl+shift+t".
    pub fn config_string(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("ctrl");
        }
        if self.shift {
            parts.push("shift");
        }
        if self.alt {
            parts.push("alt");
        }
        if self.win {
            parts.push("win");
        }
        parts.push(&self.key);
        parts.join("+")
    }

    pub fn parse(s: &str) -> Option<KeyChord> {
        let mut c = KeyChord { ctrl: false, shift: false, alt: false, win: false, key: String::new() };
        // Split on '+' but allow a literal "+" key as in "ctrl++" (rare; we use "plus").
        for part in s.split('+').map(|p| p.trim().to_ascii_lowercase()) {
            match part.as_str() {
                "ctrl" | "control" => c.ctrl = true,
                "shift" => c.shift = true,
                "alt" | "menu" => c.alt = true,
                "win" | "windows" | "super" => c.win = true,
                "" => {}
                k => {
                    if !c.key.is_empty() {
                        return None;
                    }
                    c.key = canonical_key(k);
                }
            }
        }
        if c.key.is_empty() {
            None
        } else {
            Some(c)
        }
    }
}

fn canonical_key(k: &str) -> String {
    match k {
        "+" | "plus" | "add" => "plus",
        "-" | "minus" | "subtract" | "hyphen" => "minus",
        "," | "comma" => "comma",
        "." | "period" => "period",
        "=" | "equals" => "equals",
        "pgup" | "pageup" | "prior" => "pageup",
        "pgdn" | "pagedown" | "next" => "pagedown",
        "esc" | "escape" => "escape",
        "return" | "enter" => "enter",
        "del" | "delete" => "delete",
        "ins" | "insert" => "insert",
        "spacebar" | "space" => "space",
        "back" | "backspace" => "backspace",
        other => return other.to_string(),
    }
    .to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KeyBinding {
    pub command: Value,
    #[serde(default)]
    pub keys: Option<Value>,
    #[serde(default)]
    pub name: Option<String>,
}

impl KeyBinding {
    pub fn simple(cmd: &str, keys: &str) -> KeyBinding {
        KeyBinding { command: Value::String(cmd.into()), keys: Some(Value::String(keys.into())), name: None }
    }
    pub fn with_args(cmd: Value, keys: &str) -> KeyBinding {
        KeyBinding { command: cmd, keys: Some(Value::String(keys.into())), name: None }
    }

    pub fn chords(&self) -> Vec<KeyChord> {
        match &self.keys {
            Some(Value::String(s)) => KeyChord::parse(s).into_iter().collect(),
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str()).filter_map(KeyChord::parse).collect(),
            _ => Vec::new(),
        }
    }

    pub fn is_unbound(&self) -> bool {
        matches!(self.action(), Some(Action::Unbound) | None)
    }

    pub fn action(&self) -> Option<Action> {
        parse_action(&self.command)
    }
}

fn dir(v: &Value) -> Option<Direction> {
    Some(match v.as_str()? {
        "left" => Direction::Left,
        "right" => Direction::Right,
        "up" => Direction::Up,
        "down" => Direction::Down,
        "previous" | "prev" => Direction::Previous,
        "next" => Direction::Next,
        _ => return None,
    })
}

pub fn parse_action(v: &Value) -> Option<Action> {
    let (name, args): (&str, Option<&serde_json::Map<String, Value>>) = match v {
        Value::String(s) => (s.as_str(), None),
        Value::Object(o) => (o.get("action")?.as_str()?, Some(o)),
        _ => return None,
    };
    let arg = |k: &str| args.and_then(|o| o.get(k));
    let profile = || arg("profile").and_then(|p| p.as_str()).map(String::from);
    Some(match name {
        // `index` (0-based, as in Windows Terminal) picks the nth visible profile; stored as "#n" (1-based).
        "newTab" => Action::NewTab { profile: profile().or_else(|| arg("index").and_then(|i| i.as_u64()).map(|i| format!("#{}", i + 1))) },
        "newWindow" => Action::NewWindow,
        "duplicateTab" => Action::DuplicateTab,
        "closeTab" => Action::CloseTab,
        "closePane" => Action::ClosePane,
        "closeOtherTabs" => Action::CloseOtherTabs,
        "nextTab" => Action::NextTab,
        "prevTab" => Action::PrevTab,
        "switchToTab" => Action::SwitchToTab(arg("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize),
        "splitPane" => {
            let d = match arg("split").and_then(|s| s.as_str()).unwrap_or("auto") {
                "right" => SplitDirection::Right,
                "down" => SplitDirection::Down,
                "left" => SplitDirection::Left,
                "up" => SplitDirection::Up,
                _ => SplitDirection::Auto,
            };
            Action::SplitPane { direction: d, profile: profile() }
        }
        "moveFocus" => Action::MoveFocus(arg("direction").and_then(dir)?),
        "resizePane" => Action::ResizePane(arg("direction").and_then(dir)?),
        "swapPane" => Action::SwapPane(arg("direction").and_then(dir)?),
        "togglePaneZoom" => Action::TogglePaneZoom,
        "toggleBroadcast" => Action::ToggleBroadcast,
        "toggleFullscreen" => Action::ToggleFullscreen,
        "copy" => Action::Copy,
        "paste" => Action::Paste,
        "selectAll" => Action::SelectAll,
        "find" => Action::Find,
        "findNext" => Action::FindNext,
        "findPrev" => Action::FindPrev,
        "scrollUp" => Action::ScrollLines(-(arg("rows").and_then(|r| r.as_i64()).unwrap_or(1) as i32)),
        "scrollDown" => Action::ScrollLines(arg("rows").and_then(|r| r.as_i64()).unwrap_or(1) as i32),
        "scrollPageUp" => Action::ScrollPage(-1),
        "scrollPageDown" => Action::ScrollPage(1),
        "scrollToTop" => Action::ScrollToTop,
        "scrollToBottom" => Action::ScrollToBottom,
        "scrollToMark" => Action::ScrollToMark(arg("direction").and_then(dir).unwrap_or(Direction::Previous)),
        "clearBuffer" => Action::ClearBuffer,
        "resetTerminal" => Action::ResetTerminal,
        "zoomIn" => Action::ZoomIn,
        "zoomOut" => Action::ZoomOut,
        "resetZoom" => Action::ResetZoom,
        "openSettings" => Action::OpenSettings,
        "settingsMenu" => Action::SettingsMenu,
        "commandPalette" => Action::CommandPalette,
        "tabPosition" => Action::TabPosition,
        "renameTab" => Action::RenameTab,
        "tabColor" => Action::TabColor,
        "sendInput" => Action::SendInput(arg("input").and_then(|s| s.as_str())?.to_string()),
        "quit" => Action::Quit,
        "unbound" => Action::Unbound,
        _ => return None,
    })
}

fn act(name: &str, extra: &[(&str, Value)]) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("action".into(), Value::String(name.into()));
    for (k, v) in extra {
        m.insert((*k).into(), v.clone());
    }
    Value::Object(m)
}

/// A readable name for a binding's command: "New tab", "Split pane (right)".
pub fn describe_command(cmd: &Value) -> String {
    let (name, args): (String, Vec<String>) = match cmd {
        Value::String(s) => (s.clone(), Vec::new()),
        Value::Object(m) => {
            let name = m.get("action").and_then(|a| a.as_str()).unwrap_or("").to_string();
            let args = m
                .iter()
                .filter(|(k, _)| k.as_str() != "action")
                .map(|(k, v)| match (k.as_str(), v) {
                    ("index", Value::Number(n)) => format!("#{}", n.as_i64().unwrap_or(0) + 1),
                    (_, Value::String(s)) => s.clone(),
                    (_, other) => other.to_string(),
                })
                .collect();
            (name, args)
        }
        _ => (String::new(), Vec::new()),
    };
    let mut words = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            words.push(' ');
            words.push(c.to_ascii_lowercase());
        } else if i == 0 {
            words.extend(c.to_uppercase());
        } else {
            words.push(c);
        }
    }
    if args.is_empty() {
        words
    } else {
        format!("{words} ({})", args.join(", "))
    }
}

pub fn default_bindings() -> Vec<KeyBinding> {
    use serde_json::json;
    let mut b = vec![
        KeyBinding::simple("newTab", "ctrl+shift+t"),
        KeyBinding::with_args(act("newTab", &[("index", json!(0))]), "ctrl+shift+1"),
        KeyBinding::with_args(act("newTab", &[("index", json!(1))]), "ctrl+shift+2"),
        KeyBinding::with_args(act("newTab", &[("index", json!(2))]), "ctrl+shift+3"),
        KeyBinding::with_args(act("newTab", &[("index", json!(3))]), "ctrl+shift+4"),
        KeyBinding::with_args(act("newTab", &[("index", json!(4))]), "ctrl+shift+5"),
        KeyBinding::with_args(act("newTab", &[("index", json!(5))]), "ctrl+shift+6"),
        KeyBinding::with_args(act("newTab", &[("index", json!(6))]), "ctrl+shift+7"),
        KeyBinding::with_args(act("newTab", &[("index", json!(7))]), "ctrl+shift+8"),
        KeyBinding::with_args(act("newTab", &[("index", json!(8))]), "ctrl+shift+9"),
        KeyBinding::simple("newWindow", "ctrl+shift+n"),
        KeyBinding::simple("duplicateTab", "ctrl+shift+d"),
        KeyBinding::simple("closePane", "ctrl+shift+w"),
        KeyBinding::simple("nextTab", "ctrl+tab"),
        KeyBinding::simple("prevTab", "ctrl+shift+tab"),
        KeyBinding::with_args(act("splitPane", &[("split", json!("auto"))]), "alt+shift+d"),
        KeyBinding::with_args(act("splitPane", &[("split", json!("right"))]), "alt+shift+plus"),
        KeyBinding::with_args(act("splitPane", &[("split", json!("down"))]), "alt+shift+minus"),
        KeyBinding::with_args(act("moveFocus", &[("direction", json!("left"))]), "alt+left"),
        KeyBinding::with_args(act("moveFocus", &[("direction", json!("right"))]), "alt+right"),
        KeyBinding::with_args(act("moveFocus", &[("direction", json!("up"))]), "alt+up"),
        KeyBinding::with_args(act("moveFocus", &[("direction", json!("down"))]), "alt+down"),
        KeyBinding::with_args(act("resizePane", &[("direction", json!("left"))]), "alt+shift+left"),
        KeyBinding::with_args(act("resizePane", &[("direction", json!("right"))]), "alt+shift+right"),
        KeyBinding::with_args(act("resizePane", &[("direction", json!("up"))]), "alt+shift+up"),
        KeyBinding::with_args(act("resizePane", &[("direction", json!("down"))]), "alt+shift+down"),
        KeyBinding::simple("togglePaneZoom", "ctrl+shift+z"),
        KeyBinding::simple("toggleBroadcast", "ctrl+alt+b"),
        KeyBinding::simple("toggleFullscreen", "f11"),
        KeyBinding::simple("toggleFullscreen", "alt+enter"),
        KeyBinding::simple("copy", "ctrl+shift+c"),
        KeyBinding::simple("copy", "ctrl+insert"),
        KeyBinding::simple("paste", "ctrl+shift+v"),
        KeyBinding::simple("paste", "shift+insert"),
        KeyBinding::simple("selectAll", "ctrl+shift+a"),
        KeyBinding::simple("find", "ctrl+shift+f"),
        KeyBinding::simple("findNext", "f3"),
        KeyBinding::simple("findPrev", "shift+f3"),
        KeyBinding::simple("scrollPageUp", "shift+pageup"),
        KeyBinding::simple("scrollPageDown", "shift+pagedown"),
        KeyBinding::simple("scrollPageUp", "ctrl+shift+pageup"),
        KeyBinding::simple("scrollPageDown", "ctrl+shift+pagedown"),
        KeyBinding::with_args(act("scrollUp", &[("rows", json!(1))]), "ctrl+shift+up"),
        KeyBinding::with_args(act("scrollDown", &[("rows", json!(1))]), "ctrl+shift+down"),
        KeyBinding::simple("scrollToTop", "ctrl+shift+home"),
        KeyBinding::simple("scrollToBottom", "ctrl+shift+end"),
        KeyBinding::with_args(act("scrollToMark", &[("direction", json!("previous"))]), "ctrl+alt+up"),
        KeyBinding::with_args(act("scrollToMark", &[("direction", json!("next"))]), "ctrl+alt+down"),
        KeyBinding::simple("clearBuffer", "ctrl+shift+k"),
        KeyBinding::simple("zoomIn", "ctrl+plus"),
        KeyBinding::simple("zoomIn", "ctrl+equals"),
        KeyBinding::simple("zoomOut", "ctrl+minus"),
        KeyBinding::simple("resetZoom", "ctrl+0"),
        KeyBinding::simple("settingsMenu", "ctrl+comma"),
        KeyBinding::simple("openSettings", "ctrl+shift+comma"),
        KeyBinding::simple("commandPalette", "ctrl+shift+p"),
        KeyBinding::simple("tabPosition", "ctrl+shift+l"),
        KeyBinding::simple("renameTab", "ctrl+shift+r"),
    ];
    for i in 1..=9 {
        b.push(KeyBinding::with_args(act("switchToTab", &[("index", json!(i - 1))]), &format!("ctrl+alt+{i}")));
    }
    b
}
