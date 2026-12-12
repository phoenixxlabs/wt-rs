//! Idle memory release. After a few quiet seconds the working set of wt-rs and of every process it
//! started (shells and whatever they run) is handed back to the OS. Nothing is lost: pages move to the
//! standby list and fault straight back in, on demand, the moment something touches them. It is what
//! Windows itself does to a minimised window; here it happens whenever the terminal is simply idle.

use std::cell::Cell;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::*;

/// How long without input or output before the cursor stops blinking and memory is released.
pub const IDLE_BLINK_MS: u64 = 6000;
pub const IDLE_TRIM_MS: u64 = 7000;

thread_local! {
    static LAST_ACTIVITY: Cell<u64> = const { Cell::new(0) };
    static TRIMMED: Cell<bool> = const { Cell::new(false) };
}

fn now() -> u64 {
    unsafe { GetTickCount64() }
}

/// Something happened (a key, the mouse, shell output): the idle clock restarts.
pub fn touch() {
    LAST_ACTIVITY.with(|a| a.set(now()));
    TRIMMED.with(|t| t.set(false));
}

pub fn idle_ms() -> u64 {
    let last = LAST_ACTIVITY.with(|a| a.get());
    if last == 0 {
        0
    } else {
        now().saturating_sub(last)
    }
}

/// Release idle memory once per idle period. Returns true when a trim ran.
pub fn maybe_trim() -> bool {
    if std::env::var_os("WT_RS_NO_TRIM").is_some() {
        return false;
    }
    if idle_ms() < IDLE_TRIM_MS || TRIMMED.with(|t| t.replace(true)) {
        return false;
    }
    trim_now();
    true
}

/// Empty the working set of this process and all of its descendants.
pub fn trim_now() {
    unsafe {
        let me = std::process::id();
        let mut pairs: Vec<(u32, u32)> = Vec::new(); // (pid, parent)
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    pairs.push((e.th32ProcessID, e.th32ParentProcessID));
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        let mut family = vec![me];
        let mut i = 0;
        while i < family.len() {
            let p = family[i];
            for &(pid, parent) in &pairs {
                if parent == p && !family.contains(&pid) {
                    family.push(pid);
                }
            }
            i += 1;
        }
        for pid in family {
            let h = if pid == me {
                Some(GetCurrentProcess())
            } else {
                OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()
            };
            if let Some(h) = h {
                let _ = EmptyWorkingSet(h);
                if pid != me {
                    let _ = CloseHandle(h);
                }
            }
        }
    }
}
