//! Settings: JSON-with-comments loading, profiles, colour schemes, key bindings.

mod storage;
pub use storage::atomic_write;
use storage::{load_or_create, settings_text};
mod json;
pub mod keys;
pub mod migrate;
pub mod profiles;
pub mod schemes;

pub use keys::*;
pub use schemes::ColorScheme;

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FontSettings {
    pub face: String,
    pub size: f32,
    pub weight: String, // "normal" | "bold" | ...
    pub line_height: f32,
    pub ligatures: bool,
}

impl Default for FontSettings {
    fn default() -> Self {
        FontSettings { face: "Cascadia Mono".into(), size: 12.0, weight: "normal".into(), line_height: 1.0, ligatures: true }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CursorStyle {
    Bar,
    Underscore,
    FilledBox,
    EmptyBox,
    DoubleUnderscore,
    VintageCursor,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Profile {
    pub guid: String,
    pub name: String,
    pub commandline: String,
    pub starting_directory: Option<String>,
    pub color_scheme: Option<String>,
    pub font: Option<FontSettings>,
    pub cursor_shape: Option<CursorStyle>,
    pub cursor_blink: Option<bool>,
    pub opacity: Option<u8>,
    pub padding: Option<f32>,
    pub tab_title: Option<String>,
    pub suppress_application_title: bool,
    pub tab_color: Option<String>,
    pub close_on_exit: String, // "graceful" | "always" | "never"
    pub hidden: bool,
    pub environment: std::collections::BTreeMap<String, String>,
    pub icon: Option<String>,
    pub history_size: Option<usize>,
    pub background_image: Option<String>,
    pub background_image_opacity: Option<f32>,
    /// "none" | "fill" | "uniform" | "uniformToFill" (the default), as in Windows Terminal.
    pub background_image_stretch_mode: Option<String>,
    /// "center" (the default), "left", "top", "right", "bottom", "topLeft", "topRight", "bottomLeft", "bottomRight".
    pub background_image_alignment: Option<String>,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            guid: String::new(),
            name: "Profile".into(),
            commandline: "cmd.exe".into(),
            starting_directory: None,
            color_scheme: None,
            font: None,
            cursor_shape: None,
            cursor_blink: None,
            opacity: None,
            padding: None,
            tab_title: None,
            suppress_application_title: false,
            tab_color: None,
            close_on_exit: "graceful".into(),
            hidden: false,
            environment: Default::default(),
            icon: None,
            history_size: None,
            background_image: None,
            background_image_opacity: None,
            background_image_stretch_mode: None,
            background_image_alignment: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub default_profile: String,
    pub initial_cols: u16,
    pub initial_rows: u16,
    pub history_size: usize,
    pub copy_on_select: bool,
    pub trim_block_selection: bool,
    /// Build each new tab's environment fresh from the user's Windows environment instead of copying
    /// wt-rs's own (which carries whatever launched it, e.g. NO_COLOR from a tool shell). As in Windows Terminal.
    #[serde(rename = "compatibility.reloadEnvironmentVariables")]
    pub reload_environment_variables: bool,
    pub word_delimiters: String,
    pub theme: String, // "dark" | "light" | "system"
    pub always_show_tabs: bool,
    pub show_tabs_in_titlebar: bool,
    pub tab_position: String,
    /// Preferred side tab width in device-independent pixels.
    pub sidebar_width: u32,
    pub tab_width_mode: String,
    pub confirm_close_all_tabs: bool,
    pub warn_about_multi_line_paste: bool,
    pub snap_to_grid_on_resize: bool,
    pub use_acrylic: bool,
    /// System backdrop behind translucent areas: "none" | "mica" | "acrylic" | "tabbed" (Windows 11).
    /// `useAcrylic: true` is the older spelling of "acrylic".
    pub backdrop: String,
    pub window_opacity: u8,
    pub padding: f32,
    pub scroll_sensitivity: f32,
    pub bell_style: String, // "none" | "audible" | "window" | "taskbar" | "all"
    pub focus_follow_mouse: bool,
    pub minimize_to_tray: bool,
    pub launch_mode: String, // "default" | "maximized" | "fullscreen" | "focus"
    pub restore_layout: bool,
    pub session_recovery: bool,
    pub remove_trailing_whitespace_on_paste: bool,
    pub smart_url_open: bool,
    pub font: FontSettings,
    pub cursor_shape: CursorStyle,
    pub cursor_blink: bool,
    pub color_scheme: String,
    pub inactive_pane_dim: f32,
    pub profiles: Vec<Profile>,
    pub schemes: Vec<ColorScheme>,
    pub actions: Vec<KeyBinding>,
    pub render_gpu: bool,
    /// Show a live frame-rate readout (and repaint continuously so it measures what the display can do).
    pub show_fps: bool,
    /// Pause idle blinking and release graphics resources for dormant windows.
    pub trim_idle_memory: bool,
    /// Motion in the window's own parts: the notification's fade, the moving progress bar.
    pub animations: bool,
    /// Milliseconds between the cursor's on and off.
    pub cursor_blink_rate: u32,
    /// Seconds a notification stays.
    pub notification_time: f32,
    /// The colour of markers, focus outlines and progress ("" = taken from the colour scheme).
    pub accent_color: String,
    /// The title bar's colour ("" = worked out from the colour scheme).
    pub titlebar_color: String,
    /// Where tabs get their colours: "scheme" (each its own), "accent" (all the accent), "none".
    pub tab_colors: String,
    /// The colour wash and halo on the active tab.
    pub tab_glow: bool,
    /// Dragging a tab off the strip makes it a window.
    pub tab_tear_off: bool,
    /// How solid a tab's window is while it is carried, and while it is over a strip it can land on (percent).
    pub tab_drag_opacity: u8,
    pub tab_drop_opacity: u8,
    /// The colour of the mark that shows where a carried tab lands ("" = the accent).
    pub drop_marker_color: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            default_profile: String::new(),
            initial_cols: 120,
            initial_rows: 30,
            history_size: 20_000,
            copy_on_select: false,
            trim_block_selection: true,
            reload_environment_variables: true,
            word_delimiters: " /\\()\"'-.,:;<>~!@#$%^&*|+=[]{}~?│".into(),
            theme: "dark".into(),
            always_show_tabs: true,
            show_tabs_in_titlebar: true,
            tab_position: "top".into(),
            sidebar_width: 212,
            tab_width_mode: "equal".into(),
            confirm_close_all_tabs: true,
            warn_about_multi_line_paste: true,
            snap_to_grid_on_resize: true,
            use_acrylic: false,
            backdrop: "none".into(),
            window_opacity: 100,
            padding: 8.0,
            scroll_sensitivity: 1.0,
            bell_style: "audible".into(),
            focus_follow_mouse: false,
            minimize_to_tray: false,
            launch_mode: "default".into(),
            restore_layout: false,
            session_recovery: true,
            remove_trailing_whitespace_on_paste: true,
            smart_url_open: true,
            font: FontSettings::default(),
            cursor_shape: CursorStyle::Bar,
            cursor_blink: true,
            color_scheme: "Tokyo Night".into(),
            inactive_pane_dim: 0.35,
            profiles: Vec::new(),
            schemes: Vec::new(),
            actions: Vec::new(),
            render_gpu: true,
            show_fps: false,
            trim_idle_memory: true,
            animations: true,
            cursor_blink_rate: 530,
            notification_time: 2.2,
            accent_color: String::new(),
            titlebar_color: String::new(),
            tab_colors: "scheme".into(),
            tab_glow: true,
            tab_tear_off: true,
            tab_drag_opacity: 85,
            tab_drop_opacity: 50,
            drop_marker_color: String::new(),
        }
    }
}

/// The fully-resolved view of a profile + global defaults.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct EffectiveProfile {
    pub profile: Profile,
    pub font: FontSettings,
    pub scheme: ColorScheme,
    pub cursor_shape: CursorStyle,
    pub cursor_blink: bool,
    pub opacity: u8,
    pub padding: f32,
    pub history_size: usize,
}

