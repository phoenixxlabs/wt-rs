//! `minimizeToTray`: minimising hides the window and leaves a notification-area icon.

use std::{cell::RefCell, collections::HashSet};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_APP_TRAY: u32 = 0x8000 + 10;
const TRAY_ID: u32 = 1;
thread_local! {
    static SHOWN: RefCell<HashSet<isize>> = RefCell::new(HashSet::new());
}

pub fn is_shown(hwnd: HWND) -> bool {
    SHOWN.with(|icons| icons.borrow().contains(&(hwnd.0 as isize)))
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: TRAY_ID, ..Default::default() };
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_APP_TRAY;
    let icon = unsafe { SendMessageW(hwnd, WM_GETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(0))) };
    nid.hIcon = HICON(icon.0 as *mut std::ffi::c_void);
    if nid.hIcon.is_invalid() {
        // WM_GETICON does not report an icon that only the window class carries
        let class_icon = unsafe { GetClassLongPtrW(hwnd, GCLP_HICONSM) };
        nid.hIcon = HICON(class_icon as *mut std::ffi::c_void);
    }
    for (i, c) in "wt-rs".encode_utf16().enumerate() {
        nid.szTip[i] = c;
    }
    nid
}

pub fn add(hwnd: HWND) -> bool {
    let nid = data(hwnd);
    let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
    if ok {
        SHOWN.with(|icons| icons.borrow_mut().insert(hwnd.0 as isize));
    }
    ok
}

pub fn remove(hwnd: HWND) {
    if SHOWN.with(|icons| icons.borrow_mut().remove(&(hwnd.0 as isize))) {
        let nid = data(hwnd);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }
}

/// Hide the window into the tray. Falls back to a normal minimise if the icon cannot be added.
pub fn minimize(hwnd: HWND) {
    unsafe {
        if add(hwnd) {
            let _ = ShowWindow(hwnd, SW_HIDE);
        } else {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        }
    }
}

pub fn restore(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
    }
    remove(hwnd);
}

/// The icon's right-click menu. Returns true when the user chose Quit.
pub fn context_menu(hwnd: HWND) -> bool {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return false };
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Show wt-rs"));
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Quit"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, Some(0), hwnd, None);
        let _ = DestroyMenu(menu);
        match cmd.0 {
            1 => {
                restore(hwnd);
                false
            }
            2 => true,
            _ => false,
        }
    }
}

#[allow(dead_code)]
fn _unused(_: PCWSTR) {}
