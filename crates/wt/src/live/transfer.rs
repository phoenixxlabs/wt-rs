//! A drop between two independent instances. Only the sender can offer its
//! own tab. Window messages carry no terminal data or process handles.
use super::*;
use crate::{
    app::{Detached, TabKind},
    layout::Node,
    pane::next_id,
};
use std::{
    fs::{File, OpenOptions},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    thread,
};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::*,
        Security::*,
        Storage::FileSystem::*,
        System::{Pipes::*, Threading::*},
    },
};

fn handle(f: &File) -> HANDLE {
    HANDLE(f.as_raw_handle())
}
fn owner(h: HANDLE) -> OwnedHandle {
    unsafe { OwnedHandle::from_raw_handle(h.0) }
}
fn login(process: HANDLE) -> Option<(u32, i32, u32)> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let _token = owner(token);
        let mut info = TOKEN_STATISTICS::default();
        let mut elevation = TOKEN_ELEVATION::default();
        let mut n = 0;
        GetTokenInformation(token, TokenStatistics, Some(std::ptr::from_mut(&mut info).cast()), size_of_val(&info) as u32, &mut n).ok()?;
        GetTokenInformation(token, TokenElevation, Some(std::ptr::from_mut(&mut elevation).cast()), size_of_val(&elevation) as u32, &mut n)
            .ok()?;
        Some((info.AuthenticationId.LowPart, info.AuthenticationId.HighPart, elevation.TokenIsElevated))
    }
}
pub(crate) fn peer_pid(hwnd: HWND) -> Option<u32> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let _proc = owner(proc);
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len).ok()?;
        let path = PathBuf::from(String::from_utf16(&path[..len as usize]).ok()?);
        if path != std::env::current_exe().ok()? || login(proc)? != login(GetCurrentProcess())? {
            return None;
        }
        Some(pid)
    }
}
fn path(src: HWND, dst: HWND, side: &str) -> String {
    format!(r"\\.\pipe\wt-rs-drop-{VERSION}-{:x}-{:x}-{side}", src.0 as usize, dst.0 as usize)
}
pub(super) fn server(path: &str, mode: FILE_FLAGS_AND_ATTRIBUTES) -> io::Result<File> {
    let name = crate::util::wide(path);
    unsafe {
        let h = CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            mode | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS,
            1,
            65536,
            65536,
            0,
            None,
        );
        if h.is_invalid() {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from_raw_handle(h.0))
    }
}
fn client(path: &str, write: bool, pid: u32) -> io::Result<File> {
    open_peer(path, !write, write, pid)
}

pub(super) fn open_peer(path: &str, read: bool, write: bool, pid: u32) -> io::Result<File> {
    let f = OpenOptions::new().write(write).read(read).security_qos_flags(SECURITY_IDENTIFICATION.0).open(path)?;
    let mut server = 0;
    unsafe {
        GetNamedPipeServerProcessId(handle(&f), &mut server).map_err(io::Error::other)?;
    }
    if server != pid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(f)
}

struct Incoming {
    tab: Tab,
    panes: Vec<(Meta, Terminal)>,
    input: BufReader<File>,
    output: File,
}
struct Pending {
    at: usize,
    result: mpsc::Receiver<io::Result<Incoming>>,
}
thread_local! {
    static RECEIVING:RefCell<HashMap<isize,Pending>>=RefCell::new(HashMap::new());
    static SERVING:RefCell<Vec<thread::JoinHandle<()>>>=const{RefCell::new(Vec::new())};
}
pub(crate) fn pending(hwnd: HWND) -> bool {
    RECEIVING.with(|p| p.borrow().contains_key(&(hwnd.0 as isize)))
}

