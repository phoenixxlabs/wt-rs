//! Thin, safe wrapper over the Windows pseudoconsole (ConPTY) API.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Console::*;
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::*;

const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;

/// Pseudoconsole entry points. The OS conhost is the default (measured lighter per pane than
/// OpenConsole: ~9.6 MB vs ~12 MB). Set WT_RS_BUNDLED_CONPTY=1 to use Microsoft's redistributable
/// `conpty.dll` + `OpenConsole.exe` next to our executable (newer VT engine).
mod backend {
    use super::*;
    use std::sync::OnceLock;
    use windows::core::s;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    type CreateFn = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> windows::core::HRESULT;
    type ResizeFn = unsafe extern "system" fn(HPCON, COORD) -> windows::core::HRESULT;
    type CloseFn = unsafe extern "system" fn(HPCON);

    pub struct Api {
        pub create: CreateFn,
        pub resize: ResizeFn,
        pub close: CloseFn,
        pub bundled: bool,
    }

    static API: OnceLock<Api> = OnceLock::new();

    fn try_bundled() -> Option<Api> {
        std::env::var_os("WT_RS_BUNDLED_CONPTY")?;
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        let dll = dir.join("conpty.dll");
        if !dll.is_file() || !dir.join("OpenConsole.exe").is_file() {
            return None;
        }
        let w: Vec<u16> = dll.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let h = LoadLibraryW(PCWSTR(w.as_ptr())).ok()?;
            let c = GetProcAddress(h, s!("ConptyCreatePseudoConsole"))?;
            let r = GetProcAddress(h, s!("ConptyResizePseudoConsole"))?;
            let x = GetProcAddress(h, s!("ConptyClosePseudoConsole"))?;
            #[allow(clippy::missing_transmute_annotations)] // the three are FFI entry points with fixed, known signatures
            let api = Api { create: std::mem::transmute(c), resize: std::mem::transmute(r), close: std::mem::transmute(x), bundled: true };
            Some(api)
        }
    }

    unsafe extern "system" fn sys_create(size: COORD, i: HANDLE, o: HANDLE, flags: u32, out: *mut HPCON) -> windows::core::HRESULT {
        unsafe {
            match CreatePseudoConsole(size, i, o, flags) {
                Ok(h) => {
                    *out = h;
                    windows::core::HRESULT(0)
                }
                Err(e) => e.code(),
            }
        }
    }
    unsafe extern "system" fn sys_resize(h: HPCON, size: COORD) -> windows::core::HRESULT {
        unsafe { ResizePseudoConsole(h, size).into() }
    }
    unsafe extern "system" fn sys_close(h: HPCON) {
        unsafe { ClosePseudoConsole(h) }
    }

    pub fn api() -> &'static Api {
        API.get_or_init(|| try_bundled().unwrap_or(Api { create: sys_create, resize: sys_resize, close: sys_close, bundled: false }))
    }
}

/// True when the bundled Microsoft OpenConsole/conpty.dll pair is in use.
pub fn using_bundled_conpty() -> bool {
    backend::api().bundled
}

#[derive(Debug)]
pub struct PtyError(pub String);
impl std::fmt::Display for PtyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for PtyError {}

fn werr(what: &str, e: windows::core::Error) -> PtyError {
    PtyError(format!("{what}: {e}"))
}

/// A raw handle that we promise to use correctly across threads.
#[derive(Clone, Copy)]
struct SendHandle(isize);
unsafe impl Send for SendHandle {}
unsafe impl Sync for SendHandle {}
impl SendHandle {
    fn new(h: HANDLE) -> Self {
        SendHandle(h.0 as isize)
    }
    fn get(self) -> HANDLE {
        HANDLE(self.0 as *mut c_void)
    }
}

pub use wt_condrv::{ConsoleHost, TermHost};