impl Settings {
    pub fn config_dir() -> PathBuf {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        base.join("wt-rs")
    }
    pub fn settings_path() -> PathBuf {
        Self::config_dir().join("settings.json")
    }

    /// Load settings from disk, creating a commented default file on first run.
    /// Returns the settings plus any warnings (parse errors fall back to defaults).
    pub fn load() -> (Settings, Vec<String>) {
        let path = Self::settings_path();
        let mut warnings = Vec::new();
        let text = match load_or_create(&path) {
            Ok(t) => Some(t),
            Err(e) => {
                warnings.push(format!("settings.json: {e}; using defaults"));
                None
            }
        };
        let mut s = match text {
            Some(t) => match Settings::from_str(&t) {
                Ok(s) => s,
                Err(e) => {
                    warnings.push(format!("settings.json: {e}; using defaults"));
                    Settings::default()
                }
            },
            None => Settings::default(),
        };
        s.finalize();
        (s, warnings)
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(text: &str) -> Result<Settings, String> {
        let clean = json::strip_jsonc(text);
        serde_json::from_str::<Settings>(&clean).map_err(|e| e.to_string())
    }

    /// Persist one top-level setting into settings.json, keeping comments and everything else.
    /// `raw` is the JSON-encoded value. Writes the default template first if there is no file.
    pub fn write_key(key: &str, raw: &str) -> Result<(), String> {
        let path = Self::settings_path();
        let text = settings_text(&path)?;
        let out = json::set_top_level(&text, key, raw).ok_or_else(|| "settings.json has no top-level object".to_string())?;
        if Settings::from_str(&out).is_err() {
            return Err("refusing to write: the edit would not parse".into());
        }
        let _ = std::fs::create_dir_all(Self::config_dir());
        atomic_write(&path, out.as_bytes()).map_err(|e| e.to_string())
    }

    /// Persist one key of one profile. The profile is found by guid or name in settings.json's
    /// `profiles` array; a detected profile that is not in the file yet is added first. `raw` is the
    /// JSON value, or `null` to remove the key. Only the `profiles` array is rewritten (comments
    /// inside it are not kept); everything else in the file is untouched.
    pub fn write_profile_key(profile: &str, key: &str, raw: &str) -> Result<(), String> {
        let path = Self::settings_path();
        let text = settings_text(&path)?;
        let clean = json::strip_jsonc(&text);
        let mut root: serde_json::Value = serde_json::from_str(&clean).map_err(|e| e.to_string())?;
        let value: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        let obj = root.as_object_mut().ok_or("settings.json is not an object")?;
        let arr = obj.entry("profiles").or_insert_with(|| serde_json::json!([])).as_array_mut().ok_or("profiles is not an array")?;
        let found = arr.iter().position(|p| {
            p.get("guid").and_then(|g| g.as_str()) == Some(profile) || p.get("name").and_then(|n| n.as_str()) == Some(profile)
        });
        let idx = match found {
            Some(i) => i,
            None => {
                // a detected profile: seed the entry with what identifies it
                let (s, _) = Settings::load_for_edit();
                let p = s.profile(profile).ok_or("unknown profile")?;
                arr.push(serde_json::json!({ "guid": p.guid, "name": p.name, "commandline": p.commandline }));
                arr.len() - 1
            }
        };
        let entry = arr[idx].as_object_mut().ok_or("profile is not an object")?;
        if value.is_null() {
            entry.remove(key);
        } else {
            entry.insert(key.to_string(), value);
        }
        let pretty = serde_json::to_string_pretty(&obj["profiles"]).map_err(|e| e.to_string())?;
        let out = json::set_top_level(&text, "profiles", &pretty).ok_or("settings.json has no top-level object")?;
        if Settings::from_str(&out).is_err() {
            return Err("refusing to write: the edit would not parse".into());
        }
        let _ = std::fs::create_dir_all(Self::config_dir());
        atomic_write(&path, out.as_bytes()).map_err(|e| e.to_string())
    }

    /// Read one of the top-level arrays (`profiles`, `actions`), let `f` change it, write it back
    /// (comments elsewhere in the file are kept) and refuse results that would not load.
    fn edit_array(key: &str, f: impl FnOnce(&mut Vec<serde_json::Value>) -> Result<(), String>) -> Result<(), String> {
        let path = Self::settings_path();
        let text = settings_text(&path)?;
        let clean = json::strip_jsonc(&text);
        let mut root: serde_json::Value = serde_json::from_str(&clean).map_err(|e| e.to_string())?;
        let obj = root.as_object_mut().ok_or("settings.json is not an object")?;
        let arr = obj.entry(key).or_insert_with(|| serde_json::json!([])).as_array_mut().ok_or_else(|| format!("{key} is not an array"))?;
        f(arr)?;
        let pretty = serde_json::to_string_pretty(&obj[key]).map_err(|e| e.to_string())?;
        let out = json::set_top_level(&text, key, &pretty).ok_or("settings.json has no top-level object")?;
        if Settings::from_str(&out).is_err() {
            return Err("refusing to write: the edit would not parse".into());
        }
        let _ = std::fs::create_dir_all(Self::config_dir());
        atomic_write(&path, out.as_bytes()).map_err(|e| e.to_string())
    }

    fn new_guid(seed: &str) -> String {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        profiles::guid_for(&format!("{seed}-{nanos}"))
    }

    /// Add a profile; returns its guid.
    pub fn add_profile(name: &str, commandline: &str) -> Result<String, String> {
        let guid = Self::new_guid(name);
        let g = guid.clone();
        Self::edit_array("profiles", move |arr| {
            arr.push(serde_json::json!({ "guid": g, "name": name, "commandline": commandline }));
            Ok(())
        })?;
        Ok(guid)
    }

    /// Copy a profile (all its settings); returns the new guid.
    pub fn duplicate_profile(id: &str) -> Result<String, String> {
        let (s, _) = Settings::load_for_edit();
        let src = s.profile(id).ok_or("unknown profile")?.clone();
        let guid = Self::new_guid(&src.name);
        let g = guid.clone();
        Self::edit_array("profiles", move |arr| {
            let existing = arr
                .iter()
                .find(|p| {
                    p.get("guid").and_then(|x| x.as_str()) == Some(src.guid.as_str())
                        || p.get("name").and_then(|x| x.as_str()) == Some(src.name.as_str())
                })
                .cloned();
            let mut entry = existing.unwrap_or_else(|| serde_json::json!({ "commandline": src.commandline }));
            let o = entry.as_object_mut().ok_or("profile is not an object")?;
            o.insert("guid".into(), g.clone().into());
            o.insert("name".into(), format!("{} (copy)", src.name).into());
            o.remove("hidden");
            arr.push(entry);
            Ok(())
        })?;
        Ok(guid)
    }

    /// Delete a profile you made; a profile Windows detected (PowerShell, Git Bash...) is hidden
    /// instead, because it would simply reappear.
    pub fn remove_profile(id: &str) -> Result<(), String> {
        let (s, _) = Settings::load_for_edit();
        let p = s.profile(id).ok_or("unknown profile")?.clone();
        let detected = profiles::detect().iter().any(|d| d.guid == p.guid || d.name == p.name);
        Self::edit_array("profiles", move |arr| {
            let pos = arr.iter().position(|e| {
                e.get("guid").and_then(|x| x.as_str()) == Some(p.guid.as_str())
                    || e.get("name").and_then(|x| x.as_str()) == Some(p.name.as_str())
            });
            match (pos, detected) {
                (Some(i), false) => {
                    arr.remove(i);
                }
                (Some(i), true) => {
                    if let Some(o) = arr[i].as_object_mut() {
                        o.insert("hidden".into(), true.into());
                    }
                }
                (None, true) => {
                    arr.push(serde_json::json!({ "guid": p.guid, "name": p.name, "commandline": p.commandline, "hidden": true }))
                }
                (None, false) => {}
            }
            Ok(())
        })
    }

    /// Names of the schemes written in settings.json (new ones and edited built-ins).
    pub fn user_scheme_names() -> Vec<String> {
        let text = std::fs::read_to_string(Self::settings_path()).unwrap_or_default();
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&json::strip_jsonc(&text)) else { return Vec::new() };
        v.get("schemes")
            .and_then(|s| s.as_array())
            .map(|a| a.iter().filter_map(|e| e.get("name").and_then(|n| n.as_str()).map(String::from)).collect())
            .unwrap_or_default()
    }

