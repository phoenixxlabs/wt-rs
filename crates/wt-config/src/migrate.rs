//! Bring a Windows Terminal set-up over: its profiles (also the ones Windows Terminal makes up
//! itself, which have no command line in its file), colour schemes, key bindings and the global
//! settings that have a counterpart here. What has none is listed, never dropped in silence.
//!
//! `plan` is pure: text and an `Env` in, a `Plan` out. `apply` merges a plan into settings.json
//! (comments kept, a copy of the old file left beside it).

use crate::{json, keys, Settings};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// A Windows Terminal installation's settings file.
pub struct Source {
    pub label: String,
    pub path: PathBuf,
}

/// The settings files of the Windows Terminals installed for this user.
pub fn sources() -> Vec<Source> {
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else { return Vec::new() };
    let packaged = |pkg: &str| local.join("Packages").join(pkg).join("LocalState").join("settings.json");
    let all = [
        ("Windows Terminal", packaged("Microsoft.WindowsTerminal_8wekyb3d8bbwe")),
        ("Windows Terminal Preview", packaged("Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe")),
        ("Windows Terminal Canary", packaged("Microsoft.WindowsTerminalCanary_8wekyb3d8bbwe")),
        ("Windows Terminal (unpackaged)", local.join("Microsoft").join("Windows Terminal").join("settings.json")),
    ];
    all.into_iter().filter(|(_, p)| p.is_file()).map(|(l, p)| Source { label: l.to_string(), path: p }).collect()
}

/// One installed Visual Studio, for the developer prompts Windows Terminal generates.
#[derive(Clone, Debug)]
pub struct VsInstall {
    pub path: String,
    pub instance: String,
    /// "2022"
    pub line: String,
}

/// A fragment file (an app's own additions to Windows Terminal), with the app folder it is in.
pub struct Fragment {
    pub app: String,
    pub doc: Value,
}

/// What `plan` needs to know about the machine.
#[derive(Default)]
pub struct Env {
    /// The LocalState / RoamingState folders `ms-appdata:///Local/…` and `…/Roaming/…` point into.
    pub local_state: Option<PathBuf>,
    pub roaming_state: Option<PathBuf>,
    pub fragments: Vec<Fragment>,
    pub vs: Vec<VsInstall>,
    /// The command line of PowerShell 7, when installed.
    pub pwsh: Option<String>,
    pub azure_installed: bool,
    pub sysroot: String,
    /// Where pictures the profiles use are copied to.
    pub assets: PathBuf,
}

impl Env {
    /// Look the machine over, for the Windows Terminal whose settings file is `settings`.
    pub fn detect(settings: &Path) -> Env {
        let local_state = settings.parent().map(Path::to_path_buf);
        let roaming_state = local_state.as_ref().and_then(|l| l.parent()).map(|p| p.join("RoamingState"));
        let mut fragments = Vec::new();
        let roots = [
            std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Microsoft").join("Windows Terminal").join("Fragments")),
            std::env::var_os("ProgramData").map(|d| PathBuf::from(d).join("Microsoft").join("Windows Terminal").join("Fragments")),
        ];
        for root in roots.into_iter().flatten() {
            for app in std::fs::read_dir(&root).into_iter().flatten().flatten() {
                for file in std::fs::read_dir(app.path()).into_iter().flatten().flatten() {
                    if file.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
                        if let Some(doc) = std::fs::read_to_string(file.path()).ok().and_then(|t| parse(&t)) {
                            fragments.push(Fragment { app: app.file_name().to_string_lossy().into_owned(), doc });
                        }
                    }
                }
            }
        }
        let pwsh = crate::profiles::detect().into_iter().find(|p| p.name == "PowerShell").map(|p| p.commandline);
        Env {
            local_state,
            roaming_state,
            fragments,
            vs: visual_studios(),
            pwsh,
            azure_installed: crate::profiles::azure_helper().is_some(),
            sysroot: std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into()),
            assets: Settings::config_dir().join("migrated"),
        }
    }
}

fn visual_studios() -> Vec<VsInstall> {
    use std::process::{Command, Stdio};
    let Some(pf) = std::env::var_os("ProgramFiles(x86)") else { return Vec::new() };
    let exe = PathBuf::from(pf).join("Microsoft Visual Studio").join("Installer").join("vswhere.exe");
    if !exe.is_file() {
        return Vec::new();
    }
    let mut cmd = Command::new(exe);
    cmd.args(["-all", "-prerelease", "-format", "json", "-utf8"]).stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let Ok(out) = cmd.output() else { return Vec::new() };
    let Ok(Value::Array(list)) = serde_json::from_slice::<Value>(&out.stdout) else { return Vec::new() };
    list.iter()
        .filter_map(|v| {
            Some(VsInstall {
                path: v.get("installationPath")?.as_str()?.to_string(),
                instance: v.get("instanceId")?.as_str()?.to_string(),
                line: v.get("catalog").and_then(|c| c.get("productLineVersion")).and_then(|l| l.as_str()).unwrap_or_default().to_string(),
            })
        })
        .collect()
}

fn parse(text: &str) -> Option<Value> {
    serde_json::from_str(&json::strip_jsonc(text.trim_start_matches('\u{feff}'))).ok()
}

/// What a migration would put into settings.json.
#[derive(Default, Debug)]
pub struct Plan {
    /// Top-level settings, in the order they were found.
    pub globals: Vec<(String, Value)>,
    pub profiles: Vec<Value>,
    pub schemes: Vec<Value>,
    pub actions: Vec<Value>,
    /// Pictures to copy: from, to.
    pub copies: Vec<(PathBuf, PathBuf)>,
    /// What could not be brought over, and what was changed on the way.
    pub notes: Vec<String>,
}

impl Plan {
    pub fn summary(&self) -> String {
        let n = |c: usize, one: &str, many: &str| format!("{c} {}", if c == 1 { one } else { many });
        format!(
            "{}, {}, {} and {}",
            n(self.profiles.len(), "profile", "profiles"),
            n(self.schemes.len(), "colour scheme", "colour schemes"),
            n(self.actions.len(), "shortcut", "shortcuts"),
            n(self.globals.len(), "setting", "settings")
        )
    }

    /// The whole plan, for reading before or after it is applied.
    pub fn report(&self) -> String {
        let mut s = format!("From Windows Terminal: {}.\n", self.summary());
        let name = |v: &Value| v.get("name").and_then(|n| n.as_str()).unwrap_or("?").to_string();
        s.push_str("\nProfiles\n");
        for p in &self.profiles {
            s.push_str(&format!(
                "  {}{}\n      {}\n",
                name(p),
                if p.get("hidden").and_then(|h| h.as_bool()) == Some(true) { " (hidden)" } else { "" },
                p.get("commandline").and_then(|c| c.as_str()).unwrap_or("")
            ));
        }
        s.push_str("\nColour schemes\n");
        for c in &self.schemes {
            s.push_str(&format!("  {}\n", name(c)));
        }
        s.push_str("\nShortcuts\n");
        for a in &self.actions {
            s.push_str(&format!(
                "  {:<16} {}\n",
                a.get("keys").and_then(|k| k.as_str()).unwrap_or(""),
                a.get("command").map(keys::describe_command).unwrap_or_default()
            ));
        }
        s.push_str("\nSettings\n");
        for (k, v) in &self.globals {
            s.push_str(&format!("  {k}: {v}\n"));
        }
        if !self.notes.is_empty() {
            s.push_str("\nNot carried over, or changed on the way\n");
            for n in &self.notes {
                s.push_str(&format!("  {n}\n"));
            }
        }
        s
    }
}

