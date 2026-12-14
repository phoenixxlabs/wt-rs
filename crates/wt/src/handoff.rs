//! Receiving consoles from Windows (the "default terminal application" feature).
//!
//! When wt-rs is the default terminal, Windows' console host (through Microsoft's `OpenConsole`
//! helper) calls our `ITerminalHandoff3` COM class with a ready-made pseudoconsole: two pipes of
//! VT text, a signal pipe and the client process. We queue it for the UI thread, which turns it
//! into a tab.

#![allow(non_snake_case, clippy::too_many_arguments)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;
use windows::core::{implement, interface, IUnknown, Interface, Ref, GUID, HRESULT};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Our class id (the registry's `DelegationTerminal` value points here).
pub const CLSID_WTRS_HANDOFF: GUID = GUID::from_u128(0x7c1e4b92_3a5d_4f08_b6e1_9d2a8c5f3e17);
pub const CLSID_WTRS_HANDOFF_STR: &str = "{7C1E4B92-3A5D-4F08-B6E1-9D2A8C5F3E17}";

pub const WM_APP_HANDOFF: u32 = 0x8000 + 9;

static LOG_PATH: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Test hook (`--handoff-dump`): trace the handoff to `<path>.log`.
pub fn set_log(path: &str) {
    let _ = LOG_PATH.set(format!("{path}.log"));
}

pub fn log(msg: &str) {
    if let Some(p) = LOG_PATH.get() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(
                f,
                "{:?} {msg}",
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() % 100000).unwrap_or(0)
            );
        }
    }
}

#[repr(C)]
pub struct TerminalStartupInfo {
    pub title: *const u16, // BSTR
    pub icon_path: *const u16,
    pub icon_index: i32,
    pub x: u32,
    pub y: u32,
    pub xsize: u32,
    pub ysize: u32,
    pub xchars: u32,
    pub ychars: u32,
    pub fill: u32,
    pub flags: u32,
    pub show: u16,
}

#[interface("6F23DA90-15C5-4203-9DB0-64E73F1B1B00")]
unsafe trait ITerminalHandoff3: IUnknown {
    unsafe fn EstablishPtyHandoff(
        &self,
        input: *mut HANDLE,
        output: *mut HANDLE,
        signal: HANDLE,
        reference: HANDLE,
        server: HANDLE,
        client: HANDLE,
        startup: *const TerminalStartupInfo,
    ) -> HRESULT;
}

/// One console waiting to become a tab. Handles are raw (owned by whoever holds this).
pub struct Handoff {
    pub input: isize,
    pub output: isize,
    pub signal: isize,
    pub client: isize,
    pub keep: Vec<isize>,
    #[allow(dead_code)]
    pub title: String,
}

static PENDING: Mutex<Vec<Handoff>> = Mutex::new(Vec::new());
static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static TARGET_THREAD: AtomicIsize = AtomicIsize::new(0);

pub fn take_pending() -> Vec<Handoff> {
    std::mem::take(&mut *PENDING.lock().unwrap())
}

pub fn set_target_window(hwnd: HWND) {
    TARGET_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
}

/// The window handoffs were announced to is going away: announce them to another one.
pub fn retarget_window(gone: HWND, next: HWND) {
    let _ = TARGET_HWND.compare_exchange(gone.0 as isize, next.0 as isize, Ordering::SeqCst, Ordering::SeqCst);
}

/// Where handoffs are announced while no window exists yet (embedding start-up).
pub fn set_target_thread(id: u32) {
    TARGET_THREAD.store(id as isize, Ordering::SeqCst);
}

fn dup(h: HANDLE) -> windows::core::Result<isize> {
    let mut out = HANDLE::default();
    unsafe { DuplicateHandle(GetCurrentProcess(), h, GetCurrentProcess(), &mut out, 0, false, DUPLICATE_SAME_ACCESS)? };
    Ok(out.0 as isize)
}

unsafe fn bstr_to_string(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    // A BSTR carries its byte length in the four bytes before the characters.
    let bytes = unsafe { *(p as *const u32).offset(-1) } as usize;
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, bytes / 2) })
}

#[implement(ITerminalHandoff3)]
struct HandoffServer;

impl ITerminalHandoff3_Impl for HandoffServer_Impl {
    unsafe fn EstablishPtyHandoff(
        &self,
        input: *mut HANDLE,
        output: *mut HANDLE,
        signal: HANDLE,
        reference: HANDLE,
        server: HANDLE,
        client: HANDLE,
        startup: *const TerminalStartupInfo,
    ) -> HRESULT {
        log("EstablishPtyHandoff called");
        let r: windows::core::Result<()> = (|| unsafe {
            if input.is_null() || output.is_null() {
                return Err(E_POINTER.into());
            }
            // conhost reads what we type from `in_r` and writes its output to `out_w`.
            let (mut in_r, mut in_w, mut out_r, mut out_w) = (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
            CreatePipe(&mut in_r, &mut in_w, None, 0)?;
            CreatePipe(&mut out_r, &mut out_w, None, 0)?;
            // The [in] handles are only valid during this call: keep our own copies.
            let signal2 = dup(signal)?;
            let client2 = dup(client)?;
            let reference2 = dup(reference)?;
            let server2 = dup(server)?;
            *input = in_r;
            *output = out_w;
            let title = if startup.is_null() { String::new() } else { bstr_to_string((*startup).title) };
            PENDING.lock().unwrap().push(Handoff {
                input: in_w.0 as isize,
                output: out_r.0 as isize,
                signal: signal2,
                client: client2,
                keep: vec![reference2, server2],
                title,
            });
            let hwnd = TARGET_HWND.load(Ordering::SeqCst);
            if hwnd != 0 {
                let _ = PostMessageW(
                    Some(HWND(hwnd as *mut c_void)),
                    WM_APP_HANDOFF,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            } else {
                let tid = TARGET_THREAD.load(Ordering::SeqCst) as u32;
                if tid != 0 {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                        tid,
                        WM_APP_HANDOFF,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
            }
            Ok(())
        })();
        log(&format!("EstablishPtyHandoff result {:?}", r.as_ref().err()));
        match r {
            Ok(()) => S_OK,
            Err(e) => e.code(),
        }
    }
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<'_, IUnknown>, iid: *const GUID, object: *mut *mut c_void) -> windows::core::Result<()> {
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let unk: IUnknown = HandoffServer.into();
        unsafe { unk.query(iid, object).ok() }
    }
    fn LockServer(&self, _lock: windows::core::BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Offer the handoff class to COM. Call on a thread that pumps messages (the UI thread).
pub fn register() -> bool {
    unsafe {
        let f: IClassFactory = Factory.into();
        if let Ok(cookie) = CoRegisterClassObject(&CLSID_WTRS_HANDOFF, &f, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE) {
            COOKIE.set(Some(cookie));
            true
        } else {
            false
        }
    }
}

thread_local! {static COOKIE:std::cell::Cell<Option<u32>>=const{std::cell::Cell::new(None)};}
pub fn revoke() {
    if let Some(cookie) = COOKIE.take() {
        unsafe {
            let _ = windows::Win32::System::Com::CoRevokeClassObject(cookie);
        }
    }
}
