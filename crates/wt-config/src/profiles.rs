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
    std::env::split_paths(&path).filter(|p| p.is_absolute()).map(|d| d.join(exe)).find(|p| p.is_file())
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

    // Prefer Git for Windows' own bash, never the legacy System32 WSL shim.
    let mut roots: Vec<PathBuf> =
        ["ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(|d| PathBuf::from(d).join("Git")).collect();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join(r"Programs\Git"));
    }
    if let Some(git) = find_in_path("git.exe") {
        if let Some(root) = git.parent().and_then(Path::parent) {
            roots.push(root.to_path_buf());
        }
    }
    if let Some(gb) = roots.into_iter().map(|r| r.join(r"bin\bash.exe")).find(|p| p.is_file()) {
        let mut p = profile("Git Bash", format!("{} --login -i", quote(&gb)), None);
        p.starting_directory = Some("%USERPROFILE%".into());
        out.push(p);
    }
    let wsl = PathBuf::from(&sysroot).join(r"System32\wsl.exe");
    if wsl.is_file() {
        for (d, id) in wsl_distros() {
            // Some WSL versions treat literal quotes in -d as part of the name.
            let selector = if d.chars().any(char::is_whitespace) || d.starts_with('-') {
                format!("--distribution-id {id}")
            } else {
                format!("-d {d}")
            };
            let mut p = profile(&d, format!("{} {selector}", quote(&wsl)), None);
            p.starting_directory = Some("~".into());
            out.push(p);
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
    for (name, exe) in [("Nushell", "nu.exe"), ("Elvish", "elvish.exe"), ("Xonsh", "xonsh.exe"), ("PowerShell Preview", "pwsh-preview.exe")]
    {
        if let Some(path) = find_in_path(exe) {
            out.push(profile(name, quote(&path), None));
        }
    }
    for (name, path) in [("MSYS2", r"C:\msys64\usr\bin\bash.exe"), ("Cygwin", r"C:\cygwin64\bin\bash.exe")] {
        if Path::new(path).is_file() {
            out.push(profile(name, format!("\"{path}\" --login -i"), None));
        }
    }
    out
}

/// Where cmd-rs is, if anywhere: its per-user install folder, or the PATH.
fn cmd_rs() -> Option<PathBuf> {
    let installed = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs\\cmd-rs\\cmd-rs.exe")).filter(|p| p.is_file());
    installed.or_else(|| find_in_path("cmd-rs.exe"))
}

// Read registered distributions directly. Running wsl.exe -l on the UI
// thread can block startup or settings reload while the service is busy.
#[cfg(windows)]
fn wsl_distros() -> Vec<(String, String)> {
    use windows::{
        core::{w, PCWSTR, PWSTR},
        Win32::{Foundation::ERROR_SUCCESS, System::Registry::*},
    };
    let mut result = Vec::new();
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, w!(r"Software\Microsoft\Windows\CurrentVersion\Lxss"), None, KEY_READ, &mut root)
            != ERROR_SUCCESS
        {
            return result;
        }
        for index in 0.. {
            let mut key = [0u16; 256];
            let mut n = 255;
            if RegEnumKeyExW(root, index, Some(PWSTR(key.as_mut_ptr())), &mut n, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            let mut value = [0u16; 256];
            let mut bytes = std::mem::size_of_val(&value) as u32;
            if RegGetValueW(
                root,
                PCWSTR(key.as_ptr()),
                w!("DistributionName"),
                RRF_RT_REG_SZ,
                None,
                Some(value.as_mut_ptr().cast()),
                Some(&mut bytes),
            ) == ERROR_SUCCESS
            {
                let name = String::from_utf16_lossy(&value[..(bytes as usize / 2).saturating_sub(1)]);
                if !name.is_empty() && !name.starts_with("docker-desktop") && !name.contains(['"', '%', '\\', '\0']) {
                    let id = String::from_utf16_lossy(&key[..n as usize]);
                    if id.len() == 38 && id.chars().all(|c| c.is_ascii_hexdigit() || matches!(c, '{' | '}' | '-')) {
                        result.push((name, id));
                    }
                }
            }
        }
        let _ = RegCloseKey(root);
    }
    result.sort();
    result.dedup();
    result
}

#[cfg(not(windows))]
fn wsl_distros() -> Vec<(String, String)> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only meaningful on a machine where cmd-rs is installed; elsewhere there is nothing to list.
    #[test]
    fn cmd_rs_is_listed_once_after_existing_shells() {
        let Some(path) = cmd_rs() else { return };
        let all = detect();
        let cmd = all.iter().position(|p| p.name == "cmd-rs").unwrap();
        assert!(cmd > all.iter().position(|p| p.name == "Command Prompt").unwrap());
        assert_eq!(all[cmd].commandline, quote(&path));
        assert_eq!(all.iter().filter(|p| p.name == "cmd-rs").count(), 1);
        assert!(all.iter().any(|p| p.name == "Command Prompt"), "the real Command Prompt stays");
    }
}
