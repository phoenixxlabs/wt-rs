//! Watch the settings directory so atomic replacements are reported too.
//! One outstanding read sleeps in Windows until a write or window shutdown.
use std::{
    fs::OpenOptions,
    io,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    sync::Arc,
};
use windows::Win32::{
    Foundation::{HANDLE, HWND, WAIT_OBJECT_0},
    Storage::FileSystem::*,
    System::{
        Threading::{CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE},
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
    },
};

fn event() -> io::Result<OwnedHandle> {
    unsafe { Ok(OwnedHandle::from_raw_handle(CreateEventW(None, true, false, None)?.0)) }
}

pub struct Watch(Arc<OwnedHandle>);
impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = SetEvent(HANDLE(self.0.as_raw_handle()));
        }
    }
}

impl Watch {
    pub fn claude(hwnd: HWND) -> io::Result<Self> {
        let dir = crate::claude::directory().filter(|p| p.is_dir()).ok_or(io::ErrorKind::NotFound)?;
        let guard = Self(Arc::new(event()?));
        let stop = guard.0.clone();
        let id = hwnd.0 as isize;
        std::thread::Builder::new().name("Claude session notifications".into()).spawn(move || {
            let _ = observe(&dir.join("*"), &stop, || crate::wnd::post_event(id, crate::wnd::SESSION_CHANGED));
        })?;
        Ok(guard)
    }

    pub fn start(hwnd: HWND) -> io::Result<Self> {
        let id = hwnd.0 as isize;
        let guard = Self(Arc::new(event()?));
        let stop = guard.0.clone();
        std::thread::Builder::new().name("settings notifications".into()).spawn(move || {
            let path = wt_config::Settings::settings_path();
            if observe(&path, &stop, || crate::wnd::post_event(id, crate::wnd::SETTINGS_CHANGED)).is_err() {
                crate::wnd::post_event(id, crate::wnd::WATCH_FAILED);
            }
        })?;
        Ok(guard)
    }
}

fn observe(path: &std::path::Path, stop: &OwnedHandle, mut notify: impl FnMut()) -> io::Result<()> {
    let dir = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OVERLAPPED.0)
        .open(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let ready = event()?;
    let file = HANDLE(dir.as_raw_handle());
    let handles = [HANDLE(stop.as_raw_handle()), HANDLE(ready.as_raw_handle())];
    let mut buf = [0u32; 2048];
    let mut first = true;
    loop {
        let mut ov = OVERLAPPED { hEvent: handles[1], ..Default::default() };
        let mut n = 0;
        unsafe {
            ResetEvent(handles[1])?;
            ReadDirectoryChangesW(
                file,
                buf.as_mut_ptr().cast(),
                std::mem::size_of_val(&buf) as u32,
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE,
                None,
                Some(&mut ov),
                None,
            )?;
            // Check once after arming to cover the gap since initial load.
            if first {
                notify();
                first = false;
            }
            let wait = WaitForMultipleObjects(&handles, false, INFINITE);
            if wait.0 != WAIT_OBJECT_0.0 + 1 {
                // The OS must release both stack buffers before this thread exits.
                let _ = CancelIoEx(file, Some(&ov));
                let _ = GetOverlappedResult(file, &ov, &mut n, true);
                return if wait == WAIT_OBJECT_0 { Ok(()) } else { Err(io::Error::last_os_error()) };
            }
            GetOverlappedResult(file, &ov, &mut n, true)?;
        }
        // A zero-length result means the kernel notification buffer overflowed.
        if path.ends_with("*") || n == 0 || settings_changed(&buf, n as usize) {
            notify();
        }
    }
}

fn settings_changed(buf: &[u32], mut bytes: usize) -> bool {
    let mut words = buf;
    while bytes >= 12 && words.len() >= 3 {
        let size = words[2] as usize;
        if size > bytes - 12 || size / 2 > (words.len() - 3) * 2 {
            return true;
        }
        if size == 26 {
            let name = unsafe { std::slice::from_raw_parts(words[3..].as_ptr().cast::<u16>(), 13) };
            if String::from_utf16_lossy(name).eq_ignore_ascii_case("settings.json") {
                return true;
            }
        }
        let next = words[0] as usize;
        if next == 0 {
            return false;
        }
        if next < 12 || next > bytes || !next.is_multiple_of(4) || next / 4 > words.len() {
            return true;
        }
        words = &words[next / 4..];
        bytes -= next;
    }
    true
}

#[test]
fn watch_only_settings_and_stop_while_idle() {
    use std::{fs, sync::mpsc, time::Duration};
    let dir = std::env::temp_dir().join(format!("wt-watch-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("settings.json");
    fs::write(&path, b"{}").unwrap();
    let guard = Watch(Arc::new(event().unwrap()));
    let stop = guard.0.clone();
    let target = path.clone();
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        observe(&target, &stop, || {
            let _ = tx.send(());
        })
    });
    let wait = || rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let quiet = || assert_eq!(rx.recv_timeout(Duration::from_millis(150)), Err(mpsc::RecvTimeoutError::Timeout));
    wait();
    let unrelated = dir.join("timing.csv");
    fs::write(&unrelated, b"sample").unwrap();
    quiet();
    fs::write(&path, b"{ }").unwrap();
    wait();
    while rx.recv_timeout(Duration::from_millis(100)).is_ok() {}
    wt_config::atomic_write(&path, b"{  }").unwrap();
    wait();
    drop(guard);
    worker.join().unwrap().unwrap();
    fs::remove_file(unrelated).unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
