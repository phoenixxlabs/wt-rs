//! "Default terminal application": making Windows hand new console programs to wt-rs.
//!
//! Windows reads two values under `HKCU\Console\%%Startup`: `DelegationConsole` (which console
//! host starts) and `DelegationTerminal` (which terminal receives the session). The inbox
//! `conhost.exe` only delegates through Microsoft's `OpenConsole` helper, which ships inside the
//! Windows Terminal package, so that must be installed. If the handoff fails for any reason
//! Windows falls back to its normal console window; clearing the values restores the default.

use crate::handoff::CLSID_WTRS_HANDOFF_STR;
use std::sync::atomic::{AtomicU8, Ordering};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;

const OPENCONSOLE_CLSID: &str = "{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}";
const STARTUP_KEY: &str = r"Console\%%Startup";

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn read_str(key: &str, name: &str) -> Option<String> {
    unsafe {
        let mut h = HKEY::default();
        let k = w(key);
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), None, KEY_READ, &mut h) != ERROR_SUCCESS {
            return None;
        }
        let n = w(name);
        let mut ty = REG_VALUE_TYPE(0);
        let mut size = 0u32;
        let probe = RegQueryValueExW(h, PCWSTR(n.as_ptr()), None, Some(&mut ty), None, Some(&mut size));
        let mut out = None;
        if probe == ERROR_SUCCESS && ty == REG_SZ && size >= 2 {
            let mut buf = vec![0u16; (size as usize).div_ceil(2)];
            if RegQueryValueExW(h, PCWSTR(n.as_ptr()), None, None, Some(buf.as_mut_ptr() as *mut u8), Some(&mut size)) == ERROR_SUCCESS {
                while buf.last() == Some(&0) {
                    buf.pop();
                }
                out = Some(String::from_utf16_lossy(&buf));
            }
        }
        let _ = RegCloseKey(h);
        out
    }
}

fn write_str(key: &str, name: &str, value: &str) -> bool {
    unsafe {
        let mut h = HKEY::default();
        let k = w(key);
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(k.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut h,
            None,
        ) != ERROR_SUCCESS
        {
            return false;
        }
        let n = w(name);
        let v = w(value);
        let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
        let ok = RegSetValueExW(h, PCWSTR(n.as_ptr()), None, REG_SZ, Some(bytes)) == ERROR_SUCCESS;
        let _ = RegCloseKey(h);
        ok
    }
}

fn delete_value(key: &str, name: &str) {
    unsafe {
        let mut h = HKEY::default();
        let k = w(key);
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), None, KEY_WRITE, &mut h) == ERROR_SUCCESS {
            let n = w(name);
            let _ = RegDeleteValueW(h, PCWSTR(n.as_ptr()));
            let _ = RegCloseKey(h);
        }
    }
}

fn delete_tree(key: &str) {
    unsafe {
        let k = w(key);
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()));
    }
}

fn clsid_key() -> String {
    format!(r"Software\Classes\CLSID\{CLSID_WTRS_HANDOFF_STR}")
}

