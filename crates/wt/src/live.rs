//! Live UI handoff. The original process retains ownership of non-transferable
//! console handles. Updates use inherited pipes. Explicit cross-process drops
//! use local pipes checked against both participating windows.
use crate::{
    app::{Overlay, Tab},
    pane::{FindState, Notify, Pane, SelDrag, NEXT},
    update, wnd,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::HashMap,
    io::{self, BufReader, BufWriter, Read, Write},
    path::PathBuf,
    process::{ChildStdout, Command, Stdio},
    sync::{atomic::Ordering, mpsc, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
use wt_config::{EffectiveProfile, Settings};
use wt_conpty::Pty;
use wt_term::{Point, SelMode, Selection, Terminal};

const VERSION: &str = env!("CARGO_PKG_VERSION");
static IMAGE: OnceLock<PathBuf> = OnceLock::new();
pub fn watch() {
    if let (Ok(exe), Some(local)) = (std::env::current_exe(), std::env::var_os("LOCALAPPDATA")) {
        let installed = PathBuf::from(local).join(r"Programs\wt-rs\wt.exe");
        if installed == exe {
            let _ = IMAGE.set(installed);
        }
    }
}
pub fn installed() -> bool {
    IMAGE.get().is_some()
}

#[derive(Serialize, Deserialize)]
struct Window {
    position: (i32, i32, i32, i32),
    show: u32,
    foreground: bool,
    hidden: bool,
    fullscreen: bool,
    #[serde(default)]
    recovery_off: bool,
    #[serde(default)]
    reusable: bool,
    #[serde(default)]
    folded: std::collections::HashSet<String>,
    tabs: Vec<Tab>,
    active: usize,
    next: u32,
    panes: Vec<Meta>,
    find: bool,
}
#[derive(Serialize, Deserialize)]
struct Meta {
    id: u32,
    eff: EffectiveProfile,
    session: String,
    #[serde(default)]
    shell_pid: u32,
    #[serde(default)]
    launch_dir: Option<String>,
    exited: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_exit: Option<u32>,
    selection: Option<Selection>,
    #[serde(default)]
    auto_copied: bool,
    find: Option<(String, bool, Option<usize>)>,
    bell: bool,
    unread: bool,
}
#[derive(Serialize, Deserialize)]
enum Control {
    Ready(String),
    Input(u32, Vec<u8>),
    Break(u32),
    Size(u32, u16, u16),
    Close(u32),
    Pause,
    Resume,
}
#[derive(Serialize, Deserialize)]
enum Event {
    Go,
    Paused,
    #[serde(skip)]
    Fence(mpsc::Receiver<()>),
    Data(u32, bool, Vec<u8>),
    Exit(u32, u32),
}

mod reuse;
mod transfer;
pub(crate) use transfer::{accept_drop, finish_drops, offer_drop, peer_pid, pending, poll_drop};
type Destinations = HashMap<u32, (u32, std::sync::Weak<Mutex<Terminal>>, std::sync::Weak<Notify>)>;
fn metadata(p: &Pane) -> Meta {
    Meta {
        id: p.id,
        eff: p.eff.clone(),
        session: p.session_guid.clone(),
        shell_pid: p.shell_pid,
        launch_dir: p.launch_dir.clone(),
        exited: p.exited,
        pending_exit: None,
        selection: p.selection,
        auto_copied: p.auto_copied,
        find: p.find.as_ref().map(|f| (f.query.clone(), f.case_sensitive, f.current)),
        bell: p.bell,
        unread: p.unread_output,
    }
}
fn relay(id: u32, remote: bool, term: &mut Terminal, notify: &Notify, exited: Option<u32>, tx: &mpsc::SyncSender<Event>) {
    // A local console still needs its emulation state for terminal replies.
    // A remote pane only forwards bytes once its new owner has acknowledged.
    if remote {
        *term = Terminal::new(1, 1, 0, Default::default());
    } else {
        term.main.clear_scrollback();
        term.set_max_scrollback(0);
    }
    let out = tx.clone();
    term.relay = Some(Box::new(move |data, primary| {
        let _ = out.send(Event::Data(id, primary, data.to_vec()));
    }));
    notify.pending.store(true, Ordering::Release);
    let mut exit = notify.exit.lock().unwrap();
    let output = Output(tx.clone());
    if let Some(code) = exit.0.filter(|_| exited.is_none()) {
        output.exit(id, code);
    }
    exit.1 = Some(output);
}
fn serve_panes(reader: &mut impl io::BufRead, panes: &mut HashMap<u32, Pane>, events: Option<mpsc::SyncSender<Event>>) {
    let mut paused = None;
    while !panes.is_empty() {
        let Ok(msg) = receive(reader) else { break };
        match msg {
            Control::Ready(_) => break,
            Control::Pause => {
                let Some(events) = &events else { break };
                let (tx, rx) = mpsc::channel();
                if paused.is_some() || events.send(Event::Fence(rx)).is_err() {
                    break;
                }
                paused = Some(tx);
            }
            Control::Resume => {
                paused.take();
            }
            Control::Input(id, data) => {
                if let Some(p) = panes.get(&id) {
                    p.write(&data)
                }
            }
            Control::Break(id) => {
                if let Some(p) = panes.get(&id) {
                    p.send_break()
                }
            }
            Control::Size(id, r, c) => {
                if let Some(p) = panes.get_mut(&id) {
                    if matches!(p.connection, Connection::Remote(_)) {
                        p.connection.resize(r, c);
                    } else {
                        p.resize(r.into(), c.into());
                    }
                }
            }
            Control::Close(id) => {
                panes.remove(&id);
            }
        }
    }
}
fn remote_pane(m: Meta, term: Terminal, id: u32, h: HWND, tx: &mpsc::Sender<Control>, destinations: &mut Destinations) -> Pane {
    let (rows, cols) = (term.rows, term.cols);
    let term = Arc::new(Mutex::new(term));

    let notify = Notify::for_window(h.0 as isize);
    destinations.insert(m.id, (id, Arc::downgrade(&term), Arc::downgrade(&notify)));
    Pane {
        id,
        term,
        connection: Connection::Remote(Remote(m.id, tx.clone(), true)),
        eff: m.eff,
        exited: m.exited,
        selection: m.selection,
        auto_copied: m.auto_copied,
        sel_drag: SelDrag::None,
        word_anchor: None,
        sel_mode: SelMode::Cells,
        sel_origin: Point { row: 0, col: 0 },
        find: m.find.map(|(query, case_sensitive, current)| FindState {
            query,
            case_sensitive,
            current,
            matches: Vec::new(),
            computed_gen: u64::MAX,
        }),
        rect: Default::default(),
        hover: None,
        last_click: None,
        last_activity: Instant::now(),
        bell: m.bell,
        unread_output: m.unread,
        last_cwd: None,
        last_progress: (wt_term::ProgressState::None, 0),
        cols,
        rows,
        session_guid: m.session,
        shell_pid: m.shell_pid,
        launch_dir: m.launch_dir,
        notify,
    }
}
fn bridge(
    mut input: impl io::BufRead + Send + 'static,
    mut output: impl Write + Send + 'static,
    rx: mpsc::Receiver<Control>,
    destinations: Destinations,
    pause: Option<reuse::Acknowledgement>,
) {
    std::thread::spawn(move || {
        for msg in rx {
            if send(&mut output, &msg).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        while let Ok(event) = receive(&mut input) {
            match event {
                Event::Go | Event::Fence(_) => break,
                Event::Paused => {
                    if !pause.as_ref().is_some_and(reuse::acknowledge) {
                        break;
                    }
                }
                Event::Data(id, primary, data) => {
                    if let Some((local, term, notify)) = destinations.get(&id) {
                        if let Some(t) = term.upgrade() {
                            let mut t = t.lock().unwrap();
                            if t.relay.is_some() {
                                // Forward the existing allocation. The outgoing id
                                // may differ after a cross-process tab move.
                                drop(t);
                                if let Some(n) = notify.upgrade() {
                                    let output = n.exit.lock().unwrap().1.clone();
                                    if let Some(out) = output {
                                        let _ = out.0.send(Event::Data(*local, primary, data));
                                    }
                                }
                                continue;
                            }
                            if primary {
                                t.advance_primary(&data)
                            } else {
                                t.advance(&data)
                            }
                            t.responses.clear();
                        }
                        if let Some(n) = notify.upgrade() {
                            n.wake()
                        }
                    }
                }
                Event::Exit(id, code) => {
                    if let Some((local, _, notify)) = destinations.get(&id) {
                        if let Some(n) = notify.upgrade() {
                            n.exited(*local, code)
                        }
                    }
                }
            }
        }
    });
}
fn send(w: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *w, value)?;
    w.write_all(b"\n")?;
    w.flush()
}
// Snapshot frames can be much larger than the terminal itself. Parse the
// object from the buffered stream, keeping the existing wire cap and delimiter.
fn receive_terminal(r: &mut impl io::BufRead) -> io::Result<Terminal> {
    let mut frame = r.take(256 << 20);
    let term = Terminal::deserialize(&mut serde_json::Deserializer::from_reader(&mut frame))?;
    let mut end = [0u8; 1];
    frame.read_exact(&mut end)?;
    if end[0] != b'\n' {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(term)
}
fn receive<T: serde::de::DeserializeOwned>(r: &mut impl io::BufRead) -> io::Result<T> {
    let mut buf = Vec::new();
    io::BufRead::read_until(&mut r.take(256 << 20), b'\n', &mut buf)?;
    if buf.last() != Some(&b'\n') {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_slice(&buf)?)
}

#[derive(Clone)]
pub struct Output(mpsc::SyncSender<Event>);
impl Output {
    pub fn exit(&self, id: u32, code: u32) {
        let _ = self.0.send(Event::Exit(id, code));
    }
}

pub enum Connection {
    Local(Pty),
    Remote(Remote),
}
pub struct Remote(u32, mpsc::Sender<Control>, bool);
impl Drop for Remote {
    fn drop(&mut self) {
        if self.2 {
            let _ = self.1.send(Control::Close(self.0));
        }
    }
}
impl Connection {
    pub fn write(&self, data: &[u8]) {
        match self {
            Self::Local(p) => p.write(data),
            Self::Remote(r) => {
                let _ = r.1.send(Control::Input(r.0, data.to_vec()));
            }
        }
    }
    pub fn send_break(&self) {
        match self {
            Self::Local(p) => p.send_break(),
            Self::Remote(r) => {
                let _ = r.1.send(Control::Break(r.0));
            }
        }
    }
    pub fn resize(&self, rows: u16, cols: u16) {
        match self {
            Self::Local(p) => p.resize(rows, cols),
            Self::Remote(r) => {
                let _ = r.1.send(Control::Size(r.0, rows, cols));
            }
        }
    }
}

struct Broker {
    events: mpsc::SyncSender<Event>,
    reader: BufReader<ChildStdout>,
    panes: HashMap<u32, Pane>,
}
thread_local! {
    static BROKER:RefCell<Option<Broker>>=const{RefCell::new(None)};
    static DEFERRED:RefCell<Option<String>>=const{RefCell::new(None)};
    static ATTEMPT:RefCell<String>=const{RefCell::new(String::new())};
}

pub(crate) fn installed_version() -> Option<String> {
    std::fs::read_to_string(IMAGE.get()?.with_file_name("wt-live.version")).ok()
}

// Only retry an already announced version, after input or a transfer completes.
pub fn retry_deferred() {
    if let Some(version) = DEFERRED.take() {
        poll(version);
    }
}

pub fn poll(version: String) -> bool {
    let Some(path) = IMAGE.get() else { return false };
    if update::version(&version).ok() <= update::version(VERSION).ok() || ATTEMPT.with(|v| *v.borrow() == version) {
        return false;
    }
    let handles = wnd::windows();
    if handles.iter().any(|&h| {
        if transfer::pending(h) {
            return true;
        }
        wnd::with_app_of(h, |a| {
            a.quit
                || a.tabs.is_empty()
                || a.drag_tab.is_some()
                || a.rail_drag.is_some()
                || a.sizing_window
                || a.drag_divider.is_some()
                || a.settings_ui.edit.is_some()
                || a.settings_ui.capture.is_some()
                || !matches!(a.overlay, Overlay::None | Overlay::Find)
        })
        .unwrap_or(true)
    }) {
        DEFERRED.set(Some(version));
        return false;
    }
    DEFERRED.set(None);
    ATTEMPT.set(version.clone());
    if upgrade(path, &version, &handles).is_ok() {
        return true;
    }
    for h in handles {
        wnd::with_app_of(h, |a| a.toast("Update installed. This window kept its current version to protect your sessions."));
    }
    false
}

fn watch_child(mut child: std::process::Child) -> mpsc::Sender<()> {
    let (done, wait) = mpsc::channel();
    std::thread::spawn(move || {
        if wait.recv_timeout(Duration::from_secs(25)).is_err() {
            let _ = child.kill();
        }
        let _ = child.wait();
    });
    done
}

fn upgrade(path: &PathBuf, version: &str, handles: &[HWND]) -> io::Result<()> {
    let mut windows = Vec::new();
    let mut sources = Vec::new();
    for &h in handles {
        let mut placement = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe {
            GetWindowPlacement(h, &mut placement).map_err(io::Error::other)?;
        }
        let r = placement.rcNormalPosition;
        windows.push(
            wnd::with_app_of(h, |a| Window {
                position: (r.left, r.top, r.right - r.left, r.bottom - r.top),
                show: placement.showCmd,
                foreground: unsafe { GetForegroundWindow() == h },
                hidden: unsafe { !IsWindowVisible(h).as_bool() },
                fullscreen: a.fullscreen,
                recovery_off: a.recovery.off,
                reusable: true,
                folded: a.folded.clone(),
                tabs: a.tabs.clone(),
                active: a.active,
                next: a.next_tab,
                find: matches!(a.overlay, Overlay::Find),
                panes: a
                    .panes
                    .values()
                    .map(|p| {
                        sources.push((p.id, p.term.clone(), p.notify.clone(), p.exited, matches!(p.connection, Connection::Remote(_))));
                        metadata(p)
                    })
                    .collect(),
            })
            .ok_or(io::ErrorKind::Interrupted)?,
        );
    }
    if reuse::eligible(&windows) {
        reuse::replace(path, version, &mut windows, handles)?;
        crate::handoff::revoke();
        for &h in handles {
            wnd::with_app_of(h, |a| a.recovery.discard());
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
        return Ok(());
    }
    let mut child =
        Command::new(path).arg("--resume-live-v1").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut writer = BufWriter::new(child.stdin.take().unwrap());
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let done = watch_child(child);
    // Freeze each parser at a byte boundary until its successor is ready.
    let mut guards = Vec::new();
    send(&mut writer, &windows)?;
    for (_, term, _, _, _) in &sources {
        let guard = term.lock().unwrap();
        send(&mut writer, &*guard)?;
        guards.push(guard);
    }
    if !matches!(receive(&mut reader)?,Control::Ready(v) if v==version) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    done.send(()).map_err(io::Error::other)?;
    send(&mut writer, &Event::Go)?;
    let (tx, rx) = mpsc::sync_channel::<Event>(64);
    std::thread::spawn(move || {
        for event in rx {
            if let Event::Fence(release) = event {
                if send(&mut writer, &Event::Paused).is_err() {
                    break;
                }
                // Nothing may follow the acknowledgement until the new reader
                // owns the stream. In particular, BufReader cannot read ahead.
                let _ = release.recv();
                continue;
            }
            if send(&mut writer, &event).is_err() {
                break;
            }
        }
    });
    for ((id, _, notify, exited, remote), mut term) in sources.iter().zip(guards) {
        let id = *id;
        relay(id, *remote, &mut term, notify, *exited, &tx);
    }
    let mut panes = HashMap::new();
    crate::handoff::revoke();
    for &h in handles {
        wnd::with_app_of(h, |a| {
            a.watch.take();
            a.recovery.discard();
            panes.extend(a.panes.drain().map(|(id, mut pane)| {
                pane.find = None;
                (id, pane)
            }))
        });
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
    BROKER.set(Some(Broker { reader, panes, events: tx }));
    Ok(())
}

pub fn serve() {
    let Some(Broker { mut reader, mut panes, events }) = BROKER.take() else { return };
    serve_panes(&mut reader, &mut panes, Some(events));
}

// Report the protocol stage, never session contents or error strings
// which could include terminal data.
fn handoff_status(stage: &str) {
    if !installed() {
        return;
    }
    let path = Settings::config_dir().join("handoff.status");
    let _ = std::fs::write(path, format!("{VERSION} {stage}"));
}

// Optional local diagnostic for a single handoff. Never collect screen
// contents, titles, working directories, command lines or input.
fn scroll_report(ready: &[(HWND, u32, bool, bool, bool)]) {
    if !installed() {
        return;
    }
    let dir = Settings::config_dir();
    if std::fs::remove_file(dir.join("scroll-report.request")).is_err() {
        return;
    }
    let mut report = String::new();
    for (window, (h, ..)) in ready.iter().enumerate() {
        wnd::with_app_of(*h, |a| {
            for i in 0..a.tabs.len() {
                for id in a.tab_panes(i) {
                    if let Some(p) = a.panes.get(&id) {
                        let t = p.term.lock().unwrap();
                        report.push_str(&format!("window={window} tab={i} pane={id} active={} rows={} cols={} main={} limit={} base={} alt={} mouse={:?} alt_scroll={} offset={}\n", a.active==i,t.rows,t.cols,t.main.scrollback_len(),t.main.max_scrollback,t.main.base,t.in_alt,t.modes.mouse,t.modes.alt_scroll,t.display_offset));
                    }
                }
            }
        });
    }
    let _ = wt_config::atomic_write(&dir.join("scroll-report.status"), report.as_bytes());
}

pub fn resume(parent: Option<u32>) -> io::Result<i32> {
    watch();
    let inherited = parent.map(reuse::incoming).transpose()?;
    let reader: Box<dyn Read + Send> = match &inherited {
        Some(pipe) => Box::new(pipe.try_clone()?),
        None => Box::new(io::stdin()),
    };
    let mut input = BufReader::new(reader);
    handoff_status("receiving layout");
    let windows: Vec<Window> = receive(&mut input)?;
    let reusable = windows.first().is_some_and(|w| w.reusable);
    let (tx, rx) = mpsc::channel::<Control>();
    let mut destinations = HashMap::new();
    let mut ready = Vec::new();
    let mut pending_exits = Vec::new();
    for w in windows {
        let mut extra = wnd::Extra { place: Some(w.position), ..Default::default() };
        handoff_status("opening window");
        let h = wnd::open_inner(Default::default(), false, Settings::load(), &mut extra, true).ok_or(io::ErrorKind::Interrupted)?;
        let mut panes = HashMap::new();
        for m in w.panes {
            handoff_status("receiving pane");
            let term = receive_terminal(&mut input).inspect_err(|err| {
                if let Some(json) = err.get_ref().and_then(|e| e.downcast_ref::<serde_json::Error>()) {
                    handoff_status(&format!("pane {:?} at {}", json.classify(), json.column()));
                } else {
                    handoff_status(&format!("pane {:?}", err.kind()));
                }
            })?;
            let id = m.id;
            if let Some(code) = m.pending_exit.filter(|_| m.exited.is_none()) {
                pending_exits.push((h, id, code));
            }
            NEXT.fetch_max(id + 1, Ordering::Relaxed);
            panes.insert(id, remote_pane(m, term, id, h, &tx, &mut destinations));
        }
        wnd::with_app_of(h, |a| {
            a.recovery.off = w.recovery_off || crate::recovery::disabled();
            a.panes = panes;
            a.tabs = w.tabs;
            a.folded = w.folded;
            a.active = w.active;
            a.next_tab = w.next;
            if w.find {
                a.overlay = Overlay::Find
            }
            a.pack_groups();
            a.relayout();
            a.update_window_title();
        })
        .ok_or(io::ErrorKind::Interrupted)?;
        ready.push((h, w.show, w.foreground, w.hidden, w.fullscreen));
    }
    let writer: Box<dyn Write + Send> = match inherited {
        Some(pipe) => Box::new(pipe),
        None => Box::new(io::stdout()),
    };
    let mut output = BufWriter::new(writer);
    handoff_status("ready");
    send(&mut output, &Control::Ready(VERSION.into()))?;
    if !matches!(receive(&mut input)?, Event::Go) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let pause = reusable.then(|| reuse::register(tx, &destinations));
    if parent.is_some() {
        drop(input);
        drop(output);
        let mut output = BufWriter::new(io::stdout());
        send(&mut output, &Control::Resume)?;
        bridge(BufReader::new(io::stdin()), output, rx, destinations, pause);
    } else {
        bridge(input, output, rx, destinations, pause);
    }
    handoff_status("connected");
    wnd::create_hub();
    if let Some(&(h, ..)) = ready.first() {
        crate::handoff::set_target_window(h);
        crate::handoff::register();
    }
    scroll_report(&ready);
    // Deliver exits that raced the pause through the usual closeOnExit path
    // only once the replacement has committed to owning these windows.
    for (h, id, code) in pending_exits {
        wnd::with_app_of(h, |a| {
            if let Some(p) = a.panes.get(&id) {
                p.notify.exited(id, code);
            }
        });
    }
    for (h, show, foreground, hidden, fullscreen) in ready {
        unsafe {
            if hidden {
                crate::tray::minimize(h)
            } else {
                let _ = ShowWindow(
                    h,
                    if show == SW_SHOWMINIMIZED.0 as u32 {
                        SW_SHOWMINNOACTIVE
                    } else if show == SW_SHOWMAXIMIZED.0 as u32 {
                        SW_SHOWMAXIMIZED
                    } else {
                        SW_SHOWNOACTIVATE
                    },
                );
                if foreground {
                    let _ = SetForegroundWindow(h);
                }
            }
        }
        wnd::with_app_of(h, |a| {
            if fullscreen {
                a.run_action(wt_config::Action::ToggleFullscreen)
            }
            a.checkpoint(false);
            a.toast(&format!("Updated to wt-rs {VERSION}"));
        });
    }
    Ok(wnd::message_loop())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_keeps_history_and_partial_sequences() {
        let mut old = Terminal::new(3, 24, 100, Default::default());
        old.advance(b"one\r\ntwo\r\nthree\r\nfour\x1b[31");
        let mut wire = Vec::new();
        send(&mut wire, &old).unwrap();
        let mut new = receive_terminal(&mut wire.as_slice()).unwrap();
        assert_eq!(new.scrollback_len(), 1);
        for term in [&mut old, &mut new] {
            term.advance(b"m!\x1b[0m")
        }
        assert_eq!(serde_json::to_value(&old).unwrap(), serde_json::to_value(&new).unwrap());
    }

    #[test]
    fn streaming_snapshot_preserves_sharing_and_frame_boundaries() {
        let mut t = Terminal::new(20, 96, 1024, Default::default());
        t.advance(b"ready");
        let mut wire = vec![];
        send(&mut wire, &t).unwrap();
        for i in 0..1200 {
            t.advance(format!("\x1b[31mjob {i:05} running\x1b[0m \x1b]8;;https://example.org\x1b\\link\x1b]8;;\x1b\\\r\n").as_bytes());
        }
        send(&mut wire, &t).unwrap();
        send(&mut wire, &Event::Go).unwrap();
        let mut reader = BufReader::with_capacity(73, wire.as_slice());
        let blank = receive_terminal(&mut reader).unwrap();
        assert!(std::ptr::eq(blank.main.row(1), blank.main.row(19)));
        let restored = receive_terminal(&mut reader).unwrap();
        assert_eq!(serde_json::to_vec(&t).unwrap(), serde_json::to_vec(&restored).unwrap());
        assert!(matches!(receive(&mut reader), Ok(Event::Go)));
        assert!(receive_terminal(&mut &wire[..25]).is_err());
    }

    #[test]
    fn forward_only_host_releases_history_and_keeps_wire_ids() {
        let mut t = Terminal::new(4, 20, 200, Default::default());
        for _ in 0..300 {
            t.advance(b"prompt\r\n");
        }
        let term = Arc::new(Mutex::new(t));
        let notify = Notify::new();
        let mut dest = Destinations::new();
        dest.insert(7, (99, Arc::downgrade(&term), Arc::downgrade(&notify)));
        let (tx, rx) = mpsc::sync_channel(4);
        relay(99, true, &mut term.lock().unwrap(), &notify, None, &tx);
        let mut wire = Vec::new();
        send(&mut wire, &Event::Data(7, true, b"primary".to_vec())).unwrap();
        send(&mut wire, &Event::Exit(7, 17)).unwrap();
        bridge(io::Cursor::new(wire), io::sink(), mpsc::channel().1, dest, None);
        let timeout = Duration::from_secs(2);
        assert!(matches!(rx.recv_timeout(timeout),Ok(Event::Data(99,true,data)) if data==b"primary"));
        assert!(matches!(rx.recv_timeout(timeout), Ok(Event::Exit(99, 17))));
        let t = term.lock().unwrap();
        assert_eq!((t.rows, t.cols, t.scrollback_len()), (1, 1, 0));
    }

    #[test]
    fn truncated_handoff_is_rejected() {
        assert!(receive::<Control>(&mut b"{\"Ready\":\"1.2.3\"}".as_slice()).is_err());
    }
}