const CURSORS: [&str; 6] = ["bar", "underscore", "filledBox", "emptyBox", "doubleUnderscore", "vintage"];

/// Profile keys that mean the same here and are copied as they are.
const SAME: [&str; 9] =
    ["guid", "name", "commandline", "startingDirectory", "tabTitle", "suppressApplicationTitle", "hidden", "environment", "historySize"];

/// Keys that are handled (changed, folded into something else, or meaningless outside Windows Terminal).
const HANDLED: [&str; 26] = [
    "source",
    "updates",
    "colorScheme",
    "font",
    "fontFace",
    "fontSize",
    "fontWeight",
    "cursorShape",
    "opacity",
    "acrylicOpacity",
    "useAcrylic",
    "padding",
    "closeOnExit",
    "icon",
    "backgroundImage",
    "backgroundImageOpacity",
    "backgroundImageStretchMode",
    "backgroundImageAlignment",
    "tabColor",
    "foreground",
    "background",
    "cursorColor",
    "selectionBackground",
    "bellStyle",
    "pathTranslationStyle",
    "elevate",
];

fn hex6(v: &Value) -> Option<String> {
    let s = v.as_str()?.trim();
    let c = crate::schemes::parse_hex(s.get(..7).filter(|_| s.len() == 9).unwrap_or(s))?;
    Some(format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]))
}

struct Ctx<'a> {
    env: &'a Env,
    plan: Plan,
    /// Every scheme the Windows Terminal side knows, by name (its own and the fragments').
    known_schemes: Vec<Value>,
}