struct Shared {
    native: Mutex<Option<wt_condrv::ConsoleServer>>,
    hpc: Mutex<Option<HPCON>>,
    input: SendHandle,
    process: SendHandle,
    /// Signal pipe of a handed-off console (resize messages); 0 otherwise.
    signal: SendHandle,
    closed: AtomicBool,
}
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    fn close_pseudoconsole(&self) {
        let mut g = self.hpc.lock().unwrap();
        if let Some(h) = g.take() {
            unsafe { (backend::api().close)(h) };
        }
    }
}

pub struct SpawnOptions<'a> {
    pub command_line: &'a str,
    pub cwd: Option<&'a str>,
    pub env: &'a [(String, String)],
    pub rows: u16,
    pub cols: u16,
    /// When set, the child is served by our own in-process console server (no conhost.exe) and
    /// all of its output goes to this host instead of `on_output`.
    pub native_host: Option<std::sync::Arc<dyn ConsoleHost>>,
}

pub struct Pty {
    shared: Arc<Shared>,
    pub pid: u32,
}

/// A cloneable handle that can write to the child's input from any thread.
#[derive(Clone)]
pub struct PtyWriter {
    shared: Arc<Shared>,
}

impl PtyWriter {
    pub fn write(&self, data: &[u8]) {
        write_all(&self.shared, data);
    }

    /// Ctrl+Break (CTRL_BREAK_EVENT for the clients).
    pub fn send_break(&self) {
        send_break_to(&self.shared);
    }

    /// Replies from the terminal emulator (DA/DSR...). Identical to `write` for the OS ConPTY.
    pub fn write_response(&self, data: &[u8]) {
        if let Some(n) = self.shared.native.lock().unwrap().as_ref() {
            n.write_response(data);
            return;
        }
        write_all(&self.shared, data);
    }
}

fn write_all(shared: &Shared, data: &[u8]) {
    if shared.closed.load(Ordering::SeqCst) {
        return;
    }
    if let Some(n) = shared.native.lock().unwrap().as_ref() {
        n.write_input(data);
        return;
    }
    let mut off = 0;
    while off < data.len() {
        let mut n = 0u32;
        let r = unsafe { WriteFile(shared.input.get(), Some(&data[off..]), Some(&mut n), None) };
        if r.is_err() || n == 0 {
            return;
        }
        off += n as usize;
    }
}

impl Pty {
    /// Spawn `command_line` attached to a new pseudoconsole.
    /// `on_output` is called from a reader thread; `on_exit` once, after output is drained.
    pub fn spawn(
        opts: SpawnOptions<'_>,
        on_output: impl FnMut(&[u8]) + Send + 'static,
        on_exit: impl FnOnce(u32) + Send + 'static,
    ) -> Result<Pty, PtyError> {
        if let Some(host) = opts.native_host.clone() {
            match spawn_native(&opts, host, on_exit) {
                Ok(p) => return Ok(p),
                Err((e, on_exit)) => {
                    // Fall back to the OS pseudoconsole if the driver route is unavailable.
                    let _ = e;
                    return Self::spawn_os(opts, on_output, on_exit);
                }
            }
        }
        Self::spawn_os(opts, on_output, on_exit)
    }

