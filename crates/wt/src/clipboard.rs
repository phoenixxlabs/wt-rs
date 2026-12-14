//! Win32 clipboard (CF_UNICODETEXT) helpers.

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;

// The hidden self-tests must never read or replace the user's clipboard.
thread_local! { static TEST_TEXT: std::cell::RefCell<Option<String>> = const {std::cell::RefCell::new(None)}; }

const CF: u32 = CF_UNICODETEXT.0 as u32;

pub fn get_text(hwnd: HWND) -> Option<String> {
    if crate::wnd::TEST_MODE.get() {
        return TEST_TEXT.with(|t| t.borrow().clone());
    }
    unsafe {
        // Another process may hold the clipboard briefly; retry a few times.
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(Some(hwnd)).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !opened {
            return None;
        }
        let result = (|| {
            let h = GetClipboardData(CF).ok()?;
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let max = GlobalSize(g) / 2;
            let mut len = 0;
            while len < max && *p.add(len) != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
            let _ = GlobalUnlock(g);
            Some(s)
        })();
        let _ = CloseClipboard();
        result
    }
}

pub fn set_text(hwnd: HWND, text: &str) -> bool {
    if crate::wnd::TEST_MODE.get() {
        TEST_TEXT.replace(Some(text.into()));
        return true;
    }
    unsafe {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * 2;
        let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, bytes) else { return false };
        let p = GlobalLock(g) as *mut u16;
        if p.is_null() {
            let _ = GlobalFree(Some(g));
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
        let _ = GlobalUnlock(g);

        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(Some(hwnd)).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !opened {
            let _ = GlobalFree(Some(g));
            return false;
        }
        let _ = EmptyClipboard();
        let ok = SetClipboardData(CF, Some(HANDLE(g.0))).is_ok();
        if !ok {
            let _ = GlobalFree(Some(g));
        }
        let _ = CloseClipboard();
        ok
    }
}