    pub fn is_builtin_scheme(name: &str) -> bool {
        schemes::builtin().iter().any(|s| s.name == name)
    }

    /// Change one field of a colour scheme. Editing a built-in writes an override with the same
    /// name (the built-in itself is never touched); `null` removes an optional colour.
    pub fn set_scheme_key(name: &str, key: &str, raw: &str) -> Result<(), String> {
        let value: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        let (s, _) = Settings::load_for_edit();
        let base = serde_json::to_value(s.schemes.iter().find(|c| c.name == name).ok_or("unknown scheme")?).map_err(|e| e.to_string())?;
        Self::edit_array("schemes", move |arr| {
            let i = match arr.iter().position(|e| e.get("name").and_then(|n| n.as_str()) == Some(name)) {
                Some(i) => i,
                None => {
                    arr.push(base);
                    arr.len() - 1
                }
            };
            let o = arr[i].as_object_mut().ok_or("scheme is not an object")?;
            // a cleared colour is written as null: a missing key would fall back to Campbell's
            o.insert(key.to_string(), value);
            Ok(())
        })
    }

    /// Copy a scheme under a new, unused name; returns the name.
    pub fn duplicate_scheme(name: &str) -> Result<String, String> {
        let (s, _) = Settings::load_for_edit();
        let src = s.schemes.iter().find(|c| c.name == name).ok_or("unknown scheme")?.clone();
        let mut new_name = format!("{name} copy");
        let mut n = 2;
        while s.schemes.iter().any(|c| c.name == new_name) {
            new_name = format!("{name} copy {n}");
            n += 1;
        }
        let mut v = serde_json::to_value(&src).map_err(|e| e.to_string())?;
        v["name"] = new_name.clone().into();
        Self::edit_array("schemes", |arr| {
            arr.push(v);
            Ok(())
        })?;
        Ok(new_name)
    }