impl Ctx<'_> {
    fn note(&mut self, s: String) {
        if !self.plan.notes.contains(&s) {
            self.plan.notes.push(s);
        }
    }

    fn add_scheme(&mut self, s: Value) {
        let name = s.get("name").cloned();
        self.plan.schemes.retain(|e| e.get("name") != name.as_ref());
        self.plan.schemes.push(s);
    }

    /// A picture's real place on disk. Pictures inside Windows Terminal's own storage are copied
    /// out, so that they outlive it.
    fn picture(&mut self, who: &str, key: &str, v: &Value) -> Option<Value> {
        let s = v.as_str()?.trim();
        if s.is_empty() || s.eq_ignore_ascii_case("none") {
            return None;
        }
        let lower = s.to_ascii_lowercase();
        let inside = |root: &Option<PathBuf>, rest: &str| root.as_ref().map(|r| r.join(rest.replace('/', "\\")));
        let from = if let Some(rest) = lower.strip_prefix("ms-appdata:///local/").map(|r| &s[s.len() - r.len()..]) {
            inside(&self.env.local_state, rest)
        } else if let Some(rest) = lower.strip_prefix("ms-appdata:///roaming/").map(|r| &s[s.len() - r.len()..]) {
            inside(&self.env.roaming_state, rest)
        } else if lower.starts_with("ms-appx:") || lower.starts_with("ms-resource:") {
            // one of Windows Terminal's own stock pictures: the profile gets this terminal's look
            return None;
        } else if lower == "desktopwallpaper" {
            self.note(format!("{who}: {key} was the desktop wallpaper, which has no counterpart"));
            return None;
        } else {
            return Some(Value::String(s.to_string()));
        };
        let from = from?;
        let file = from.file_name()?;
        let mut to = self.env.assets.join(file);
        // two different pictures of one name keep apart
        if self.plan.copies.iter().any(|(f, t)| *t == to && *f != from) {
            to = self.env.assets.join(format!("{}-{}", self.plan.copies.len(), file.to_string_lossy()));
        }
        if !self.plan.copies.iter().any(|(f, _)| *f == from) {
            self.plan.copies.push((from, to.clone()));
        }
        Some(Value::String(to.display().to_string()))
    }

    fn scheme_name(v: &Value) -> Option<String> {
        match v {
            Value::String(s) => Some(s.clone()),
            Value::Object(o) => o.get("dark").or_else(|| o.get("light")).and_then(|s| s.as_str()).map(String::from),
            _ => None,
        }
    }

    fn font(o: &Map<String, Value>) -> Option<Value> {
        let mut f = Map::new();
        let src = o.get("font").and_then(|f| f.as_object());
        let pick = |new: &str, old: &str| src.and_then(|s| s.get(new)).or_else(|| o.get(old)).cloned();
        if let Some(face) = pick("face", "fontFace").filter(|v| v.is_string()) {
            // a list of fallbacks: the first is the font
            let first = face.as_str().unwrap_or_default().split(',').next().unwrap_or_default().trim().to_string();
            f.insert("face".into(), Value::String(first));
        }
        if let Some(size) = pick("size", "fontSize").filter(|v| v.is_number()) {
            f.insert("size".into(), size);
        }
        match pick("weight", "fontWeight") {
            Some(Value::String(w)) => {
                f.insert(
                    "weight".into(),
                    Value::String(if matches!(w.as_str(), "semi-bold" | "bold" | "extra-bold" | "black" | "extra-black") {
                        "bold".into()
                    } else {
                        "normal".into()
                    }),
                );
            }
            Some(Value::Number(n)) => {
                f.insert(
                    "weight".into(),
                    Value::String(if n.as_f64().unwrap_or(400.0) >= 600.0 { "bold".into() } else { "normal".into() }),
                );
            }
            _ => {}
        }
        (!f.is_empty()).then_some(Value::Object(f))
    }

    /// One number for the space around the text; Windows Terminal may have one per side.
    fn padding(&mut self, who: &str, v: &Value) -> Option<Value> {
        match v {
            Value::Number(_) => Some(v.clone()),
            Value::String(s) => {
                let parts: Vec<f64> = s.split(',').filter_map(|p| p.trim().parse().ok()).collect();
                if parts.is_empty() {
                    return None;
                }
                let avg = (parts.iter().sum::<f64>() / parts.len() as f64).round();
                if parts.iter().any(|p| (*p - avg).abs() > 0.01) {
                    self.note(format!("{who}: padding \"{s}\" became {avg} on every side (one value here)"));
                }
                Some(json!(avg))
            }
            _ => None,
        }
    }

    /// A Windows Terminal profile (already laid over its fragment and the defaults that are not
    /// global here) as a profile of ours. None: it cannot run here.
    fn profile(&mut self, o: &Map<String, Value>) -> Option<Value> {
        let name = o.get("name").and_then(|n| n.as_str()).unwrap_or("Profile").to_string();
        let mut out = Map::new();
        for k in SAME {
            if let Some(v) = o.get(k).filter(|v| !v.is_null()) {
                out.insert(k.to_string(), v.clone());
            }
        }
        if o.get("source").and_then(Value::as_str) == Some("Windows.Terminal.Azure")
            && out.get("commandline").and_then(Value::as_str).is_none_or(|s| s.trim().is_empty())
        {
            use crate::profiles::{AZURE_EXE, AZURE_GUID, AZURE_NAME};
            out.entry("name").or_insert(json!(AZURE_NAME));
            out.entry("guid").or_insert(json!(AZURE_GUID));
            out.insert("commandline".into(), json!(AZURE_EXE));
            if !self.env.azure_installed {
                self.note(format!("{name}: saved but inactive. Put wt-azure.exe beside wt.exe and restart to enable Azure Cloud Shell."));
            }
        }
        if !out.contains_key("commandline") {
            match self.generated_commandline(&name, o) {
                Ok(c) => {
                    out.insert("commandline".into(), Value::String(c));
                    if o.get("source").and_then(|s| s.as_str()).is_some_and(|s| s.contains("Wsl") || s.contains("WSL"))
                        && !out.contains_key("startingDirectory")
                    {
                        out.insert("startingDirectory".into(), json!("~"));
                    }
                }
                Err(why) => {
                    self.note(format!("{name}: left out, {why}"));
                    return None;
                }
            }
        }
        // colours: a scheme, plus single colours a profile may set over it
        let mut scheme = o.get("colorScheme").and_then(Self::scheme_name);
        if o.get("colorScheme").is_some_and(|v| v.is_object()) {
            self.note(format!("{name}: has a light and a dark scheme; the dark one is used"));
        }
        let overrides: Vec<(&str, String)> = ["foreground", "background", "cursorColor", "selectionBackground"]
            .into_iter()
            .filter_map(|k| Some((k, hex6(o.get(k)?)?)))
            .collect();
        if !overrides.is_empty() {
            let base_name = scheme.clone().unwrap_or_else(|| "Campbell".into());
            let base = self
                .known_schemes
                .iter()
                .find(|s| s.get("name").and_then(|n| n.as_str()) == Some(&base_name))
                .cloned()
                .or_else(|| crate::schemes::builtin().into_iter().find(|s| s.name == base_name).and_then(|s| serde_json::to_value(s).ok()))
                .unwrap_or_else(|| serde_json::to_value(crate::schemes::ColorScheme::campbell()).unwrap_or(json!({})));
            let mut own = base.as_object().cloned().unwrap_or_default();
            let own_name = format!("{name} colours");
            own.insert("name".into(), json!(own_name));
            for (k, v) in overrides {
                own.insert(k.into(), json!(v));
            }
            self.add_scheme(Value::Object(own));
            self.note(format!("{name}: its own colours over \"{base_name}\" became the scheme \"{own_name}\""));
            scheme = Some(own_name);
        }
        if let Some(s) = scheme {
            out.insert("colorScheme".into(), json!(s));
        }
        if let Some(f) = Self::font(o) {
            out.insert("font".into(), f);
        }
        if let Some(c) = o.get("cursorShape").and_then(|c| c.as_str()).filter(|c| CURSORS.contains(c)) {
            out.insert("cursorShape".into(), json!(if c == "vintage" { "vintageCursor" } else { c }));
        }
        let opacity = o.get("opacity").and_then(|v| v.as_f64()).or_else(|| {
            o.get("acrylicOpacity")
                .and_then(|v| v.as_f64())
                .filter(|_| o.get("useAcrylic").and_then(|a| a.as_bool()) == Some(true))
                .map(|a| a * 100.0)
        });
        if let Some(op) = opacity {
            out.insert("opacity".into(), json!(op.round().clamp(0.0, 100.0) as u8));
        }
        if let Some(p) = o.get("padding").and_then(|p| self.padding(&name, p)) {
            out.insert("padding".into(), p);
        }
        match o.get("closeOnExit") {
            Some(Value::String(s)) => {
                out.insert("closeOnExit".into(), json!(if matches!(s.as_str(), "always" | "never") { s.as_str() } else { "graceful" }));
            }
            Some(Value::Bool(b)) => {
                out.insert("closeOnExit".into(), json!(if *b { "graceful" } else { "never" }));
            }
            _ => {}
        }
        if let Some(c) = o.get("tabColor").and_then(hex6) {
            out.insert("tabColor".into(), json!(c));
        }
        if let Some(i) = o.get("icon").and_then(|v| self.picture(&name, "icon", v)) {
            out.insert("icon".into(), i);
        }
        if let Some(b) = o.get("backgroundImage").and_then(|v| self.picture(&name, "backgroundImage", v)) {
            out.insert("backgroundImage".into(), b);
            if let Some(a) = o.get("backgroundImageOpacity").filter(|a| a.is_number()) {
                out.insert("backgroundImageOpacity".into(), a.clone());
            }
            for k in ["backgroundImageStretchMode", "backgroundImageAlignment"] {
                if let Some(v) = o.get(k).filter(|v| v.is_string()) {
                    out.insert(k.into(), v.clone());
                }
            }
        }
        let mut lost: Vec<&str> =
            o.keys().map(String::as_str).filter(|k| !SAME.contains(k) && !HANDLED.contains(k) && !k.starts_with("wsl.")).collect();
        lost.sort_unstable();
        if !lost.is_empty() {
            self.note(format!("{name}: no counterpart for {}", lost.join(", ")));
        }
        if o.get("elevate").and_then(|e| e.as_bool()) == Some(true) {
            self.note(format!("{name}: ran as administrator in Windows Terminal; here it runs as you"));
        }
        Some(Value::Object(out))
    }

    /// The command line of a profile Windows Terminal generates (its file holds none for those).
    fn generated_commandline(&self, name: &str, o: &Map<String, Value>) -> Result<String, String> {
        let source = o.get("source").and_then(|s| s.as_str()).unwrap_or_default();
        let sys = &self.env.sysroot;
        match source {
            "Windows.Terminal.Wsl" | "Microsoft.WSL" => Ok(format!("{sys}\\System32\\wsl.exe -d {name}")),
            "Windows.Terminal.PowershellCore" => self.env.pwsh.clone().ok_or_else(|| "PowerShell 7 is not installed".to_string()),
            "Windows.Terminal.VisualStudio" => {
                let vs = self
                    .env
                    .vs
                    .iter()
                    .find(|v| !v.line.is_empty() && name.contains(&v.line))
                    .or_else(|| self.env.vs.first())
                    .ok_or_else(|| "Visual Studio was not found".to_string())?;
                if name.contains("PowerShell") {
                    Ok(format!(
                        "powershell.exe -NoExit -Command \"&{{Import-Module \"\"\"{}\\Common7\\Tools\\Microsoft.VisualStudio.DevShell.dll\"\"\"; Enter-VsDevShell {} -SkipAutomaticLocation -DevCmdArguments \"\"\"-arch=x64 -host_arch=x64\"\"\"}}\"",
                        vs.path, vs.instance
                    ))
                } else {
                    Ok(format!("cmd.exe /k \"{}\\Common7\\Tools\\VsDevCmd.bat\" -startdir=none -arch=x64 -host_arch=x64", vs.path))
                }
            }
            "Windows.Terminal.SSH" => {
                let host = name.strip_prefix("SSH - ").unwrap_or(name);
                Ok(format!("ssh.exe {host}"))
            }
            "" => Err("it has no command line".into()),
            other => Err(format!("it comes from \"{other}\", which gave no command line")),
        }
    }
}