    fn spawn_os(
        opts: SpawnOptions<'_>,
        mut on_output: impl FnMut(&[u8]) + Send + 'static,
        on_exit: impl FnOnce(u32) + Send + 'static,
    ) -> Result<Pty, PtyError> {
        unsafe {
            // Pipes: we write to in_w -> ConPTY reads in_r; ConPTY writes out_w -> we read out_r.
            let (mut in_r, mut in_w, mut out_r, mut out_w) = (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
            CreatePipe(&mut in_r, &mut in_w, None, 0).map_err(|e| werr("CreatePipe(in)", e))?;
            CreatePipe(&mut out_r, &mut out_w, None, 0).map_err(|e| werr("CreatePipe(out)", e))?;

            let size = COORD { X: opts.cols.max(1) as i16, Y: opts.rows.max(1) as i16 };
            let mut hpc = HPCON::default();
            let hr = (backend::api().create)(size, in_r, out_w, 0, &mut hpc);
            if hr.is_err() {
                let _ = CloseHandle(in_r);
                let _ = CloseHandle(in_w);
                let _ = CloseHandle(out_r);
                let _ = CloseHandle(out_w);
                return Err(werr("CreatePseudoConsole", windows::core::Error::from(hr)));
            }
            // ConPTY has duplicated these; close our copies.
            let _ = CloseHandle(in_r);
            let _ = CloseHandle(out_w);

            // Attribute list with the pseudoconsole.
            let mut attr_size = 0usize;
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut attr_size);
            let mut attr_buf = vec![0u8; attr_size];
            let attr_list = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr() as *mut c_void);
            InitializeProcThreadAttributeList(Some(attr_list), 1, None, &mut attr_size)
                .map_err(|e| werr("InitializeProcThreadAttributeList", e))?;
            UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                Some(hpc.0 as *const c_void),
                std::mem::size_of::<HPCON>(),
                None,
                None,
            )
            .map_err(|e| werr("UpdateProcThreadAttribute", e))?;

            let mut si = STARTUPINFOEXW::default();
            si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            si.lpAttributeList = attr_list;
            // Stop the child from inheriting *our* stdio when we were launched with redirected
            // handles; it must talk to the pseudoconsole only.
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
            si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
            si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;

            let mut cmd: Vec<u16> = opts.command_line.encode_utf16().chain(std::iter::once(0)).collect();
            let cwd_w: Option<Vec<u16>> = opts.cwd.map(|c| c.encode_utf16().chain(std::iter::once(0)).collect());
            let env_block = build_env_block(opts.env);

            let mut pi = PROCESS_INFORMATION::default();
            let res = CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(cmd.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                Some(env_block.as_ptr() as *const c_void),
                cwd_w.as_ref().map(|c| PCWSTR(c.as_ptr())).unwrap_or(PCWSTR::null()),
                &si.StartupInfo,
                &mut pi,
            );
            DeleteProcThreadAttributeList(attr_list);
            if let Err(e) = res {
                (backend::api().close)(hpc);
                let _ = CloseHandle(in_w);
                let _ = CloseHandle(out_r);
                return Err(werr("CreateProcessW", e));
            }
            let _ = CloseHandle(pi.hThread);

            let shared = Arc::new(Shared {
                native: Mutex::new(None),
                hpc: Mutex::new(Some(hpc)),
                input: SendHandle::new(in_w),
                process: SendHandle::new(pi.hProcess),
                signal: SendHandle(0),
                closed: AtomicBool::new(false),
            });

            // Watcher: when the process exits, close the pseudoconsole so the reader sees EOF.
            {
                let shared = shared.clone();
                std::thread::Builder::new()
                    .name("conpty-wait".into())
                    .spawn(move || {
                        WaitForSingleObject(shared.process.get(), INFINITE);
                        // Give the pipe a moment to flush the child's last output before closing.
                        std::thread::sleep(std::time::Duration::from_millis(60));
                        shared.close_pseudoconsole();
                    })
                    .map_err(|e| PtyError(e.to_string()))?;
            }

            // Reader.
            {
                let shared = shared.clone();
                let out = SendHandle::new(out_r);
                std::thread::Builder::new()
                    .name("conpty-read".into())
                    .spawn(move || {
                        let mut buf = vec![0u8; 64 * 1024];
                        loop {
                            let mut n = 0u32;
                            let r = ReadFile(out.get(), Some(&mut buf), Some(&mut n), None);
                            if r.is_err() || n == 0 {
                                break;
                            }
                            on_output(&buf[..n as usize]);
                        }
                        let mut code = 0u32;
                        let _ = GetExitCodeProcess(shared.process.get(), &mut code);
                        shared.closed.store(true, Ordering::SeqCst);
                        shared.close_pseudoconsole();
                        let _ = CloseHandle(out.get());
                        on_exit(code);
                    })
                    .map_err(|e| PtyError(e.to_string()))?;
            }

