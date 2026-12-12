//! Profile auto-detection: cmd, Windows PowerShell, PowerShell 7, WSL distros, Git Bash.

use crate::Profile;
use std::path::{Path, PathBuf};

/// Deterministic GUID-shaped id derived from a name (stable across runs).
pub fn guid_for(name: &str) -> String {
    // FNV-1a 128 via two 64-bit lanes.
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x84222325cbf29ce4;
    for b in name.bytes() {
        h1 = (h1 ^ b as u64).wrapping_mul(0x100000001b3);
        h2 = (h2 ^ (b as u64).rotate_left(3)).wrapping_mul(0x100000001b3);
    }
    format!(
        "{{{:08x}-{:04x}-{:04x}-{:04x}-{:012x}}}",
        (h1 >> 32) as u32,
        (h1 >> 16) as u16,
        (h1 as u16 & 0x0fff) | 0x5000,
        (h2 >> 48) as u16 & 0x3fff | 0x8000,
        h2 & 0xffff_ffff_ffff
    )
}

fn find_in_path(exe: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(exe)).find(|p| p.is_file())
}

fn profile(name: &str, cmd: String, scheme: Option<&str>) -> Profile {
    Profile { guid: guid_for(name), name: name.into(), commandline: cmd, color_scheme: scheme.map(String::from), ..Default::default() }
}

fn quote(p: &Path) -> String {
    format!("\"{}\"", p.display())
}

pub const AZURE_NAME: &str = "Azure Cloud Shell";
pub const AZURE_GUID: &str = "{b453ae62-4e3d-5e58-b989-0a998ec441b8}";
pub const AZURE_EXE: &str = "wt-azure.exe";

/// Never search the working directory or PATH for a profile installed by migration.
pub fn azure_helper() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.with_file_name(AZURE_EXE);
    path.is_file().then_some(path)
}

pub fn detect() -> Vec<Profile> {
    let mut out = Vec::new();
    let sysroot = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());

    // PowerShell 7+ first when present: it is what most people want.
    if let Some(p) = find_in_path("pwsh.exe") {
        out.push(profile("PowerShell", format!("{} -NoLogo", quote(&p)), None));
    } else {
        for base in ["C:\\Program Files\\PowerShell", "C:\\Program Files (x86)\\PowerShell"] {
            if let Ok(rd) = std::fs::read_dir(base) {
                let mut dirs: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.join("pwsh.exe").is_file()).collect();
                dirs.sort();
                if let Some(d) = dirs.last() {
                    out.push(profile("PowerShell", format!("{} -NoLogo", quote(&d.join("pwsh.exe"))), None));
                    break;
                }
            }
        }
    }

    let ps5 = PathBuf::from(&sysroot).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    if ps5.is_file() {
        out.push(profile("Windows PowerShell", format!("{} -NoLogo", quote(&ps5)), Some("Campbell Powershell")));
    }

    let cmd = PathBuf::from(&sysroot).join("System32\\cmd.exe");
    out.push(profile("Command Prompt", if cmd.is_file() { quote(&cmd) } else { "cmd.exe".into() }, None));

    // Git Bash.
    for gb in ["C:\\Program Files\\Git\\bin\\bash.exe", "C:\\Program Files (x86)\\Git\\bin\\bash.exe"] {
        if Path::new(gb).is_file() {
            let mut p = profile("Git Bash", format!("\"{gb}\" -i -l"), None);
            p.starting_directory = Some("%USERPROFILE%".into());
            out.push(p);
            break;
        }
    }

    // WSL distros.
    if let Some(wsl) = find_in_path("wsl.exe") {
        if let Some(distros) = wsl_distros(&wsl) {
            for d in distros {
                let mut p = profile(&d, format!("{} -d {}", quote(&wsl), d), None);
                p.starting_directory = Some("~".into());
                out.push(p);
            }
        }
    }

    // cmd-rs (the Rust command interpreter), when it is installed. It goes after everything else, so
    // that no existing profile changes its place in the list or its Ctrl+Shift+number.
    if let Some(p) = cmd_rs() {
        out.push(profile("cmd-rs", quote(&p), None));
    }
    if azure_helper().is_some() {
        out.push(Profile { guid: AZURE_GUID.into(), name: AZURE_NAME.into(), commandline: AZURE_EXE.into(), ..Default::default() });
    }
    out
}

/// Where cmd-rs is, if anywhere: its per-user install folder, or the PATH.
fn cmd_rs() -> Option<PathBuf> {
    let installed = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs\\cmd-rs\\cmd-rs.exe")).filter(|p| p.is_file());
    installed.or_else(|| find_in_path("cmd-rs.exe"))
}

fn wsl_distros(wsl: &Path) -> Option<Vec<String>> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(wsl);
    cmd.args(["-l", "-q"]).stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let o = cmd.output().ok()?;
    if !o.status.success() {
        return None;
    }
    // Output is UTF-16LE.
    let u16s: Vec<u16> = o.stdout.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let text = String::from_utf16_lossy(&u16s);
    let v: Vec<String> = text
        .lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}').to_string())
        .filter(|l| !l.is_empty() && !l.starts_with("docker-desktop"))
        .collect();
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only meaningful on a machine where cmd-rs is installed; elsewhere there is nothing to list.
    #[test]
    fn cmd_rs_is_listed_once_after_existing_shells() {
        let Some(path) = cmd_rs() else { return };
        let all = detect();
        let last = all.iter().rev().find(|p| p.guid != AZURE_GUID).expect("at least one profile");
        assert_eq!(last.name, "cmd-rs");
        assert_eq!(last.commandline, quote(&path));
        assert_eq!(all.iter().filter(|p| p.name == "cmd-rs").count(), 1);
        assert!(all.iter().any(|p| p.name == "Command Prompt"), "the real Command Prompt stays");
    }
}
