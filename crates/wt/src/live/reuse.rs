//! A UI that owns no consoles can give its successor the same inherited
//! input/output streams. A temporary, PID-checked pipe carries only the snapshot.
//! The broker serialises a fence with its output and pauses before the next byte.
use super::*;
use std::{collections::HashSet, fs::File, os::windows::io::AsRawHandle};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE, PIPE_ACCESS_DUPLEX},
    System::Pipes::GetNamedPipeClientProcessId,
};

type Release = mpsc::Sender<()>;
pub(super) type Acknowledgement = mpsc::Sender<Release>;
struct Parent {
    input: mpsc::Sender<Control>,
    paused: mpsc::Receiver<Release>,
    panes: HashSet<u32>,
}
thread_local! {
    static PARENT: RefCell<Option<Parent>> = const {RefCell::new(None)};
}

pub(super) fn register(input: mpsc::Sender<Control>, destinations: &Destinations) -> Acknowledgement {
    let (tx, paused) = mpsc::channel();
    PARENT.set(Some(Parent { input, paused, panes: destinations.keys().copied().collect() }));
    tx
}

pub(super) fn acknowledge(ack: &Acknowledgement) -> bool {
    let (release, wait) = mpsc::channel();
    // A cancelled switch returns ownership to this reader. Dropping the
    // release sender on commit retires the old reader without another read.
    ack.send(release).is_err() || wait.recv().is_ok()
}

struct Pause {
    input: mpsc::Sender<Control>,
    release: Option<Release>,
}
impl Drop for Pause {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
            let _ = self.input.send(Control::Resume);
        }
    }
}

fn pause() -> io::Result<Pause> {
    PARENT
        .with(|slot| {
            let slot = slot.borrow();
            let parent = slot.as_ref().ok_or(io::ErrorKind::NotConnected)?;
            parent.input.send(Control::Pause).map_err(io::Error::other)?;
            match parent.paused.recv_timeout(Duration::from_secs(3)) {
                Ok(release) => Ok(Pause { input: parent.input.clone(), release: Some(release) }),
                Err(e) => {
                    let _ = parent.input.send(Control::Resume);
                    Err(io::Error::other(e))
                }
            }
        })
        .inspect_err(|_| PARENT.set(None))
}

fn name(pid: u32) -> String {
    format!(r"\\.\pipe\wt-rs-replace-{pid}")
}

pub(super) fn incoming(pid: u32) -> io::Result<File> {
    // A Windows GUI launch without inherited streams must never acknowledge.
    for raw in [io::stdin().as_raw_handle(), io::stdout().as_raw_handle()] {
        if unsafe { GetFileType(HANDLE(raw)) } != FILE_TYPE_PIPE {
            return Err(io::ErrorKind::NotConnected.into());
        }
    }
    transfer::open_peer(&name(pid), true, true, pid)
}

pub(super) fn eligible(windows: &[Window]) -> bool {
    !transfer::serving()
        && PARENT.with(|slot| {
            slot.borrow().as_ref().is_some_and(|parent| windows.iter().flat_map(|w| &w.panes).all(|p| parent.panes.contains(&p.id)))
        })
}

pub(super) fn replace(path: &PathBuf, version: &str, windows: &mut [Window], handles: &[HWND]) -> io::Result<()> {
    let pid = std::process::id();
    let pipe = transfer::server(&name(pid), PIPE_ACCESS_DUPLEX)?;
    let mut child = Command::new(path)
        .arg("--resume-existing-host")
        .arg(pid.to_string())
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    // Only during startup. Check the connecting process before sending any layout.
    loop {
        let mut peer = 0;
        if unsafe { GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut peer) }.is_ok() && peer != 0 {
            if peer != child.id() {
                let _ = child.kill();
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            break;
        }
        if child.try_wait()?.is_some() || start.elapsed() > Duration::from_secs(4) {
            let _ = child.kill();
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let done = watch_child(child);
    let mut writer = BufWriter::new(pipe.try_clone()?);
    let mut reader = BufReader::new(pipe);
    let mut paused = pause()?;
    // A shell can exit between collecting the layout and the fence. The old
    // HWND may not have dispatched its exit message yet.
    for (&h, w) in handles.iter().zip(windows.iter_mut()) {
        wnd::with_app_of(h, |app| {
            for m in &mut w.panes {
                if m.exited.is_none() {
                    m.pending_exit = app.panes[&m.id].notify.exit.lock().unwrap().0;
                }
            }
        })
        .ok_or(io::ErrorKind::Interrupted)?;
    }
    send(&mut writer, &windows)?;
    for (&h, w) in handles.iter().zip(windows) {
        wnd::with_app_of(h, |app| -> io::Result<()> {
            for m in &w.panes {
                let pane = &app.panes[&m.id];
                send(&mut writer, &*pane.term.lock().unwrap())?;
            }
            Ok(())
        })
        .ok_or(io::ErrorKind::Interrupted)??;
    }
    if !matches!(receive(&mut reader)?,Control::Ready(v) if v==version) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    done.send(()).map_err(io::Error::other)?;
    send(&mut writer, &Event::Go)?;
    paused.release.take();
    for &h in handles {
        wnd::with_app_of(h, |app| {
            for pane in app.panes.values_mut() {
                if let Connection::Remote(remote) = &mut pane.connection {
                    remote.2 = false;
                }
            }
        });
    }
    Ok(())
}