pub(crate) fn accept_drop(src: HWND, dst: HWND, at: usize) -> io::Result<()> {
    if pending(dst) {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let pid = peer_pid(src).ok_or(io::ErrorKind::PermissionDenied)?;
    let mut input = BufReader::new(client(&path(src, dst, "out"), false, pid)?);
    let output = client(&path(src, dst, "in"), true, pid)?;
    let key = dst.0 as isize;
    let (tx, result) = mpsc::channel();
    RECEIVING.with(|p| p.borrow_mut().insert(key, Pending { at, result }));
    thread::spawn(move || {
        let read = move || -> io::Result<Incoming> {
            let tab: Tab = receive(&mut input)?;
            let mut ids = vec![];
            tab.root.leaves(&mut ids);
            if tab.kind != TabKind::Terminal || !ids.contains(&tab.focus) || tab.zoomed.is_some_and(|id| !ids.contains(&id)) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut panes = Vec::new();
            for id in ids {
                let m: Meta = receive(&mut input)?;
                if m.id != id {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                panes.push((m, receive_terminal(&mut input)?));
            }
            Ok(Incoming { tab, panes, input, output })
        };
        if tx.send(read()).is_ok() {
            unsafe {
                let _ = PostMessageW(Some(HWND(key as *mut _)), wnd::DROP_READY, WPARAM(0), LPARAM(0));
            }
        }
    });
    Ok(())
}

fn remap(node: &mut Node, ids: &HashMap<u32, u32>) {
    match node {
        Node::Leaf(id) => *id = ids[id],
        Node::Split { a, b, .. } => {
            remap(a, ids);
            remap(b, ids);
        }
    }
}
pub(crate) fn poll_drop(hwnd: HWND) {
    let key = hwnd.0 as isize;
    // A nested message loop can run while App is borrowed. Leave the
    // snapshot queued until we have exclusive access to the destination.
    if !pending(hwnd) {
        return;
    }
    wnd::with_app_of(hwnd, |a| {
        let Some((at, result)) = RECEIVING.with(|q| {
            let mut q = q.borrow_mut();
            let result = match q.get(&key)?.result.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => Err(io::ErrorKind::BrokenPipe.into()),
            };
            Some((q.remove(&key)?.at, result))
        }) else {
            return;
        };
        let Ok(Incoming { mut tab, panes, input, mut output }) = result else { return };
        if a.quit || a.drag_tab.is_some() || !matches!(a.overlay, Overlay::None) {
            return;
        }
        // IDs are local to a UI process. Keep wire IDs for the original broker.
        let (tx, rx) = mpsc::channel();
        let mut dest = Destinations::new();
        let mut ids = HashMap::new();
        let panes = panes
            .into_iter()
            .map(|(m, term)| {
                let id = next_id();
                ids.insert(m.id, id);
                remote_pane(m, term, id, hwnd, &tx, &mut dest)
            })
            .collect();
        remap(&mut tab.root, &ids);
        tab.focus = ids[&tab.focus];
        tab.zoomed = tab.zoomed.map(|id| ids[&id]);
        let old_active = a.tabs.get(a.active).map(|t| t.id);
        let old_folded = a.folded.clone();
        a.adopt_tab(Detached { tab, panes }, at);
        // Ready acknowledges a real, selected tab, never just a decoded snapshot.
        // Input/resize events stay queued until the source commits.
        if send(&mut output, &Control::Ready(VERSION.into())).is_err() {
            a.take_tab(a.active);
            a.folded = old_folded;
            if let Some(i) = a.tabs.iter().position(|t| Some(t.id) == old_active) {
                a.switch_tab(i);
            }
            a.invalidate();
            return;
        }
        bridge(input, BufWriter::new(output), rx, dest, None);
        a.checkpoint(false);
        a.toast("Tab moved into this window");
    });
}

pub(crate) fn offer_drop(src: HWND, dst: HWND, point: LPARAM) -> io::Result<()> {
    let pid = peer_pid(dst).ok_or(io::ErrorKind::PermissionDenied)?;
    let output = server(&path(src, dst, "out"), PIPE_ACCESS_OUTBOUND)?;
    let input = server(&path(src, dst, "in"), PIPE_ACCESS_INBOUND)?;
    let mut ok = 0;
    unsafe {
        let _ = SendMessageTimeoutW(dst, wnd::DROP_OFFER, WPARAM(src.0 as usize), point, SMTO_ABORTIFHUNG | SMTO_BLOCK, 750, Some(&mut ok));
        if ok != 1 {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
        for file in [&input, &output] {
            let mut client = 0;
            GetNamedPipeClientProcessId(handle(file), &mut client).map_err(io::Error::other)?;
            if client != pid {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
    }
    wnd::with_app_of(src, |a| -> io::Result<()> {
        if a.tabs.len() != 1 || !a.can_detach(0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Borrow the frozen terminals while streaming. The old wire Vec held
        // every pane's entire JSON history simultaneously.
        let mut guards = Vec::new();
        for id in a.tab_panes(0) {
            let p = &a.panes[&id];
            guards.push((p, p.term.lock().unwrap()));
        }
        let frames: Vec<_> = guards.iter().map(|(p, t)| (metadata(p), &**t)).collect();
        let tab = &a.tabs[0];
        let cancel_in = input.try_clone()?;
        let cancel_out = output.try_clone()?;
        let (mut reader, mut output) = thread::scope(|scope| -> io::Result<_> {
            let (done, wait) = mpsc::sync_channel(0);
            scope.spawn(move || {
                let mut reader = BufReader::new(input);
                let mut writer = BufWriter::with_capacity(65536, output);
                let stream = || -> io::Result<()> {
                    send(&mut writer, tab)?;
                    for (meta, term) in frames {
                        send(&mut writer, &meta)?;
                        send(&mut writer, term)?;
                    }
                    Ok(())
                };
                if stream().is_ok() && matches!(receive(&mut reader),Ok(Control::Ready(v)) if v==VERSION) {
                    let _ = done.send((reader, writer));
                }
            });
            // Until acknowledgement the source still owns the original tab.
            wait.recv_timeout(Duration::from_secs(5)).map_err(|e| {
                unsafe {
                    let _ = DisconnectNamedPipe(handle(&cancel_in));
                    let _ = DisconnectNamedPipe(handle(&cancel_out));
                }
                io::Error::other(e)
            })
        })?;
        let (tx, rx) = mpsc::sync_channel(64);
        thread::spawn(move || {
            for event in rx {
                if send(&mut output, &event).is_err() {
                    break;
                }
            }
        });
        for (p, mut term) in guards {
            relay(p.id, matches!(p.connection, Connection::Remote(_)), &mut term, &p.notify, p.exited, &tx);
        }
        let mut panes = std::mem::take(&mut a.panes);
        for pane in panes.values_mut() {
            pane.find = None;
        }
        a.recovery.discard();
        let task = thread::spawn(move || serve_panes(&mut reader, &mut panes, None));
        SERVING.with(|s| {
            let mut tasks = s.borrow_mut();
            tasks.retain(|t| !t.is_finished());
            tasks.push(task);
        });
        Ok(())
    })
    .ok_or(io::ErrorKind::Interrupted)?
}

// The last UI may close before the terminal it has passed on.
pub(super) fn serving() -> bool {
    SERVING.with(|tasks| tasks.borrow().iter().any(|t| !t.is_finished()))
}
pub(crate) fn finish_drops() {
    for t in SERVING.take() {
        let _ = t.join();
    }
}
