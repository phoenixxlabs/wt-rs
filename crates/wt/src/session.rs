//! Remembering the open tabs between runs (`restoreLayout`): which profile each tab runs, its
//! directory, custom title and colour, and which tab was active. Split trees retain pane focus and proportions.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// A tab's pane layout: one pane, or two halves split side by side ("h") or stacked ("v").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum SessionNode {
    Leaf { profile: String, cwd: Option<String> },
    Split { axis: String, ratio: f32, a: Box<SessionNode>, b: Box<SessionNode> },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionTab {
    /// Indexed by leaf order so two panes of one profile may resume different projects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claude: Vec<crate::claude::Resume>,
    /// Transient, only between UI capture and background discovery.
    #[serde(skip)]
    pub roots: Vec<u32>,
    pub profile: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default)]
    pub folded: bool,
    pub color: Option<String>,
    /// The split layout; absent for a single pane (and in sessions saved by older versions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<SessionNode>,
    /// Which pane (counting leaves left to right, top to bottom) had the focus.
    #[serde(default)]
    pub focus: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub tabs: Vec<SessionTab>,
    pub active: usize,
}

pub fn default_path() -> std::path::PathBuf {
    wt_config::Settings::config_dir().join("session.json")
}

pub fn save_to(path: &Path, s: &Session) -> std::io::Result<()> {
    wt_config::atomic_write(path, &serde_json::to_vec_pretty(s)?)
}

/// A missing, unreadable or empty session is simply "nothing to restore".
pub fn load_from(path: &Path) -> Option<Session> {
    let s: Session = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    // Legacy plaintext layouts are never a source of application launches.
    let mut s = s;
    for tab in &mut s.tabs {
        tab.claude.clear();
    }
    if s.tabs.is_empty() {
        None
    } else {
        Some(s)
    }
}

// Restore automatically only when the command is a plain shell launch.
// An SSH alias or a wrapper script can hide a connection as easily as ssh.exe.
pub(crate) fn needs_consent(command: &str) -> bool {
    let command = command.trim();
    let (exe, args) = if let Some(rest) = command.strip_prefix('"') {
        let Some(pair) = rest.split_once('"') else { return true };
        pair
    } else {
        command.split_once(char::is_whitespace).unwrap_or((command, ""))
    };
    let name = std::path::Path::new(exe).file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    let args = args.trim().to_ascii_lowercase();
    match name.strip_suffix(".exe").unwrap_or(&name) {
        "cmd" => !matches!(args.as_str(), "" | "/d"),
        "cmd-rs" | "nu" | "fish" | "zsh" | "sh" => !args.is_empty(),
        "powershell" | "pwsh" => !matches!(args.as_str(), "" | "-nologo" | "-noprofile"),
        "bash" => !matches!(args.as_str(), "" | "--login -i" | "-l" | "-i"),
        "wsl" => {
            let mut words = args.split_whitespace();
            !args.is_empty()
                && !(matches!(words.next(), Some("-d" | "--distribution" | "--distribution-id"))
                    && words.next().is_some_and(|s| !s.starts_with('-'))
                    && words.next().is_none())
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restoring_remote_or_custom_commands_requires_consent() {
        for cmd in [
            r#""C:\Windows\System32\OpenSSH\ssh.exe" example"#,
            "ssh example",
            "cmd /k ssh example",
            "pwsh -c ssh example",
            "wsl -d Ubuntu -- ssh example",
            "plink.exe example",
            "connect.bat",
            "wt-azure.exe",
        ] {
            assert!(needs_consent(cmd), "{cmd}");
        }
        for cmd in
            [r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo"#, "cmd-rs.exe", "cmd.exe /d", "bash --login -i", "wsl.exe -d Ubuntu"]
        {
            assert!(!needs_consent(cmd), "{cmd}");
        }
    }

    #[test]
    fn roundtrips_through_a_file_and_ignores_garbage() {
        let dir = std::env::temp_dir().join(format!("wt-rs-session-test-{}", std::process::id()));
        let p = dir.join("session.json");
        let s = Session {
            tabs: vec![
                SessionTab {
                    profile: "{guid-a}".into(),
                    cwd: Some(r"C:\Work".into()),
                    title: Some("build".into()),
                    group: Some("PhoenixxLabs".into()),
                    folded: true,
                    color: Some("#12A594".into()),
                    layout: Some(SessionNode::Split {
                        axis: "h".into(),
                        ratio: 0.4,
                        a: Box::new(SessionNode::Leaf { profile: "{guid-a}".into(), cwd: None }),
                        b: Box::new(SessionNode::Leaf { profile: "{guid-b}".into(), cwd: Some(r"C:\Work".into()) }),
                    }),
                    focus: 1,
                    ..Default::default()
                },
                SessionTab { profile: "{guid-b}".into(), ..Default::default() },
            ],
            active: 1,
        };
        save_to(&p, &s).unwrap();
        assert_eq!(load_from(&p), Some(s));
        std::fs::write(&p, "{ not json").unwrap();
        assert_eq!(load_from(&p), None);
        std::fs::write(&p, r#"{"tabs":[],"active":0}"#).unwrap();
        assert_eq!(load_from(&p), None, "an empty session restores nothing");
        assert_eq!(load_from(&dir.join("missing.json")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