    /// Delete a scheme you made, or drop the edits of a built-in (back to its original colours).
    pub fn remove_scheme(name: &str) -> Result<(), String> {
        Self::edit_array("schemes", |arr| {
            let before = arr.len();
            arr.retain(|e| e.get("name").and_then(|n| n.as_str()) != Some(name));
            if arr.len() == before {
                return Err("nothing to remove".into());
            }
            Ok(())
        })
    }

    /// Move a key binding (`command`, currently on `old`) to a new key chord, or unbind it.
    pub fn set_binding(command: &str, old: &str, new: Option<&str>) -> Result<(), String> {
        let cmd: serde_json::Value = serde_json::from_str(command).map_err(|e| e.to_string())?;
        Self::edit_array("actions", |arr| {
            let same =
                |e: &serde_json::Value, keys: &str| e.get("command") == Some(&cmd) && e.get("keys").and_then(|k| k.as_str()) == Some(keys);
            arr.retain(|e| !same(e, old) && new.is_none_or(|n| !same(e, n)));
            if new != Some(old) {
                arr.push(serde_json::json!({ "command": "unbound", "keys": old }));
            }
            if let Some(n) = new {
                arr.push(serde_json::json!({ "command": cmd, "keys": n }));
            }
            Ok(())
        })
    }