/// Windows Terminal's names for its built-in actions, as commands of ours.
fn builtin_action(id: &str) -> Option<Value> {
    let a = |name: &str| Some(Value::String(name.into()));
    let dir = |name: &str, d: &str| Some(json!({ "action": name, "direction": d }));
    let rest = id.strip_prefix("Terminal.")?;
    if let Some(n) = rest.strip_prefix("SwitchToTab").and_then(|n| n.parse::<u64>().ok()) {
        return Some(json!({ "action": "switchToTab", "index": n }));
    }
    for (prefix, action) in [("MoveFocus", "moveFocus"), ("ResizePane", "resizePane"), ("SwapPane", "swapPane")] {
        if let Some(d) = rest.strip_prefix(prefix) {
            let d = d.to_ascii_lowercase();
            if matches!(d.as_str(), "left" | "right" | "up" | "down" | "previous" | "next") {
                return dir(action, &d);
            }
        }
    }
    match rest {
        "CopyToClipboard" => a("copy"),
        "PasteFromClipboard" => a("paste"),
        "FindText" => a("find"),
        "FindNext" => a("findNext"),
        "FindPrev" => a("findPrev"),
        "OpenNewTab" => a("newTab"),
        "OpenNewWindow" => a("newWindow"),
        "DuplicateTab" => a("duplicateTab"),
        "DuplicatePaneAuto" => Some(json!({ "action": "splitPane", "split": "auto", "splitMode": "duplicate" })),
        "DuplicatePaneRight" => Some(json!({ "action": "splitPane", "split": "right", "splitMode": "duplicate" })),
        "DuplicatePaneDown" => Some(json!({ "action": "splitPane", "split": "down", "splitMode": "duplicate" })),
        "CloseTab" => a("closeTab"),
        "ClosePane" => a("closePane"),
        "CloseOtherTabs" => a("closeOtherTabs"),
        "CloseWindow" | "Quit" => a("quit"),
        "NextTab" => a("nextTab"),
        "PrevTab" => a("prevTab"),
        "TogglePaneZoom" => a("togglePaneZoom"),
        "ToggleBroadcastInput" => a("toggleBroadcast"),
        "ToggleFullscreen" => a("toggleFullscreen"),
        "SelectAll" => a("selectAll"),
        "ScrollUp" => a("scrollUp"),
        "ScrollDown" => a("scrollDown"),
        "ScrollUpPage" => a("scrollPageUp"),
        "ScrollDownPage" => a("scrollPageDown"),
        "ScrollToTop" => a("scrollToTop"),
        "ScrollToBottom" => a("scrollToBottom"),
        "ClearBuffer" => a("clearBuffer"),
        "IncreaseFontSize" => a("zoomIn"),
        "DecreaseFontSize" => a("zoomOut"),
        "ResetFontSize" => a("resetZoom"),
        "OpenSettingsUI" | "OpenSettingsFile" | "OpenDefaultSettingsFile" => a("openSettings"),
        "ToggleCommandPalette" => a("commandPalette"),
        "OpenTabRenamer" => a("renameTab"),
        "OpenTabColorPicker" => a("tabColor"),
        _ => None,
    }
}

/// A Windows Terminal command under the name (and with the arguments) it has here.
fn our_command(cmd: &Value) -> Option<Value> {
    if cmd.is_null() {
        return Some(json!("unbound"));
    }
    let (name, args) = match cmd {
        Value::String(s) => (s.clone(), Map::new()),
        Value::Object(o) => (o.get("action")?.as_str()?.to_string(), o.clone()),
        _ => return None,
    };
    let renamed = match name.as_str() {
        "adjustFontSize" => Some(if args.get("delta").and_then(|d| d.as_f64()).unwrap_or(1.0) < 0.0 { "zoomOut" } else { "zoomIn" }),
        "resetFontSize" => Some("resetZoom"),
        "scrollUpPage" => Some("scrollPageUp"),
        "scrollDownPage" => Some("scrollPageDown"),
        "toggleBroadcastInput" => Some("toggleBroadcast"),
        "toggleCommandPalette" => Some("commandPalette"),
        "openTabRenamer" => Some("renameTab"),
        "openTabColorPicker" => Some("tabColor"),
        "closeWindow" => Some("quit"),
        "openNewTabDropdown" => Some("settingsMenu"),
        _ => None,
    };
    let out = match renamed {
        Some(n) => json!(n),
        None if args.len() <= 1 => json!(name),
        None => Value::Object(args),
    };
    keys::parse_action(&out).map(|_| out)
}