            Ok(Pty { shared, pid: pi.dwProcessId })
        }
    }

    /// Serve a console that Windows handed over (the "default terminal" path): `input` is where
    /// we write what the user types, `output` is where the console host writes VT text, `signal`
    /// carries resizes, `client` is the program running in it. All handles are owned from here on;
    /// `keep` are extra handles (console reference, host process) that live as long as the session.
    pub fn attach(
        input: isize,
        output: isize,
        signal: isize,
        client: isize,
        keep: Vec<isize>,
        mut on_output: impl FnMut(&[u8]) + Send + 'static,
        on_exit: impl FnOnce(u32) + Send + 'static,
    ) -> Result<Pty, PtyError> {
        let pid = unsafe { GetProcessId(HANDLE(client as *mut c_void)) };
        let shared = Arc::new(Shared {
            native: Mutex::new(None),
            hpc: Mutex::new(None),
            input: SendHandle(input),
            process: SendHandle(client),
            signal: SendHandle(signal),
            closed: AtomicBool::new(false),
        });
        let s2 = shared.clone();
        let out = SendHandle(output);
        // A handed-off console host keeps the pipe open after its client exits, so end the read
        // ourselves: wait for the client, let the last output arrive, then abort the pending read.
        {
            let s3 = shared.clone();
            std::thread::Builder::new()
                .name("handoff-wait".into())
                .spawn(move || unsafe {
                    WaitForSingleObject(s3.process.get(), INFINITE);
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    let _ = windows::Win32::System::IO::CancelIoEx(out.get(), None);
                })
                .map_err(|e| PtyError(e.to_string()))?;
        }
        std::thread::Builder::new()
            .name("handoff-read".into())
            .spawn(move || unsafe {
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let mut n = 0u32;
                    let r = ReadFile(out.get(), Some(&mut buf), Some(&mut n), None);
                    if r.is_err() || n == 0 {
                        break;
                    }
                    on_output(&buf[..n as usize]);
                }
                // Whatever the host wrote just before the client exited.
                loop {
                    let mut avail = 0u32;
                    if windows::Win32::System::Pipes::PeekNamedPipe(out.get(), None, 0, None, Some(&mut avail), None).is_err() || avail == 0
                    {
                        break;
                    }
                    let mut n = 0u32;
                    if ReadFile(out.get(), Some(&mut buf), Some(&mut n), None).is_err() || n == 0 {
                        break;
                    }
                    on_output(&buf[..n as usize]);
                }
                let mut code = 0u32;
                let _ = GetExitCodeProcess(s2.process.get(), &mut code);
                s2.closed.store(true, Ordering::SeqCst);
                let _ = CloseHandle(out.get());
                let _ = CloseHandle(s2.input.get());
                let _ = CloseHandle(s2.signal.get());
                for k in keep {
                    let _ = CloseHandle(HANDLE(k as *mut c_void));
                }
                on_exit(code);
            })
            .map_err(|e| PtyError(e.to_string()))?;
        Ok(Pty { shared, pid })
    }

    pub fn write(&self, data: &[u8]) {
        write_all(&self.shared, data);
    }

    /// Ctrl+Break (CTRL_BREAK_EVENT for the clients).
    pub fn send_break(&self) {
        send_break_to(&self.shared);
    }

    pub fn writer(&self) -> PtyWriter {
        PtyWriter { shared: self.shared.clone() }
    }

    pub fn resize(&self, rows: u16, cols: u16) {
        if let Some(n) = self.shared.native.lock().unwrap().as_ref() {
            n.resize(cols, rows);
            return;
        }
        if self.shared.signal.0 != 0 {
            // A handed-off console: the host reads resize requests from its signal pipe
            // (u16 id = 8, then u16 columns, u16 rows).
            let mut pkt = [0u8; 6];
            pkt[0..2].copy_from_slice(&8u16.to_le_bytes());
            pkt[2..4].copy_from_slice(&cols.max(1).to_le_bytes());
            pkt[4..6].copy_from_slice(&rows.max(1).to_le_bytes());
            let mut n = 0u32;
            unsafe {
                let _ = WriteFile(self.shared.signal.get(), Some(&pkt), Some(&mut n), None);
            }
            return;
        }
        let g = self.shared.hpc.lock().unwrap();
        if let Some(h) = *g {
            let size = COORD { X: cols.max(1) as i16, Y: rows.max(1) as i16 };
            unsafe {
                let _ = (backend::api().resize)(h, size);
            }
        }
    }

    pub fn kill(&self) {
        unsafe {
            let _ = TerminateProcess(self.shared.process.get(), 1);
        }
    }

    pub fn is_alive(&self) -> bool {
        unsafe { WaitForSingleObject(self.shared.process.get(), 0) == WAIT_TIMEOUT }
    }
}