    /// Back to the default key bindings.
    pub fn reset_bindings() -> Result<(), String> {
        Self::edit_array("actions", |arr| {
            arr.clear();
            Ok(())
        })
    }

    /// Settings as the app sees them (detected profiles merged in), without touching the file.
    pub fn load_for_edit() -> (Settings, Vec<String>) {
        let text = std::fs::read_to_string(Self::settings_path()).unwrap_or_default();
        let mut s = Settings::from_str(&text).unwrap_or_default();
        s.finalize();
        (s, Vec::new())
    }

    /// Fill in detected profiles, built-in schemes and default key bindings.
    pub fn finalize(&mut self) {
        self.sidebar_width = self.sidebar_width.clamp(96, 16384);
        // Profiles: user-defined first, then any detected ones not already present.
        self.merge_profiles(profiles::detect());
        self.finish_settings();
    }

    fn merge_profiles(&mut self, detected: Vec<Profile>) {
        // A migrated profile stays in settings.json while the optional helper is absent.
        if !detected.iter().any(|d| d.commandline == profiles::AZURE_EXE) {
            self.profiles.retain(|p| p.commandline != profiles::AZURE_EXE);
        }
        self.add_detected_profiles(detected);
    }

    /// A live scan only appends profiles. Never change existing profile indices or user overrides.
    pub fn add_detected_profiles(&mut self, detected: Vec<Profile>) {
        for d in detected {
            let exists = self.profiles.iter().any(|p| {
                (!p.guid.is_empty() && p.guid.eq_ignore_ascii_case(&d.guid))
                    || p.name.eq_ignore_ascii_case(&d.name)
                    || (d.commandline == profiles::AZURE_EXE && p.commandline == profiles::AZURE_EXE)
            });
            if !exists {
                self.profiles.push(d);
            }
        }
    }

