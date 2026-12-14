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
    pub profile: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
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
    if s.tabs.is_empty() {
        None
    } else {
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    color: Some("#12A594".into()),
                    layout: Some(SessionNode::Split {
                        axis: "h".into(),
                        ratio: 0.4,
                        a: Box::new(SessionNode::Leaf { profile: "{guid-a}".into(), cwd: None }),
                        b: Box::new(SessionNode::Leaf { profile: "{guid-b}".into(), cwd: Some(r"C:\Work".into()) }),
                    }),
                    focus: 1,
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