/// Ctrl+Break. Our own server raises the event directly; the OS pseudoconsole is told with the
/// win32-input-mode key event it understands (VK_CANCEL = 3, Ctrl held, key down then up).
fn send_break_to(shared: &Shared) {
    if let Some(n) = shared.native.lock().unwrap().as_ref() {
        n.send_break();
        return;
    }
    write_all(shared, b"\x1b[3;70;0;1;8;1_\x1b[3;70;0;0;8;1_");
}

/// Spawn on the in-process console server. On failure the caller's `on_exit` is handed back.
fn spawn_native<F: FnOnce(u32) + Send + 'static>(
    opts: &SpawnOptions<'_>,
    host: std::sync::Arc<dyn ConsoleHost>,
    on_exit: F,
) -> Result<Pty, (PtyError, F)> {
    let server = match wt_condrv::ConsoleServer::start(host) {
        Ok(s) => s,
        Err(e) => return Err((PtyError(e), on_exit)),
    };
    unsafe {
        let mut attr_size = 0usize;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut attr_size);
        let mut attr_buf = vec![0u8; attr_size];
        let attr_list = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr() as *mut c_void);
        if let Err(e) = InitializeProcThreadAttributeList(Some(attr_list), 1, None, &mut attr_size) {
            return Err((werr("InitializeProcThreadAttributeList", e), on_exit));
        }
        if let Err(e) = UpdateProcThreadAttribute(
            attr_list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            Some(server.pseudoconsole_attribute()),
            std::mem::size_of::<*const c_void>(),
            None,
            None,
        ) {
            return Err((werr("UpdateProcThreadAttribute", e), on_exit));
        }
        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.lpAttributeList = attr_list;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        let mut cmd: Vec<u16> = opts.command_line.encode_utf16().chain(std::iter::once(0)).collect();
        let cwd_w: Option<Vec<u16>> = opts.cwd.map(|c| c.encode_utf16().chain(std::iter::once(0)).collect());
        let env_block = build_env_block(opts.env);
        let mut pi = PROCESS_INFORMATION::default();
        let res = CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            Some(env_block.as_ptr() as *const c_void),
            cwd_w.as_ref().map(|c| PCWSTR(c.as_ptr())).unwrap_or(PCWSTR::null()),
            &si.StartupInfo,
            &mut pi,
        );
        DeleteProcThreadAttributeList(attr_list);
        if let Err(e) = res {
            return Err((werr("CreateProcessW", e), on_exit));
        }
        let _ = CloseHandle(pi.hThread);
        let shared = Arc::new(Shared {
            native: Mutex::new(Some(server)),
            hpc: Mutex::new(None),
            input: SendHandle(0),
            process: SendHandle::new(pi.hProcess),
            signal: SendHandle(0),
            closed: AtomicBool::new(false),
        });
        let s2 = shared.clone();
        let slot = Arc::new(Mutex::new(Some(on_exit)));
        let slot2 = slot.clone();
        let spawned = std::thread::Builder::new().name("condrv-wait".into()).spawn(move || {
            WaitForSingleObject(s2.process.get(), INFINITE);
            // Let the server finish rendering the child's last writes.
            std::thread::sleep(std::time::Duration::from_millis(80));
            let mut code = 0u32;
            let _ = GetExitCodeProcess(s2.process.get(), &mut code);
            s2.closed.store(true, Ordering::SeqCst);
            if let Some(f) = slot2.lock().unwrap().take() {
                f(code);
            }
        });
        if spawned.is_err() {
            let _ = TerminateProcess(pi.hProcess, 1);
            let f = slot.lock().unwrap().take().expect("on_exit present");
            return Err((PtyError("thread spawn failed".into()), f));
        }
        Ok(Pty { shared, pid: pi.dwProcessId })
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.kill();
        self.shared.closed.store(true, Ordering::SeqCst);
        if let Some(n) = self.shared.native.lock().unwrap().take() {
            drop(n);
        }
        // Reader thread will see EOF once the watcher closes the pseudoconsole.
        unsafe {
            let _ = CloseHandle(self.shared.input.get());
        }
    }
}