    fn finish_settings(&mut self) {
        for p in &mut self.profiles {
            if p.guid.is_empty() {
                p.guid = profiles::guid_for(&p.name);
            }
        }
        if self.profiles.is_empty() {
            self.profiles.push(Profile {
                guid: profiles::guid_for("Command Prompt"),
                name: "Command Prompt".into(),
                commandline: "cmd.exe".into(),
                ..Default::default()
            });
        }
        if self.default_profile.is_empty()
            || !self.profiles.iter().any(|p| p.guid == self.default_profile || p.name == self.default_profile)
        {
            self.default_profile = self.profiles[0].guid.clone();
        }
        // Schemes: built-ins, user schemes override by name.
        let mut all = schemes::builtin();
        for u in std::mem::take(&mut self.schemes) {
            if let Some(e) = all.iter_mut().find(|s| s.name == u.name) {
                *e = u;
            } else {
                all.push(u);
            }
        }
        self.schemes = all;
        // Bindings: defaults, user bindings override by key chord (or unbind with command "unbound").
        let mut binds = keys::default_bindings();
        for u in std::mem::take(&mut self.actions) {
            for chord in u.chords() {
                binds.retain(|b| !b.chords().contains(&chord));
            }
            if !u.is_unbound() {
                binds.push(u);
            }
        }
        self.actions = binds;
    }

