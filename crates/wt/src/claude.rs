//! Claude Code exposes interactive session records keyed by Windows PID.
//! No terminal text, prompts, environment variables or command lines are saved.
use crate::session::Session;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, io::Read, path::PathBuf};
use windows::Win32::{
    Foundation::{CloseHandle, FILETIME},
    System::{Diagnostics::ToolHelp::*, Threading::*},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resume {
    pub leaf: usize,
    pub id: String,
    pub cwd: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    pid: u32,
    proc_start: String,
    session_id: String,
    cwd: String,
    kind: String,
}

fn uuid(s: &str) -> bool {
    s.len() == 36 && s.bytes().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == b'-' } else { c.is_ascii_hexdigit() })
}

pub fn directory() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("USERPROFILE")?).join(".claude/sessions"))
}

fn started(pid: u32) -> Option<u64> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut start = FILETIME::default();
        let mut end = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let ok = GetProcessTimes(h, &mut start, &mut end, &mut kernel, &mut user);
        let _ = CloseHandle(h);
        ok.ok()?;
        Some((u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime))
    }
}

fn records() -> Vec<Record> {
    let Some(entries) = directory().and_then(|d| fs::read_dir(d).ok()) else { return vec![] };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != "json" || !entry.file_type().ok()?.is_file() {
                return None;
            }
            let pid = path.file_stem()?.to_str()?.parse::<u32>().ok()?;
            let r: Record = serde_json::from_reader(fs::File::open(path).ok()?.take(64 * 1024)).ok()?;
            (r.kind == "interactive" && r.pid == pid && uuid(&r.session_id) && started(pid)? == r.proc_start.parse::<u64>().ok()?)
                .then_some(r)
        })
        .collect()
}

fn parents() -> HashMap<u32, u32> {
    let mut tree = HashMap::new();
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return tree };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut next = Process32FirstW(h, &mut e);
        while next.is_ok() {
            tree.insert(e.th32ProcessID, e.th32ParentProcessID);
            next = Process32NextW(h, &mut e);
        }
        let _ = CloseHandle(h);
    }
    tree
}

fn belongs(mut pid: u32, root: u32, tree: &HashMap<u32, u32>) -> bool {
    for _ in 0..32 {
        if root == 0 || pid == 0 {
            break;
        }
        if pid == root {
            return true;
        }
        let Some(&parent) = tree.get(&pid) else { break };
        pid = parent;
    }
    false
}

pub fn capture(s: &mut Session) {
    let active = records();
    let tree = if active.is_empty() { HashMap::new() } else { parents() };
    for tab in &mut s.tabs {
        for (leaf, root) in tab.roots.drain(..).enumerate() {
            let mut matches = active.iter().filter(|r| belongs(r.pid, root, &tree));
            let Some(r) = matches.next() else { continue };
            if matches.next().is_none() && crate::recovery::local_dir(&r.cwd) {
                tab.claude.push(Resume { leaf, id: r.session_id.clone(), cwd: r.cwd.clone() });
            }
        }
    }
}

impl Resume {
    pub fn running_ids() -> std::collections::HashSet<String> {
        records().into_iter().map(|r| r.session_id).collect()
    }
    pub fn command(&self) -> Option<String> {
        if !uuid(&self.id) || !crate::recovery::local_dir(&self.cwd) || !std::path::Path::new(&self.cwd).is_dir() {
            return None;
        }
        // Resolve only standard installations. Never search the restored project directory.
        let paths = [
            PathBuf::from(std::env::var_os("USERPROFILE")?).join(".local/bin/claude.exe"),
            PathBuf::from(std::env::var_os("APPDATA")?).join("npm/node_modules/@anthropic-ai/claude-code/bin/claude.exe"),
        ];
        let exe = paths.into_iter().find(|p| p.is_absolute() && p.is_file())?;
        Some(format!("\"{}\" --resume {}", exe.display(), self.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_session_id() {
        let id = "12345678-1234-5678-abcd-abcdef123456";
        assert!(uuid(id));
        for invalid in ["", "latest", "12345678-1234-5678-abcd-abcdef12345\"", &format!("{id} --other")] {
            assert!(!uuid(invalid));
        }
    }
    #[test]
    fn wrapper_processes_stay_in_their_pane() {
        let tree = HashMap::from([(4, 3), (3, 2), (2, 1), (5, 1), (6, 6)]);
        assert!(belongs(4, 2, &tree) && belongs(4, 4, &tree));
        assert!(!belongs(4, 5, &tree) && !belongs(6, 5, &tree) && !belongs(4, 0, &tree));
    }
}