static RELOAD_ENV: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// The user's environment, read once and kept until Windows says it changed.
static ENV_CACHE: Mutex<Option<EnvVars>> = Mutex::new(None);
type EnvVars = Arc<Vec<(String, String)>>;

/// Whether new processes get a fresh copy of the user's environment (the default) or inherit ours.
pub fn set_reload_environment(on: bool) {
    RELOAD_ENV.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Forget the cached user environment. Call when Windows broadcasts that environment variables changed
/// (WM_SETTINGCHANGE "Environment"); the next new process reads it again, once.
pub fn invalidate_environment() {
    *ENV_CACHE.lock().unwrap() = None;
}

/// The user's environment: read from Windows the first time, then reused for every later process.
fn user_env() -> Option<EnvVars> {
    let mut cache = ENV_CACHE.lock().unwrap();
    if cache.is_none() {
        *cache = fresh_user_env().map(Arc::new);
    }
    cache.clone()
}

/// The environment a freshly logged-on process would get: system and user variables as they are now in
/// the registry (so PATH edits made since wt-rs started show up), plus the volatile per-logon ones.
/// Nothing from the process that launched wt-rs leaks through.
fn fresh_user_env() -> Option<Vec<(String, String)>> {
    use windows::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
    use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token).ok()?;
        let mut block: *mut c_void = std::ptr::null_mut();
        let made = CreateEnvironmentBlock(&mut block, Some(token), false);
        let _ = CloseHandle(token);
        made.ok()?;
        let mut vars = Vec::new();
        let mut p = block as *const u16;
        loop {
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            if n == 0 {
                break;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            // skip the hidden per-drive entries ("=C:=C:\...")
            if !s.starts_with('=') {
                if let Some((k, v)) = s.split_once('=') {
                    vars.push((k.to_string(), v.to_string()));
                }
            }
            p = p.add(n + 1);
        }
        let _ = DestroyEnvironmentBlock(block);
        (!vars.is_empty()).then_some(vars)
    }
}