    pub fn profile(&self, id: &str) -> Option<&Profile> {
        // "#n": the nth visible profile (1-based), as used by the ctrl+shift+1..9 shortcuts
        if let Some(n) = id.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
            return self.profiles.iter().filter(|p| !p.hidden).nth(n.saturating_sub(1));
        }
        self.profiles.iter().find(|p| p.guid == id || p.name == id)
    }

    pub fn default_profile(&self) -> &Profile {
        self.profile(&self.default_profile).unwrap_or(&self.profiles[0])
    }

    /// The effective DWM system backdrop: Some(DWMSBT_* value) when one is wanted.
    pub fn backdrop_kind(&self) -> Option<i32> {
        let name = if self.backdrop.eq_ignore_ascii_case("none") && self.use_acrylic { "acrylic" } else { self.backdrop.as_str() };
        match name.to_ascii_lowercase().as_str() {
            "mica" => Some(2),
            "acrylic" => Some(3),
            "tabbed" | "micaalt" => Some(4),
            _ => None,
        }
    }

    /// Background opacity (0..=1) for a given percentage, applying the backdrop rule above.
    pub fn bg_alpha(&self, percent: u8) -> f32 {
        let p = if self.backdrop_kind().is_some() && percent >= 100 { 85 } else { percent.min(100) };
        p as f32 / 100.0
    }

    pub fn scheme(&self, name: &str) -> ColorScheme {
        self.schemes.iter().find(|s| s.name == name).cloned().unwrap_or_else(ColorScheme::campbell)
    }

    pub fn effective(&self, p: &Profile) -> EffectiveProfile {
        let font = p.font.clone().unwrap_or_else(|| self.font.clone());
        let scheme = self.scheme(p.color_scheme.as_deref().unwrap_or(&self.color_scheme));
        EffectiveProfile {
            profile: p.clone(),
            font,
            scheme,
            cursor_shape: p.cursor_shape.unwrap_or(self.cursor_shape),
            cursor_blink: p.cursor_blink.unwrap_or(self.cursor_blink),
            opacity: p.opacity.unwrap_or(self.window_opacity),
            padding: p.padding.unwrap_or(self.padding),
            history_size: p.history_size.unwrap_or(self.history_size),
        }
    }
}