/// Work out what the Windows Terminal settings in `text` come to here.
pub fn plan(text: &str, env: &Env) -> Result<Plan, String> {
    let root = parse(text).ok_or("Windows Terminal's settings.json could not be read")?;
    let root = root.as_object().ok_or("Windows Terminal's settings.json is not an object")?;
    let mut known_schemes: Vec<Value> =
        env.fragments.iter().flat_map(|f| f.doc.get("schemes").and_then(|s| s.as_array()).cloned().unwrap_or_default()).collect();
    known_schemes.extend(root.get("schemes").and_then(|s| s.as_array()).cloned().unwrap_or_default());
    let mut cx = Ctx { env, plan: Plan::default(), known_schemes };

    // ---- colour schemes: Windows Terminal's own list, whole
    for s in root.get("schemes").and_then(|s| s.as_array()).cloned().unwrap_or_default() {
        if s.get("name").is_some_and(|n| n.is_string()) {
            cx.add_scheme(s);
        }
    }

    // ---- profiles
    let (defaults, list) = match root.get("profiles") {
        Some(Value::Object(p)) => (
            p.get("defaults").and_then(|d| d.as_object()).cloned().unwrap_or_default(),
            p.get("list").and_then(|l| l.as_array()).cloned().unwrap_or_default(),
        ),
        Some(Value::Array(l)) => (Map::new(), l.clone()),
        _ => (Map::new(), Vec::new()),
    };
    // what the defaults say that is one setting for the whole terminal here
    const GLOBAL_DEFAULTS: [&str; 12] = [
        "font",
        "fontFace",
        "fontSize",
        "fontWeight",
        "colorScheme",
        "cursorShape",
        "historySize",
        "opacity",
        "acrylicOpacity",
        "useAcrylic",
        "padding",
        "bellStyle",
    ];
    let mut default_globals = Map::new();
    if let Some(f) = Ctx::font(&defaults) {
        default_globals.insert("font".into(), f);
    }
    if let Some(s) = defaults.get("colorScheme").and_then(Ctx::scheme_name) {
        default_globals.insert("colorScheme".into(), json!(s));
    }
    if let Some(c) = defaults.get("cursorShape").and_then(|c| c.as_str()).filter(|c| CURSORS.contains(c)) {
        default_globals.insert("cursorShape".into(), json!(if c == "vintage" { "vintageCursor" } else { c }));
    }
    if let Some(h) = defaults.get("historySize").filter(|h| h.is_u64()) {
        default_globals.insert("historySize".into(), h.clone());
    }
    if let Some(o) = defaults.get("opacity").and_then(|o| o.as_f64()) {
        default_globals.insert("windowOpacity".into(), json!(o.round().clamp(20.0, 100.0) as u8));
    }
    if defaults.get("useAcrylic").and_then(|a| a.as_bool()) == Some(true) {
        default_globals.insert("backdrop".into(), json!("acrylic"));
    }
    if let Some(p) = defaults.get("padding").and_then(|p| cx.padding("All profiles", p)) {
        default_globals.insert("padding".into(), p);
    }
    let bell = |v: &Value| -> Option<&'static str> {
        match v {
            Value::String(s) => Some(match s.as_str() {
                "none" => "none",
                "window" => "window",
                "taskbar" => "taskbar",
                "all" => "all",
                _ => "audible",
            }),
            Value::Array(a) if a.is_empty() => Some("none"),
            Value::Array(a) if a.len() == 1 => a[0].as_str().map(|s| match s {
                "window" => "window",
                "taskbar" => "taskbar",
                _ => "audible",
            }),
            Value::Array(_) => Some("all"),
            _ => None,
        }
    };
    if let Some(b) = defaults.get("bellStyle").and_then(bell) {
        default_globals.insert("bellStyle".into(), json!(b));
    }

    let mut guids: Vec<(String, String)> = Vec::new(); // (Windows Terminal's guid, the profile's name here)
    for entry in &list {
        let Some(entry) = entry.as_object() else { continue };
        let mut guid = entry.get("guid").and_then(|g| g.as_str()).unwrap_or_default().to_string();
        let source = entry.get("source").and_then(|s| s.as_str()).unwrap_or_default();
        // layers, lowest first: the defaults that are not global, the fragment's own profile,
        // fragments' updates to it, the entry itself
        let mut merged: Map<String, Value> =
            defaults.iter().filter(|(k, _)| !GLOBAL_DEFAULTS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        let frag_profiles = |f: &Fragment| f.doc.get("profiles").and_then(|p| p.as_array()).cloned().unwrap_or_default();
        for f in env.fragments.iter().filter(|f| f.app == source) {
            for p in frag_profiles(f) {
                let same_guid = !guid.is_empty() && p.get("guid").and_then(|g| g.as_str()).is_some_and(|g| g.eq_ignore_ascii_case(&guid));
                let same_name = p.get("guid").is_none() && p.get("updates").is_none() && p.get("name") == entry.get("name");
                if same_guid || same_name {
                    merged.extend(p.as_object().cloned().unwrap_or_default());
                }
            }
        }
        for f in &env.fragments {
            for p in frag_profiles(f) {
                if !guid.is_empty() && p.get("updates").and_then(|g| g.as_str()).is_some_and(|g| g.eq_ignore_ascii_case(&guid)) {
                    merged.extend(p.as_object().cloned().unwrap_or_default());
                }
            }
        }
        merged.extend(entry.clone());
        if source == "Windows.Terminal.Azure" {
            if guid.is_empty() {
                guid = crate::profiles::AZURE_GUID.into();
                merged.insert("guid".into(), json!(guid));
            }
            if root.get("disabledProfileSources").and_then(Value::as_array).is_some_and(|list| list.iter().any(|s| s == source)) {
                merged.insert("hidden".into(), json!(true));
            }
        }
        if let Some(p) = cx.profile(&merged) {
            // a scheme a fragment brought along comes too
            if let Some(name) = p.get("colorScheme").and_then(|s| s.as_str()) {
                let have = cx.plan.schemes.iter().any(|s| s.get("name").and_then(|n| n.as_str()) == Some(name));
                if !have {
                    if let Some(s) = cx.known_schemes.iter().find(|s| s.get("name").and_then(|n| n.as_str()) == Some(name)).cloned() {
                        cx.add_scheme(s);
                    } else if !crate::schemes::builtin().iter().any(|s| s.name == name) {
                        cx.note(format!(
                            "{}: the colour scheme \"{name}\" is not defined anywhere; the default is used",
                            p.get("name").and_then(|n| n.as_str()).unwrap_or("?")
                        ));
                    }
                }
            }
            guids.push((guid, p.get("name").and_then(|n| n.as_str()).unwrap_or_default().to_string()));
            cx.plan.profiles.push(p);
        }
    }

    // ---- global settings
    let mut globals: Vec<(String, Value)> = Vec::new();
    let mut set = |k: &str, v: Value| {
        globals.retain(|(e, _)| e != k);
        globals.push((k.to_string(), v));
    };
    for (k, v) in default_globals {
        set(&k, v);
    }
    if let Some(d) = root.get("defaultProfile").and_then(|d| d.as_str()) {
        match guids.iter().find(|(g, n)| g.eq_ignore_ascii_case(d) || n == d) {
            Some((g, n)) => set("defaultProfile", json!(if g.is_empty() { n } else { g })),
            None => cx.note("the default profile is one that could not be brought over; yours stays as it is".into()),
        }
    }
    for (theirs, ours) in [
        ("copyOnSelect", "copyOnSelect"),
        ("trimBlockSelection", "trimBlockSelection"),
        ("trimPaste", "removeTrailingWhitespaceOnPaste"),
        ("alwaysShowTabs", "alwaysShowTabs"),
        ("showTabsInTitlebar", "showTabsInTitlebar"),
        ("snapToGridOnResize", "snapToGridOnResize"),
        ("focusFollowMouse", "focusFollowMouse"),
        ("minimizeToNotificationArea", "minimizeToTray"),
        ("confirmCloseAllTabs", "confirmCloseAllTabs"),
        ("warning.confirmCloseAllTabs", "confirmCloseAllTabs"),
        ("multiLinePasteWarning", "warnAboutMultiLinePaste"),
        ("warning.multiLinePaste", "warnAboutMultiLinePaste"),
        ("compatibility.reloadEnvironmentVariables", "compatibility.reloadEnvironmentVariables"),
    ] {
        match root.get(theirs) {
            Some(Value::Bool(b)) => set(ours, json!(b)),
            // newer Windows Terminals: "automatic" | "always" | "never"
            Some(Value::String(s)) if theirs == "warning.multiLinePaste" => set(ours, json!(s != "never")),
            _ => {}
        }
    }
    for k in ["initialCols", "initialRows"] {
        if let Some(n) = root.get(k).and_then(|n| n.as_u64()).filter(|n| (1..=1000).contains(n)) {
            set(k, json!(n));
        }
    }
    if let Some(w) = root.get("wordDelimiters").filter(|w| w.is_string()) {
        set("wordDelimiters", w.clone());
    }
    if let Some(m) = root.get("tabWidthMode").and_then(|m| m.as_str()).filter(|m| matches!(*m, "equal" | "titleLength" | "compact")) {
        set("tabWidthMode", json!(m));
    }
    if let Some(m) = root.get("launchMode").and_then(|m| m.as_str()) {
        set(
            "launchMode",
            json!(match m {
                "maximized" | "maximizedFocus" => "maximized",
                "fullscreen" => "fullscreen",
                "focus" => "focus",
                _ => "default",
            }),
        );
    }
    if root.get("firstWindowPreference").and_then(|f| f.as_str()).is_some_and(|f| f.starts_with("persisted")) {
        set("restoreLayout", json!(true));
    }
    for k in ["rendering.software", "experimental.rendering.software"] {
        if root.get(k).and_then(|b| b.as_bool()) == Some(true) {
            set("renderGpu", json!(false));
        }
    }
    // the theme: light or dark, and what a custom theme says about the window
    if let Some(t) = root.get("theme") {
        let name = Ctx::scheme_name(t).unwrap_or_default();
        if matches!(name.as_str(), "dark" | "light" | "system") {
            set("theme", json!(name));
        } else if let Some(theme) = root
            .get("themes")
            .and_then(|t| t.as_array())
            .and_then(|a| a.iter().find(|x| x.get("name").and_then(|n| n.as_str()) == Some(&name)))
        {
            let at = |a: &str, b: &str| theme.get(a).and_then(|x| x.get(b));
            if let Some(app) =
                at("window", "applicationTheme").and_then(|a| a.as_str()).filter(|a| matches!(*a, "dark" | "light" | "system"))
            {
                set("theme", json!(app));
            }
            if at("window", "useMica").and_then(|m| m.as_bool()) == Some(true) {
                set("backdrop", json!("mica"));
            }
            if let Some(c) = at("tabRow", "background").and_then(hex6) {
                set("titlebarColor", json!(c));
            }
            let mut lost = Vec::new();
            for (a, b) in [
                ("tab", "background"),
                ("tab", "unfocusedBackground"),
                ("tab", "showCloseButton"),
                ("tabRow", "unfocusedBackground"),
                ("window", "frame"),
                ("window", "unfocusedFrame"),
            ] {
                if at(a, b).is_some_and(|v| !v.is_null()) {
                    lost.push(format!("{a}.{b}"));
                }
            }
            if !lost.is_empty() {
                cx.note(format!("theme \"{name}\": no counterpart for {}", lost.join(", ")));
            }
        }
    }
    cx.plan.globals = globals;

    // ---- key bindings: old style {command, keys}, new style actions {command, id} + keybindings {id, keys}
    let actions = root.get("actions").and_then(|a| a.as_array()).cloned().unwrap_or_default();
    let mut by_id: Vec<(String, Value)> = Vec::new();
    let mut bound: Vec<(Value, Value, String)> = Vec::new(); // command, keys, what to call it in a note
    for a in &actions {
        let Some(cmd) = a.get("command") else { continue };
        if let Some(id) = a.get("id").and_then(|i| i.as_str()) {
            by_id.push((id.to_string(), cmd.clone()));
        }
        if let Some(k) = a.get("keys").filter(|k| !k.is_null()) {
            bound.push((cmd.clone(), k.clone(), keys::describe_command(cmd)));
        }
    }
    for b in root.get("keybindings").and_then(|a| a.as_array()).cloned().unwrap_or_default() {
        let Some(k) = b.get("keys").filter(|k| !k.is_null()) else { continue };
        match b.get("id") {
            Some(Value::String(id)) => match by_id.iter().find(|(i, _)| i == id).map(|(_, c)| c.clone()).or_else(|| builtin_action(id)) {
                Some(cmd) => bound.push((cmd, k.clone(), id.clone())),
                None => cx.note(format!("shortcut {}: \"{id}\" has no counterpart", k.as_str().unwrap_or("?"))),
            },
            Some(Value::Null) | None if b.get("command").is_none() => bound.push((Value::Null, k.clone(), "unbound".into())),
            _ => {
                if let Some(cmd) = b.get("command") {
                    bound.push((cmd.clone(), k.clone(), keys::describe_command(cmd)));
                }
            }
        }
    }
    for (cmd, k, what) in bound {
        let chords: Vec<String> = match &k {
            Value::String(s) => vec![s.clone()],
            Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
            _ => Vec::new(),
        };
        for chord in chords {
            let Some(parsed) = keys::KeyChord::parse(&chord) else {
                cx.note(format!("shortcut {chord}: the key is not one this terminal knows"));
                continue;
            };
            match our_command(&cmd) {
                Some(ours) => {
                    let keys = parsed.config_string();
                    cx.plan.actions.retain(|a| a.get("keys").and_then(|x| x.as_str()) != Some(&keys));
                    cx.plan.actions.push(json!({ "command": ours, "keys": keys }));
                }
                None => cx.note(format!("shortcut {chord}: \"{what}\" has no counterpart")),
            }
        }
    }
    Ok(cx.plan)
}