/// Build a UTF-16 environment block: the user's environment (fresh, or wt-rs's own when reloading is
/// turned off or fails) overlaid with `extra`.
fn build_env_block(extra: &[(String, String)]) -> Vec<u16> {
    let cached = if RELOAD_ENV.load(std::sync::atomic::Ordering::Relaxed) { user_env() } else { None };
    let mut vars: Vec<(String, String)> = match cached {
        Some(v) => v.as_ref().clone(),
        None => std::env::vars().collect(),
    };
    for (k, v) in extra {
        if let Some(e) = vars.iter_mut().find(|(ek, _)| ek.eq_ignore_ascii_case(k)) {
            e.1 = v.clone();
        } else {
            vars.push((k.clone(), v.clone()));
        }
    }
    vars.sort_by_key(|a| a.0.to_uppercase());
    let mut block: Vec<u16> = Vec::new();
    for (k, v) in vars {
        block.extend(format!("{k}={v}").encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn fresh_environment_drops_launcher_variables() {
        // a variable only this process has must not reach children while reloading is on
        std::env::set_var("WT_RS_LAUNCHER_ONLY", "leak");
        let fresh = fresh_user_env().expect("CreateEnvironmentBlock");
        assert!(!fresh.iter().any(|(k, _)| k == "WT_RS_LAUNCHER_ONLY"));
        for k in ["PATH", "USERPROFILE", "SystemRoot", "APPDATA"] {
            assert!(fresh.iter().any(|(e, _)| e.eq_ignore_ascii_case(k)), "{k} missing from fresh env");
        }
        let block = String::from_utf16_lossy(&build_env_block(&[("COLORTERM".into(), "truecolor".into())]));
        assert!(block.contains("COLORTERM=truecolor"));
        assert!(!block.contains("WT_RS_LAUNCHER_ONLY"));
        set_reload_environment(false);
        let block = String::from_utf16_lossy(&build_env_block(&[]));
        set_reload_environment(true);
        assert!(block.contains("WT_RS_LAUNCHER_ONLY=leak"));
        // read once: the second build reuses the first read, until Windows reports a change
        let first = user_env().unwrap();
        assert!(Arc::ptr_eq(&first, &user_env().unwrap()));
        invalidate_environment();
        assert!(!Arc::ptr_eq(&first, &user_env().unwrap()));
    }

    #[test]
    fn echo_roundtrip_and_exit_code() {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let (etx, erx) = mpsc::channel::<u32>();
        let pty = Pty::spawn(
            SpawnOptions {
                command_line: "cmd.exe /c echo wt-rs-conpty-ok & exit 7",
                cwd: None,
                env: &[],
                rows: 24,
                cols: 80,
                native_host: None,
            },
            move |b| {
                let _ = tx.send(b.to_vec());
            },
            move |c| {
                let _ = etx.send(c);
            },
        )
        .expect("spawn");
        let code = erx.recv_timeout(Duration::from_secs(10)).expect("exit");
        let mut all = Vec::new();
        while let Ok(b) = rx.try_recv() {
            all.extend(b);
        }
        let s = String::from_utf8_lossy(&all);
        assert!(s.contains("wt-rs-conpty-ok"), "output was {s:?}");
        assert_eq!(code, 7);
        drop(pty);
    }

    #[test]
    fn interactive_input_and_resize() {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let (etx, erx) = mpsc::channel::<u32>();
        let pty = Pty::spawn(
            SpawnOptions {
                command_line: "cmd.exe",
                cwd: None,
                env: &[("WT_RS_TEST".into(), "hello42".into())],
                rows: 24,
                cols: 80,
                native_host: None,
            },
            move |b| {
                let _ = tx.send(b.to_vec());
            },
            move |c| {
                let _ = etx.send(c);
            },
        )
        .expect("spawn");
        pty.resize(30, 100);
        pty.write(b"echo %WT_RS_TEST%\r\n");
        let mut seen = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if let Ok(b) = rx.recv_timeout(Duration::from_millis(200)) {
                seen.push_str(&String::from_utf8_lossy(&b));
                if seen.matches("hello42").count() >= 1 {
                    break;
                }
            }
        }
        assert!(seen.matches("hello42").count() >= 1, "got {seen:?}");
        pty.write(b"exit\r\n");
        let _ = erx.recv_timeout(Duration::from_secs(10)).expect("exit");
    }
}