pub const DEFAULT_SETTINGS_FILE: &str = r##"// wt-rs settings. Comments and trailing commas are allowed.
// Everything shown here is optional; delete a line to get the default.
{
    "defaultProfile": "",
    "colorScheme": "Tokyo Night",
    "font": { "face": "Cascadia Mono", "size": 12 },
    "cursorShape": "bar",
    "historySize": 20000,
    "copyOnSelect": false,
    "padding": 8,
    "windowOpacity": 100,
    // Windows 11 backdrop behind translucent areas: "mica", "acrylic", "tabbed" or "none".
    // With a backdrop set and windowOpacity left at 100, the background is drawn 85% opaque so
    // the backdrop is visible; lower windowOpacity to show more of it.
    // "backdrop": "mica",

    // Extra bindings. Use "command": "unbound" to remove a default.
    // "actions": [ { "command": "newTab", "keys": "ctrl+shift+t" } ],

    // Custom schemes use the same shape as Windows Terminal's.
    // "schemes": [ { "name": "Mine", "background": "#101010", "foreground": "#d0d0d0" } ],

    "profiles": []
}
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_edit_text_roundtrip() {
        // the same edit steps write_profile_key performs, on text instead of the real file
        let text = "// keep me
{
  \"padding\": 4,
  \"profiles\": [ { \"name\": \"A\", \"commandline\": \"cmd.exe\" } ]
}
";
        let mut root: serde_json::Value = serde_json::from_str(&crate::json::strip_jsonc(text)).unwrap();
        let arr = root["profiles"].as_array_mut().unwrap();
        arr[0].as_object_mut().unwrap().insert("opacity".into(), serde_json::json!(70));
        let pretty = serde_json::to_string_pretty(&root["profiles"]).unwrap();
        let out = crate::json::set_top_level(text, "profiles", &pretty).unwrap();
        let s = Settings::from_str(&out).unwrap();
        assert_eq!(s.profiles[0].opacity, Some(70));
        assert_eq!(s.padding, 4.0);
        assert!(out.starts_with("// keep me"));
    }

    #[test]
    fn parses_jsonc_with_comments_and_trailing_commas() {
        let s = Settings::from_str(
            r#"{
            // comment
            "historySize": 500, /* inline */
            "font": { "face": "Consolas", "size": 14, },
            "profiles": [ { "name": "x", "commandline": "cmd.exe", }, ],
        }"#,
        )
        .unwrap();
        assert_eq!(s.history_size, 500);
        assert_eq!(s.font.face, "Consolas");
        assert_eq!(s.profiles.len(), 1);
    }

    #[test]
    fn comment_markers_inside_strings_survive() {
        let s = Settings::from_str(r#"{ "wordDelimiters": "// /* */ ,", }"#).unwrap();
        assert_eq!(s.word_delimiters, "// /* */ ,");
    }

    #[test]
    fn backdrop_and_opacity_rules() {
        let mut s = Settings::default();
        assert_eq!((s.backdrop_kind(), s.bg_alpha(100)), (None, 1.0));
        assert_eq!(s.bg_alpha(60), 0.6);
        s.backdrop = "Mica".into();
        assert_eq!(s.backdrop_kind(), Some(2));
        assert_eq!(s.bg_alpha(100), 0.85, "a backdrop needs some transparency to show");
        assert_eq!(s.bg_alpha(70), 0.7);
        s.backdrop = "none".into();
        s.use_acrylic = true;
        assert_eq!(s.backdrop_kind(), Some(3), "useAcrylic is the old spelling");
    }

    #[test]
    fn optional_azure_never_duplicates_a_renamed_profile_or_leaves_a_broken_default() {
        let profile = Profile { name: "Work".into(), guid: "custom".into(), commandline: profiles::AZURE_EXE.into(), ..Default::default() };
        let mut s = Settings { profiles: vec![profile.clone()], default_profile: "custom".into(), ..Default::default() };
        s.merge_profiles(vec![Profile { name: profiles::AZURE_NAME.into(), guid: profiles::AZURE_GUID.into(), ..profile }]);
        assert_eq!(s.profiles.len(), 1);
        assert_eq!(s.default_profile().name, "Work");
        s.merge_profiles(vec![]);
        s.finish_settings();
        assert_eq!(s.default_profile().commandline, "cmd.exe");
    }

    #[test]
    fn scanning_preserves_hidden_and_custom_profiles() {
        let mut s = Settings::default();
        let hidden = Profile { name: "Private".into(), guid: "id".into(), hidden: true, ..Default::default() };
        let custom = Profile { name: "Git Bash".into(), commandline: "custom".into(), ..Default::default() };
        s.profiles = vec![hidden, custom];
        let detected = vec![
            Profile { guid: "ID".into(), name: "Renamed".into(), ..Default::default() },
            Profile { name: "git bash".into(), ..Default::default() },
            Profile { name: "Extra".into(), guid: "new".into(), ..Default::default() },
        ];
        s.add_detected_profiles(detected.clone());
        s.add_detected_profiles(detected);
        assert_eq!(s.profiles.len(), 3);
        assert!(s.profiles[0].hidden);
        assert_eq!(s.profiles[1].commandline, "custom");
        assert_eq!(s.profiles[2].name, "Extra");
    }

    #[test]
    fn finalize_fills_profiles_schemes_and_bindings() {
        let mut s = Settings::default();
        s.finalize();
        assert!(!s.profiles.is_empty());
        assert!(s.schemes.iter().any(|x| x.name == "Campbell"));
        assert!(s.actions.iter().any(|b| matches!(b.action(), Some(Action::NewTab { .. }))));
        assert!(!s.default_profile.is_empty());
    }

    #[test]
    fn user_binding_overrides_default() {
        let mut s = Settings::from_str(
            r#"{ "actions": [ { "command": "unbound", "keys": "ctrl+shift+t" }, { "command": "closePane", "keys": "ctrl+shift+q" } ] }"#,
        )
        .unwrap();
        s.finalize();
        let ctrl_shift_t = KeyChord::parse("ctrl+shift+t").unwrap();
        assert!(s.actions.iter().all(|b| !b.chords().contains(&ctrl_shift_t)));
        let q = KeyChord::parse("ctrl+shift+q").unwrap();
        assert!(s.actions.iter().any(|b| b.chords().contains(&q)));
    }
}

#[cfg(test)]
mod bom_tests {
    use super::*;

    #[test]
    fn a_byte_order_mark_does_not_break_loading() {
        let s = Settings::from_str("\u{feff}// hi\n{ \"minimizeToTray\": true, \"windowOpacity\": 40 }").unwrap();
        assert!(s.minimize_to_tray);
        assert_eq!(s.window_opacity, 40);
    }
}