/// Merge a plan into settings.json. The file as it was is kept beside it; its path is returned.
pub fn apply(plan: &Plan) -> Result<PathBuf, String> {
    let path = Settings::settings_path();
    let text = crate::settings_text(&path)?;
    let root = parse(&text).ok_or("settings.json could not be read; nothing was changed")?;
    let existing = |key: &str| root.get(key).and_then(|a| a.as_array()).cloned().unwrap_or_default();
    let same =
        |a: &Value, b: &Value, key: &str| a.get(key).is_some_and(|x| !x.is_null() && x.as_str() != Some("")) && a.get(key) == b.get(key);

    let mut profiles = existing("profiles");
    for p in &plan.profiles {
        match profiles.iter().position(|e| same(e, p, "guid") || same(e, p, "name")) {
            Some(i) => profiles[i] = p.clone(),
            None => profiles.push(p.clone()),
        }
    }
    let mut schemes = existing("schemes");
    for s in &plan.schemes {
        match schemes.iter().position(|e| same(e, s, "name")) {
            Some(i) => schemes[i] = s.clone(),
            None => schemes.push(s.clone()),
        }
    }
    let mut actions = existing("actions");
    for a in &plan.actions {
        actions.retain(|e| e.get("keys") != a.get("keys"));
        actions.push(a.clone());
    }

    let mut out = text.clone();
    let mut put = |key: &str, v: &Value| -> Result<(), String> {
        let raw = if v.is_array() { serde_json::to_string_pretty(v) } else { serde_json::to_string(v) }.map_err(|e| e.to_string())?;
        out = json::set_top_level(&out, key, &raw).ok_or("settings.json has no top-level object")?;
        Ok(())
    };
    for (k, v) in &plan.globals {
        if k == "font" {
            // only the parts Windows Terminal set; line height and ligatures stay yours
            let mut font = root.get("font").and_then(|f| f.as_object()).cloned().unwrap_or_default();
            font.extend(v.as_object().cloned().unwrap_or_default());
            put(k, &Value::Object(font))?;
        } else {
            put(k, v)?;
        }
    }
    put("profiles", &Value::Array(profiles))?;
    put("schemes", &Value::Array(schemes))?;
    put("actions", &Value::Array(actions))?;
    Settings::from_str(&out).map_err(|e| format!("the result would not load ({e}); nothing was changed"))?;

    for (from, to) in &plan.copies {
        if let Some(dir) = to.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // a picture that is gone is not worth failing for: the profile simply shows without it
        let _ = std::fs::copy(from, to);
    }
    let _ = std::fs::create_dir_all(Settings::config_dir());
    let mut backup = path.with_file_name("settings.before-migration.json");
    let mut n = 2;
    while backup.exists() {
        backup = path.with_file_name(format!("settings.before-migration-{n}.json"));
        n += 1;
    }
    std::fs::write(&backup, &text).map_err(|e| format!("could not keep a copy of settings.json ({e}); nothing was changed"))?;
    crate::atomic_write(&path, out.as_bytes()).map_err(|e| e.to_string())?;
    let _ = std::fs::write(Settings::config_dir().join("migration-report.txt"), plan.report());
    Ok(backup)
}