fn same_guid(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Microsoft's console helper lives in the Windows Terminal package.
pub fn helper_installed() -> bool {
    unsafe {
        let mut h = HKEY::default();
        let k = w(r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages");
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), None, KEY_READ, &mut h) != ERROR_SUCCESS {
            return false;
        }
        let mut found = false;
        let mut i = 0u32;
        loop {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(h, i, Some(windows::core::PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            if String::from_utf16_lossy(&name[..len as usize]).starts_with("Microsoft.WindowsTerminal_") {
                found = true;
                break;
            }
            i += 1;
        }
        let _ = RegCloseKey(h);
        found
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    WtRs,
    /// Something else (Windows Terminal, another terminal) is the default.
    Other,
    /// Windows decides (the values are absent).
    System,
}

pub fn state() -> State {
    match read_str(STARTUP_KEY, "DelegationTerminal") {
        Some(t) if same_guid(&t, CLSID_WTRS_HANDOFF_STR) => State::WtRs,
        Some(t) if !t.trim().is_empty() && !same_guid(&t, "{00000000-0000-0000-0000-000000000000}") => State::Other,
        _ => State::System,
    }
}

static CACHED: AtomicU8 = AtomicU8::new(255);

fn cache(s: State) {
    CACHED.store(s as u8, Ordering::Relaxed);
}

/// The last known state, cheap enough to ask every frame.
pub fn cached_state() -> State {
    match CACHED.load(Ordering::Relaxed) {
        0 => State::WtRs,
        1 => State::Other,
        2 => State::System,
        _ => {
            let s = state();
            cache(s);
            s
        }
    }
}

pub fn status_label() -> &'static str {
    match cached_state() {
        State::WtRs => "wt-rs",
        State::Other => "another terminal",
        State::System => "Let Windows decide",
    }
}

pub fn button_label() -> &'static str {
    if cached_state() == State::WtRs {
        "Restore"
    } else {
        "Make default"
    }
}

fn server_command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\" -Embedding", exe.display()))
}

/// Register the COM server (path of this executable) and point Windows at it.
pub fn enable() -> Result<(), String> {
    if !helper_installed() {
        return Err("needs the Windows Terminal app installed (its console helper does the handoff)".into());
    }
    let cmd = server_command().ok_or("cannot find this program's path")?;
    let ck = clsid_key();
    if !write_str(&format!(r"{ck}\LocalServer32"), "", &cmd) {
        return Err("could not write the COM registration".into());
    }
    let _ = write_str(&ck, "", "wt-rs terminal handoff");
    if state() != State::WtRs {
        // Remember what was there so Restore puts it back.
        if let Some(t) = read_str(STARTUP_KEY, "DelegationTerminal") {
            let _ = write_str(&ck, "PrevTerminal", &t);
        }
        if let Some(c) = read_str(STARTUP_KEY, "DelegationConsole") {
            let _ = write_str(&ck, "PrevConsole", &c);
        }
    }
    if !write_str(STARTUP_KEY, "DelegationConsole", OPENCONSOLE_CLSID)
        || !write_str(STARTUP_KEY, "DelegationTerminal", CLSID_WTRS_HANDOFF_STR)
    {
        return Err("could not write the console settings".into());
    }
    cache(State::WtRs);
    Ok(())
}

/// Give the default back to Windows (or to what it was before).
pub fn disable() {
    let ck = clsid_key();
    let prev_t = read_str(&ck, "PrevTerminal");
    let prev_c = read_str(&ck, "PrevConsole");
    if state() == State::WtRs {
        match (prev_c, prev_t) {
            (Some(c), Some(t)) if !same_guid(&t, CLSID_WTRS_HANDOFF_STR) => {
                let _ = write_str(STARTUP_KEY, "DelegationConsole", &c);
                let _ = write_str(STARTUP_KEY, "DelegationTerminal", &t);
            }
            _ => {
                delete_value(STARTUP_KEY, "DelegationConsole");
                delete_value(STARTUP_KEY, "DelegationTerminal");
            }
        }
    }
    delete_tree(&ck);
    cache(state());
}

pub fn toggle() -> String {
    if cached_state() == State::WtRs {
        disable();
        "wt-rs is no longer the default terminal".into()
    } else {
        match enable() {
            Ok(()) => "wt-rs is now the default terminal: new console programs open here".into(),
            Err(e) => format!("Could not set the default terminal: {e}"),
        }
    }
}

/// If we are the default and this executable moved, repair the COM registration.
pub fn heal() {
    if state() != State::WtRs {
        cache(state());
        return;
    }
    cache(State::WtRs);
    if let Some(cmd) = server_command() {
        let key = format!(r"{}\LocalServer32", clsid_key());
        if read_str(&key, "").as_deref() != Some(cmd.as_str()) {
            let _ = write_str(&key, "", &cmd);
        }
    }
}