/// The Windows Terminal to migrate from when none is named: the first one found.
pub fn plan_from(path: Option<&Path>) -> Result<(Source, Plan), String> {
    let source = match path {
        Some(p) => Source { label: "Windows Terminal".into(), path: p.to_path_buf() },
        None => sources().into_iter().next().ok_or("No Windows Terminal settings were found on this computer.")?,
    };
    let text = std::fs::read_to_string(&source.path).map_err(|e| format!("{}: {e}", source.path.display()))?;
    let plan = plan(&text, &Env::detect(&source.path))?;
    Ok((source, plan))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Env {
        Env {
            local_state: Some(PathBuf::from("C:\\WT\\LocalState")),
            roaming_state: Some(PathBuf::from("C:\\WT\\RoamingState")),
            fragments: vec![
                Fragment {
                    app: "Git".into(),
                    doc: json!({ "profiles": [{ "guid": "{2ece5bfe-50ed-5f3a-ab87-5cd4baafed2b}", "name": "Git Bash", "commandline": "\"C:/Program Files/Git/bin/bash.exe\" -i -l", "startingDirectory": "%USERPROFILE%" }] }),
                },
                Fragment {
                    app: "Microsoft.WSL".into(),
                    doc: json!({
                        "profiles": [
                            { "updates": "{17bf3de4-5353-5709-bcf9-835bd952a95e}", "hidden": true },
                            { "guid": "{b3f76721-0206-5a62-b627-5e299572a2da}", "name": "Ubuntu-22.04", "commandline": "wsl.exe --distribution-id {x}", "colorScheme": "Ubuntu", "cursorShape": "filledBox", "font": { "face": "Ubuntu Mono", "size": 13 }, "wsl.distribution-type": "ubuntu", "pathTranslationStyle": "wsl" }
                        ],
                        "schemes": [{ "name": "Ubuntu", "background": "#300A24", "foreground": "#FFFFFF" }]
                    }),
                },
            ],
            vs: vec![VsInstall { path: "C:\\VS\\2022".into(), instance: "abc123".into(), line: "2022".into() }],
            azure_installed: false,
            pwsh: Some("\"C:\\pwsh.exe\" -NoLogo".into()),
            sysroot: "C:\\Windows".into(),
            assets: PathBuf::from("C:\\cfg\\migrated"),
        }
    }

    const WT: &str = r##"{
        // comments are allowed
        "defaultProfile": "{b3f76721-0206-5a62-b627-5e299572a2da}",
        "copyOnSelect": true, "initialCols": 116, "initialRows": 32,
        "launchMode": "maximizedFocus", "firstWindowPreference": "persistedWindowLayout",
        "warning.multiLinePaste": "never", "minimizeToNotificationArea": true,
        "actions": [
            { "command": { "action": "sendInput", "input": "git status\r" }, "id": "User.sendInput.1" },
            { "command": "toggleFocusMode", "id": "User.focus" },
            { "command": { "action": "adjustFontSize", "delta": -1 }, "keys": "ctrl+shift+9" }
        ],
        "keybindings": [
            { "id": "Terminal.CopyToClipboard", "keys": "ctrl+c" },
            { "id": "Terminal.DuplicatePaneAuto", "keys": "alt+shift+d" },
            { "id": "Terminal.SwitchToTab3", "keys": "ctrl+alt+4" },
            { "id": "Terminal.MoveFocusLeft", "keys": "alt+left" },
            { "id": "User.sendInput.1", "keys": "ctrl+shift+g" },
            { "id": "User.focus", "keys": "ctrl+shift+z" },
            { "id": "Terminal.NoSuchThing", "keys": "ctrl+shift+y" },
            { "id": null, "keys": "ctrl+shift+w" }
        ],
        "profiles": {
            "defaults": { "font": { "face": "Cascadia Code, Consolas", "size": 11, "weight": 700 }, "opacity": 90, "useAcrylic": true, "bellStyle": ["window", "taskbar"], "closeOnExit": "automatic", "padding": "8" },
            "list": [
                { "guid": "{61c54bbd-c2c6-5271-96e7-009a87ff44bf}", "name": "Windows PowerShell", "commandline": "%SystemRoot%\\System32\\WindowsPowerShell\\v1.0\\powershell.exe", "hidden": false,
                  "background": "#012456", "elevate": true },
                { "guid": "{b453ae62-4e3d-5e58-b989-0a998ec441b8}", "name": "Azure Cloud Shell", "source": "Windows.Terminal.Azure" },
                { "guid": "{2ece5bfe-50ed-5f3a-ab87-5cd4baafed2b}", "name": "Git Bash", "source": "Git", "hidden": true },
                { "guid": "{76157048-1dcf-5e64-a9e1-0d23c13b6f48}", "name": "rancher-desktop", "source": "Microsoft.WSL" },
                { "guid": "{574e775e-4f2a-5b96-ac1e-a2962a402336}", "name": "PowerShell", "source": "Windows.Terminal.PowershellCore" },
                { "guid": "{b3f76721-0206-5a62-b627-5e299572a2da}", "name": "Work / Ubuntu", "source": "Microsoft.WSL",
                  "commandline": "%SystemRoot%\\System32\\wsl.exe -d Ubuntu-22.04", "colorScheme": "Field", "cursorShape": "bar",
                  "backgroundImage": "ms-appdata:///Local/Work/wordmark.png", "backgroundImageOpacity": 0.055, "backgroundImageAlignment": "bottomRight",
                  "icon": "ms-appdata:///Roaming/mark.png", "padding": "22, 18, 22, 16", "scrollbarState": "hidden", "tabTitle": "Work", "tabColor": "#112233FF" },
                { "guid": "{e3cd6177-a22e-510a-ad1e-a0e623f56ff8}", "name": "Developer Command Prompt for VS 2022", "source": "Windows.Terminal.VisualStudio" },
                { "guid": "{eeec5b80-99dd-51ab-8bf8-4395f0ee65f7}", "name": "Developer PowerShell for VS 2022", "source": "Windows.Terminal.VisualStudio", "icon": "ms-appx:///ProfileIcons/x.png" },
                { "guid": "{00000000-0000-0000-0000-000000000001}", "name": "Mystery", "source": "Some.Extension" },
                { "name": "Two looks", "commandline": "cmd.exe", "colorScheme": { "dark": "One Half Dark", "light": "One Half Light" }, "closeOnExit": false }
            ]
        },
        "schemes": [ { "name": "Field", "background": "#0A0604", "foreground": "#F0EBE2" } ],
        "theme": "Mine",
        "themes": [ { "name": "Mine", "tab": { "background": "#221C13FF" }, "tabRow": { "background": "#100C08FF" }, "window": { "applicationTheme": "dark", "useMica": true, "frame": null } } ]
    }"##;

    fn find<'a>(p: &'a Plan, name: &str) -> &'a Value {
        p.profiles.iter().find(|x| x["name"] == name).unwrap_or_else(|| panic!("no profile {name}"))
    }

    #[test]
    fn profiles_get_a_command_line_whatever_made_them() {
        let p = plan(WT, &env()).unwrap();
        assert_eq!(find(&p, "Git Bash")["commandline"], "\"C:/Program Files/Git/bin/bash.exe\" -i -l");
        assert_eq!(find(&p, "Git Bash")["hidden"], true);
        assert_eq!(find(&p, "Git Bash")["startingDirectory"], "%USERPROFILE%");
        assert_eq!(find(&p, "rancher-desktop")["commandline"], "C:\\Windows\\System32\\wsl.exe -d rancher-desktop");
        assert_eq!(find(&p, "rancher-desktop")["startingDirectory"], "~");
        assert_eq!(find(&p, "PowerShell")["commandline"], "\"C:\\pwsh.exe\" -NoLogo");
        assert_eq!(
            find(&p, "Developer Command Prompt for VS 2022")["commandline"],
            "cmd.exe /k \"C:\\VS\\2022\\Common7\\Tools\\VsDevCmd.bat\" -startdir=none -arch=x64 -host_arch=x64"
        );
        let ps = find(&p, "Developer PowerShell for VS 2022");
        assert!(ps["commandline"].as_str().unwrap().contains("Enter-VsDevShell abc123 -SkipAutomaticLocation"));
        assert!(ps.get("icon").is_none(), "a stock Windows Terminal icon is not carried");
        // what cannot run here is left out, and said
        assert!(p.profiles.iter().all(|x| x["name"] != "Mystery"));
        assert_eq!(find(&p, "Azure Cloud Shell")["commandline"], "wt-azure.exe");
        assert!(p.notes.iter().any(|n| n.starts_with("Azure Cloud Shell: saved but inactive")));
        assert!(p.notes.iter().any(|n| n.starts_with("Mystery: left out") && n.contains("Some.Extension")));
        assert_eq!(p.profiles.len(), 9);
    }

    #[test]
    fn a_profile_is_its_fragment_with_the_persons_changes_on_top() {
        let p = plan(WT, &env()).unwrap();
        let w = find(&p, "Work / Ubuntu");
        assert_eq!(w["guid"], "{b3f76721-0206-5a62-b627-5e299572a2da}");
        assert_eq!(w["commandline"], "%SystemRoot%\\System32\\wsl.exe -d Ubuntu-22.04");
        assert_eq!(w["colorScheme"], "Field");
        assert_eq!(w["cursorShape"], "bar");
        assert_eq!(w["font"]["face"], "Ubuntu Mono", "from the fragment: the entry sets no font");
        assert_eq!(w["tabTitle"], "Work");
        assert_eq!(w["tabColor"], "#112233");
        assert_eq!(w["padding"], 20.0);
        assert_eq!(w["closeOnExit"], "graceful", "from the defaults (automatic)");
        assert_eq!(w["backgroundImage"], "C:\\cfg\\migrated\\wordmark.png");
        assert_eq!(w["backgroundImageOpacity"], 0.055);
        assert_eq!(w["icon"], "C:\\cfg\\migrated\\mark.png");
        assert!(p
            .copies
            .contains(&(PathBuf::from("C:\\WT\\LocalState\\Work\\wordmark.png"), PathBuf::from("C:\\cfg\\migrated\\wordmark.png"))));
        assert!(p.copies.contains(&(PathBuf::from("C:\\WT\\RoamingState\\mark.png"), PathBuf::from("C:\\cfg\\migrated\\mark.png"))));
        assert_eq!(w["backgroundImageAlignment"], "bottomRight");
        assert!(p.notes.iter().any(|n| n == "Work / Ubuntu: no counterpart for scrollbarState"), "{:?}", p.notes);
        assert!(p.notes.iter().any(|n| n.contains("padding \"22, 18, 22, 16\" became 20")));
        assert_eq!(p.globals.iter().find(|g| g.0 == "defaultProfile").unwrap().1, "{b3f76721-0206-5a62-b627-5e299572a2da}");
    }

    #[test]
    fn colours_and_schemes() {
        let p = plan(WT, &env()).unwrap();
        let names: Vec<&str> = p.schemes.iter().filter_map(|s| s["name"].as_str()).collect();
        assert!(names.contains(&"Field"));
        // a profile's own background over its scheme becomes a scheme of its own
        let ps = find(&p, "Windows PowerShell");
        assert_eq!(ps["colorScheme"], "Windows PowerShell colours");
        let own = p.schemes.iter().find(|s| s["name"] == "Windows PowerShell colours").unwrap();
        assert_eq!(own["background"], "#012456");
        assert_eq!(own["red"], serde_json::to_value(crate::schemes::ColorScheme::campbell()).unwrap()["red"]);
        assert!(p.notes.iter().any(|n| n.contains("ran as administrator")));
        assert_eq!(find(&p, "Two looks")["colorScheme"], "One Half Dark");
        assert_eq!(find(&p, "Two looks")["closeOnExit"], "never");
        // every scheme a profile names can be loaded
        for s in &p.schemes {
            serde_json::from_value::<crate::schemes::ColorScheme>(s.clone()).unwrap();
        }
    }

    #[test]
    fn global_settings() {
        let p = plan(WT, &env()).unwrap();
        let g = |k: &str| p.globals.iter().find(|g| g.0 == k).map(|g| g.1.clone()).unwrap_or(Value::Null);
        assert_eq!(g("copyOnSelect"), true);
        assert_eq!(g("initialCols"), 116);
        assert_eq!(g("initialRows"), 32);
        assert_eq!(g("launchMode"), "maximized");
        assert_eq!(g("restoreLayout"), true);
        assert_eq!(g("warnAboutMultiLinePaste"), false);
        assert_eq!(g("minimizeToTray"), true);
        assert_eq!(g("font"), json!({ "face": "Cascadia Code", "size": 11, "weight": "bold" }));
        assert_eq!(g("windowOpacity"), 90);
        assert_eq!(g("bellStyle"), "all");
        assert_eq!(g("padding"), 8.0);
        assert_eq!(g("theme"), "dark");
        assert_eq!(g("backdrop"), "mica", "the theme's mica wins over the profiles' acrylic");
        assert_eq!(g("titlebarColor"), "#100C08");
        assert!(p.notes.iter().any(|n| n == "theme \"Mine\": no counterpart for tab.background"), "{:?}", p.notes);
    }

    #[test]
    fn key_bindings_old_and_new() {
        let p = plan(WT, &env()).unwrap();
        let cmd = |keys: &str| {
            let keys = keys::KeyChord::parse(keys).unwrap().config_string();
            p.actions.iter().find(|a| a["keys"] == keys.as_str()).map(|a| a["command"].clone()).unwrap_or(Value::Null)
        };
        assert_eq!(cmd("ctrl+c"), "copy");
        assert_eq!(cmd("alt+shift+d")["action"], "splitPane");
        assert_eq!(cmd("ctrl+alt+4"), json!({ "action": "switchToTab", "index": 3 }));
        assert_eq!(cmd("alt+left"), json!({ "action": "moveFocus", "direction": "left" }));
        assert_eq!(cmd("ctrl+shift+g"), json!({ "action": "sendInput", "input": "git status\r" }));
        assert_eq!(cmd("ctrl+shift+9"), "zoomOut");
        assert_eq!(cmd("ctrl+shift+w"), "unbound");
        assert!(cmd("ctrl+shift+z").is_null() && cmd("ctrl+shift+y").is_null());
        assert!(p.notes.iter().any(|n| n.contains("ctrl+shift+z") && n.contains("no counterpart")));
        assert!(p.notes.iter().any(|n| n.contains("Terminal.NoSuchThing")));
        // every binding brought over is one the terminal understands
        for a in &p.actions {
            let b: keys::KeyBinding = serde_json::from_value(a.clone()).unwrap();
            assert!(b.action().is_some() && b.chords().len() == 1, "{a}");
        }
    }

    #[test]
    fn the_old_flat_profile_list_and_nonsense_are_taken_calmly() {
        let p =
            plan(r#"{ "profiles": [ { "name": "A", "commandline": "a.exe", "fontFace": "Consolas", "fontSize": 10 } ] }"#, &env()).unwrap();
        assert_eq!(p.profiles.len(), 1);
        assert_eq!(p.profiles[0]["font"], json!({ "face": "Consolas", "size": 10 }));
        assert!(plan("not json", &env()).is_err());
        assert!(plan("[]", &env()).is_err());
        let empty = plan("{}", &env()).unwrap();
        assert!(empty.profiles.is_empty() && empty.globals.is_empty() && empty.actions.is_empty());
    }

    #[test]
    fn azure_profile_is_portable_and_keeps_user_choices() {
        use crate::profiles::{AZURE_EXE, AZURE_GUID};
        let mut env = env();
        env.azure_installed = true;
        let source = json!({"defaultProfile":AZURE_GUID, "disabledProfileSources":["Windows.Terminal.Azure"],
            "profiles":{"list":[{"name":"Cloud work","source":"Windows.Terminal.Azure","commandline":"",
                "colorScheme":"Campbell","tabTitle":"Development"}]}});
        let p = plan(&source.to_string(), &env).unwrap();
        let cloud = find(&p, "Cloud work");
        assert_eq!(cloud["guid"], AZURE_GUID);
        assert_eq!(cloud["commandline"], AZURE_EXE);
        assert_eq!(cloud["hidden"], true);
        assert_eq!(cloud["colorScheme"], "Campbell");
        assert_eq!(cloud["tabTitle"], "Development");
        assert!(p.globals.contains(&("defaultProfile".into(), json!(AZURE_GUID))));
        assert!(!p.report().contains("saved but inactive"));
    }

    #[test]
    fn azure_custom_command_survives_migration() {
        let p = plan(r#"{"profiles":[{"name":"Local","source":"Windows.Terminal.Azure","commandline":"local.exe"}]}"#, &env()).unwrap();
        assert_eq!(find(&p, "Local")["commandline"], "local.exe");
    }

    #[test]
    fn everything_planned_loads_as_settings() {
        let p = plan(WT, &env()).unwrap();
        let mut root = Map::new();
        for (k, v) in &p.globals {
            root.insert(k.clone(), v.clone());
        }
        root.insert("profiles".into(), Value::Array(p.profiles.clone()));
        root.insert("schemes".into(), Value::Array(p.schemes.clone()));
        root.insert("actions".into(), Value::Array(p.actions.clone()));
        let s = Settings::from_str(&Value::Object(root).to_string()).unwrap();
        assert_eq!(s.profiles.len(), 9);
        assert_eq!(s.initial_cols, 116);
        assert_eq!(s.titlebar_color, "#100C08");
        assert!(!p.report().is_empty());
    }
}
