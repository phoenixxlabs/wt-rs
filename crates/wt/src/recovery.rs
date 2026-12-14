//! Per-window recovery. A live marker is owned by the OS and disappears on
//! process termination. A checkpoint contains a layout, never a command line.
use crate::{
    app::{App, Cmd, NameTarget, Overlay},
    session::Session,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Error, ErrorKind, Read},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    time::SystemTime,
};
use windows::{
    core::{HSTRING, PCWSTR},
    Win32::{
        Foundation::{LocalFree, HLOCAL},
        Security::Cryptography::*,
        Storage::FileSystem::{GetDriveTypeW, MoveFileW, FILE_FLAG_DELETE_ON_CLOSE},
        System::Com::CoCreateGuid,
    },
};

const MAX: usize = 4 * 1024 * 1024;
const KEEP: usize = 12;
const HEADER: &[u8] = b"wt-rs/layout/1\n";

fn crypt(data: &[u8], encrypt: bool) -> io::Result<Vec<u8>> {
    if data.is_empty() || data.len() > MAX {
        return Err(ErrorKind::InvalidData.into());
    }
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if encrypt {
            CryptProtectData(&input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        }
        .map_err(Error::other)?;
        if output.pbData.is_null() {
            return Err(ErrorKind::InvalidData.into());
        }
        let bytes = if (1..=MAX).contains(&(output.cbData as usize)) {
            Ok(std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec())
        } else {
            Err(ErrorKind::InvalidData.into())
        };
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        bytes
    }
}
fn encode(s: &Session) -> io::Result<Vec<u8>> {
    if s.tabs.is_empty() {
        return Err(Error::other("No terminal tabs to save"));
    }
    let mut data = HEADER.to_vec();
    serde_json::to_writer(&mut data, s)?;
    crypt(&data, true)
}
fn load(path: &Path) -> io::Result<Session> {
    let mut data = Vec::new();
    File::open(path)?.take((MAX + 1) as u64).read_to_end(&mut data)?;
    let clear = crypt(&data, false)?;
    let s: Session = serde_json::from_slice(clear.strip_prefix(HEADER).ok_or(ErrorKind::InvalidData)?)?;
    if s.tabs.is_empty() {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(s)
}

/// OSC directory reports are untrusted. Never probe a network share during restore.
pub fn local_dir(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && matches!(b[2], b'/' | b'\\')
        && !path.chars().any(char::is_control)
        && unsafe { GetDriveTypeW(&HSTRING::from(format!("{}:\\", b[0] as char))) == 3 }
}
pub fn disabled() -> bool {
    std::env::var_os("WTRS_RECOVERY").is_some_and(|s| s == "0")
}
fn root() -> io::Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute()).ok_or(ErrorKind::NotFound)?;
    Ok(local.join("wt-rs").join("recovery"))
}
fn closed_tabs(id: &str) -> bool {
    // The dot is outside the alphabet allowed for user-named saves.
    id.strip_prefix("tab.").is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn valid(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        && id.strip_prefix("auto-").is_none_or(|s| s.len() == 16 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}
fn point(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("point-{id}.wrs"))
}
fn nonce() -> io::Result<String> {
    let id = unsafe { CoCreateGuid() }.map_err(Error::other)?;
    Ok(format!("{:016x}", u64::from_le_bytes(id.data4)))
}
struct Entry {
    id: String,
    path: PathBuf,
    modified: SystemTime,
}
impl Entry {
    fn automatic(&self) -> bool {
        self.id.starts_with("auto-")
    }
    fn recent(&self) -> bool {
        self.automatic() || closed_tabs(&self.id)
    }
    fn age(&self) -> String {
        let minutes = self.modified.elapsed().unwrap_or_default().as_secs() / 60;
        match minutes {
            0 => "just now".into(),
            1..60 => format!("{minutes}m ago"),
            60..1440 => format!("{}h ago", minutes / 60),
            _ => format!("{}d ago", minutes / 1440),
        }
    }
    fn label(&self) -> String {
        let age = self.age();
        let summary = match load(&self.path) {
            Ok(s) => {
                let title = s.tabs.get(s.active).and_then(|t| t.title.as_deref().or(t.group.as_deref()).or(t.cwd.as_deref())).unwrap_or("");
                let count = if s.tabs.len() == 1 { "1 tab".into() } else { format!("{} tabs", s.tabs.len()) };
                format!("{count}  {title}")
            }
            Err(_) => "Unreadable".into(),
        };
        format!("{}   {age}   {summary}", self.id)
    }
}
fn entries(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut list = Vec::new();
    let files = match fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(list),
        other => other?,
    };
    for item in files {
        let path = item?.path();
        let Some(id) =
            path.file_name().and_then(|s| s.to_str()).and_then(|s| s.strip_prefix("point-")).and_then(|s| s.strip_suffix(".wrs"))
        else {
            continue;
        };
        if !(valid(id) || closed_tabs(id)) || !matches!(File::open(path.with_extension("live")),Err(e) if e.kind()==ErrorKind::NotFound) {
            continue;
        }
        let Ok(meta) = path.symlink_metadata() else { continue };
        if meta.is_file() {
            list.push(Entry { id: id.into(), modified: meta.modified()?, path })
        }
    }
    list.sort_by_key(|e| std::cmp::Reverse(e.modified));
    Ok(list)
}
fn prune(dir: &Path) -> io::Result<()> {
    // Tab churn must not evict the last window used for startup recovery.
    let mut windows = 0;
    let mut tabs = 0;
    for entry in entries(dir)?.into_iter().filter(Entry::recent) {
        let count = if entry.automatic() { &mut windows } else { &mut tabs };
        *count += 1;
        if *count > KEEP {
            remove_entry(entry)?;
        }
    }
    Ok(())
}
fn remove_entry(entry: Entry) -> io::Result<()> {
    fs::remove_file(&entry.path)?;
    CLOSED.with(|q| q.borrow_mut().retain(|p| p != &entry.path));
    Ok(())
}
fn store_tabs(dir: &Path, s: &Session) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let dest = point(dir, &format!("tab.{}", nonce()?));
    wt_config::atomic_write(&dest, &encode(s)?)?;
    prune(dir)
}

pub(crate) fn save_named(dir: &Path, name: &str, s: &Session) -> io::Result<()> {
    let id = name.to_ascii_lowercase();
    if !valid(&id) || id.starts_with("auto-") {
        return Err(Error::other("Use 1-32 letters, digits, - or _. The auto- prefix is reserved."));
    }
    let bytes = encode(s)?;
    let dest = point(dir, &id);
    let temp = dir.join(format!("{}.new", nonce()?));
    wt_config::atomic_write(&temp, &bytes)?;
    // MoveFileW fails rather than replacing an existing name, even with two concurrent writers.
    if let Err(e) = unsafe { MoveFileW(&HSTRING::from(temp.as_path()), &HSTRING::from(dest.as_path())) } {
        let _ = fs::remove_file(&temp);
        if dest.exists() {
            return Err(Error::other("A session with that name already exists"));
        }
        return Err(Error::other(e));
    }
    Ok(())
}
thread_local! {
    // Only remember windows closed by this UI process. Unrelated launches
    // must not keep cloning the most recent disk checkpoint.
    static CLOSED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn take_closed() -> Option<Session> {
    if CLOSED.with(|q| q.borrow().is_empty()) {
        return None;
    }
    let dir = root().ok()?;
    let available = entries(&dir).ok()?;
    while let Some(path) = CLOSED.with(|q| q.borrow_mut().pop()) {
        if available.iter().any(|e| e.path == path) {
            if let Ok(session) = load(&path) {
                return Some(session);
            }
        }
    }
    None
}

fn lookup(dir: &Path, name: &str) -> io::Result<Session> {
    for e in entries(dir)? {
        if name.is_empty() {
            if e.automatic() {
                if let Ok(s) = load(&e.path) {
                    CLOSED.with(|q| q.borrow_mut().retain(|p| p != &e.path));
                    return Ok(s);
                }
            }
        } else if e.id.eq_ignore_ascii_case(name) {
            let session = load(&e.path)?;
            CLOSED.with(|q| q.borrow_mut().retain(|p| p != &e.path));
            return Ok(session);
        }
    }
    Err(Error::other("No matching closed window or saved session"))
}
pub fn latest() -> Option<Session> {
    lookup(&root().ok()?, "").ok()
}
pub fn list() -> io::Result<Vec<String>> {
    Ok(entries(&root()?)?.iter().map(Entry::label).collect())
}

struct Active {
    path: PathBuf,
    _marker: File,
    last: Option<Session>,
}
impl Active {
    fn start(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let path = point(dir, &format!("auto-{}", nonce()?));
        let marker = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
            .open(path.with_extension("live"))?;
        if path.exists() {
            return Err(ErrorKind::AlreadyExists.into());
        }
        Ok(Self { path, _marker: marker, last: None })
    }
    fn write(&mut self, s: Session, closing: bool) -> io::Result<()> {
        if s.tabs.is_empty() || (!closing && self.last.as_ref() == Some(&s)) {
            return Ok(());
        }
        wt_config::atomic_write(&self.path, &encode(&s)?)?;
        self.last = Some(s);
        Ok(())
    }
}

#[derive(Default)]
pub struct Recovery {
    files: Files,
    worker: Option<Worker>,
    pending: u8,
    pub off: bool,
    warned: bool,
    undo: Option<(u32, Vec<u32>)>,
}
#[derive(Default)]
struct Files {
    active: Option<Active>,
}
impl Files {
    fn discard(&mut self) {
        if let Some(active) = self.active.take() {
            let _ = fs::remove_file(&active.path);
        }
    }
    fn checkpoint(&mut self, s: Session, closing: bool) -> io::Result<Option<PathBuf>> {
        let dir = root()?;
        if self.active.is_none() {
            if s.tabs.is_empty() {
                return Ok(None);
            }
            self.active = Some(Active::start(&dir)?);
            let _ = prune(&dir);
        }
        // Retain ownership on failure. The window stays open for a retry.
        self.active.as_mut().unwrap().write(s, closing)?;
        if closing {
            let closed = self.active.take().map(|a| a.path);
            let _ = prune(&dir);
            return Ok(closed);
        }
        Ok(None)
    }
}

// Only one request may own the live marker at a time. Never queue
// snapshots behind slow storage. Merge change flags until completion.
pub(crate) const SAVE: u8 = 1;
pub(crate) const SETTINGS: u8 = 2;
pub(crate) const VERSION: u8 = 4;
struct Job {
    flags: u8,
    files: Files,
    snapshot: Option<Session>,
    settings_time: Option<SystemTime>,
}
type LoadedSettings = (wt_config::Settings, Vec<String>);
struct ResultSet {
    files: Files,
    failed: bool,
    version: Option<String>,
    settings_time: Option<SystemTime>,
    settings: Option<(SystemTime, LoadedSettings)>,
}
struct Worker {
    send: SyncSender<Job>,
    done: Receiver<ResultSet>,
    busy: bool,
}
impl Worker {
    fn start(hwnd: isize) -> io::Result<Self> {
        let (send, jobs) = mpsc::sync_channel::<Job>(1);
        let (results, done) = mpsc::sync_channel(1);
        std::thread::Builder::new().name("window maintenance".into()).spawn(move || {
            for mut job in jobs {
                let failed = if job.flags & SAVE == 0 {
                    false
                } else if let Some(mut snapshot) = job.snapshot {
                    filter_dirs(&mut snapshot);
                    crate::claude::capture(&mut snapshot);
                    job.files.checkpoint(snapshot, false).is_err()
                } else {
                    job.files.discard();
                    false
                };
                let version = if job.flags & VERSION != 0 { crate::live::installed_version() } else { None };
                let settings = if job.flags & SETTINGS == 0 {
                    None
                } else {
                    fs::metadata(wt_config::Settings::settings_path())
                        .and_then(|m| m.modified())
                        .ok()
                        .filter(|&time| Some(time) != job.settings_time)
                        .map(|time| (time, wt_config::Settings::load()))
                };
                if results.send(ResultSet { files: job.files, failed, version, settings_time: job.settings_time, settings }).is_err() {
                    break;
                }
                crate::wnd::post_event(hwnd, crate::wnd::WORK_DONE);
            }
        })?;
        Ok(Self { send, done, busy: false })
    }
}

// Check fixed drives off the UI thread, including every split leaf.
fn filter_dirs(s: &mut Session) {
    fn filter(path: &mut Option<String>) {
        if path.as_deref().is_some_and(|p| !local_dir(p)) {
            *path = None;
        }
    }
    fn visit(node: &mut crate::session::SessionNode) {
        use crate::session::SessionNode;
        match node {
            SessionNode::Leaf { cwd, .. } => filter(cwd),
            SessionNode::Split { a, b, .. } => {
                visit(a);
                visit(b);
            }
        }
    }
    for tab in &mut s.tabs {
        filter(&mut tab.cwd);
        if let Some(layout) = &mut tab.layout {
            visit(layout);
        }
    }
}

impl Recovery {
    // Final saves, explicit discards and transfers must not race an older write.
    fn drain(&mut self) {
        if let Some(worker) = self.worker.as_mut().filter(|w| w.busy) {
            if let Ok(result) = worker.done.recv() {
                self.files = result.files;
            }
            worker.busy = false;
        }
    }
    pub fn discard(&mut self) {
        self.drain();
        self.files.discard();
    }
}

#[derive(Debug, Clone)]
pub enum Action {
    Menu,
    Save,
    Restore(String),
    DeleteMenu,
    Recent(bool),
    Delete(String),
    Undo,
    Off,
}
impl App {
    pub(crate) fn maintenance(&mut self, flags: u8) -> Option<String> {
        self.recovery.pending |= flags;
        let mut version = None;
        if let Some(worker) = self.recovery.worker.as_mut().filter(|w| w.busy) {
            match worker.done.try_recv() {
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.recovery.worker = None;
                    self.warn_recovery();
                    return None;
                }
                Ok(result) => {
                    worker.busy = false;
                    self.recovery.files = result.files;
                    version = result.version;
                    if result.failed {
                        self.warn_recovery();
                    }
                    if result.settings_time == self.settings_mtime {
                        if let Some((mtime, loaded)) = result.settings {
                            self.settings_mtime = Some(mtime);
                            self.apply_settings(loaded, false);
                        }
                    }
                }
            }
        }
        let mut flags = std::mem::take(&mut self.recovery.pending);
        let snapshot = if flags & SAVE == 0 || self.recovery.off || !self.settings.session_recovery {
            None
        } else {
            let busy = std::cell::Cell::new(false);
            let snapshot = self.session_with_dirs(&|p| {
                let Ok(t) = p.term.try_lock() else {
                    busy.set(true);
                    return None;
                };
                t.cwd.clone().or_else(|| p.launch_dir.clone())
            });
            if busy.get() {
                self.schedule_save();
                flags &= !SAVE;
                None
            } else {
                Some(snapshot)
            }
        };
        if flags == 0 {
            return version;
        }
        if self.recovery.worker.is_none() {
            self.recovery.worker = Worker::start(self.hwnd.0 as isize).ok();
        }
        let Some(worker) = self.recovery.worker.as_mut() else {
            self.warn_recovery();
            return version;
        };
        let job = Job { flags, files: std::mem::take(&mut self.recovery.files), snapshot, settings_time: self.settings_mtime };
        match worker.send.try_send(job) {
            Ok(()) => worker.busy = true,
            Err(mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job)) => {
                self.recovery.files = job.files;
                self.recovery.worker = None;
                self.warn_recovery();
            }
        }
        version
    }

    pub(crate) fn resumes_on_launch(&self) -> bool {
        !self.recovery.off && self.settings.session_recovery && self.settings.restore_layout
    }

    pub fn checkpoint(&mut self, closing: bool) -> bool {
        self.recovery.drain();
        if self.recovery.off || !self.settings.session_recovery {
            self.recovery.discard();
            return true;
        }
        let session = self.session();
        match self.recovery.files.checkpoint(session, closing) {
            Ok(Some(path)) if self.resumes_on_launch() => CLOSED.with(|q| {
                let mut closed = q.borrow_mut();
                if closed.len() >= KEEP {
                    closed.remove(0);
                }
                closed.push(path);
            }),
            Ok(_) => {}
            Err(_) => {
                if !closing {
                    self.warn_recovery();
                }
                return false;
            }
        }
        true
    }
    fn warn_recovery(&mut self) {
        if !self.recovery.warned {
            self.recovery.warned = true;
            self.toast("Could not save window recovery data");
        }
    }
    pub fn save_session_name(&mut self, name: &str) {
        match root().and_then(|dir| save_named(&dir, name.trim(), &self.session())) {
            Ok(()) => self.toast("Session saved"),
            Err(e) => self.toast(&e.to_string()),
        }
    }
    pub fn recover(&mut self, id: &str) -> bool {
        let session = match root().and_then(|dir| lookup(&dir, id)) {
            Ok(s) => s,
            Err(e) => {
                self.toast(&e.to_string());
                return false;
            }
        };
        let before: std::collections::HashSet<_> = self.tabs.iter().map(|t| t.id).collect();
        let previous = self.tabs.get(self.active).map(|t| t.id);
        if !self.restore_session(&session) {
            self.toast("Unable to start any saved profiles");
            return false;
        }
        if let Some(id) = previous.filter(|_| self.tabs.len() > before.len()) {
            self.recovery.undo = Some((id, self.tabs.iter().map(|t| t.id).filter(|id| !before.contains(id)).collect()));
        }
        true
    }
    pub(crate) fn remember_closed(&mut self, snapshot: Option<Session>) {
        if let Some(s) = snapshot {
            if root().and_then(|dir| store_tabs(&dir, &s)).is_err() {
                self.toast("Could not add this layout to Recently Closed.");
            }
        }
    }

    pub(crate) fn session_library(&mut self, dir: &Path, deleting: bool) {
        self.show_library(dir, deleting, false);
    }
    pub(crate) fn show_library(&mut self, dir: &Path, deleting: bool, recent: bool) {
        let cmd = Cmd::Recovery;
        let automatic = !self.recovery.off && self.settings.session_recovery;
        let mut p =
            if recent { crate::sessions_ui::Panel::recent(deleting) } else { crate::sessions_ui::Panel::saved(deleting, automatic) };
        if recent {
            if deleting {
                p.action("\u{E72B}", "Back to Recently Closed", cmd(Action::Recent(false)));
            } else {
                p.action("\u{E74D}", "Remove an entry", cmd(Action::Recent(true)));
                p.action("\u{E81C}", "Saved sessions", cmd(Action::Menu));
            }
        } else if deleting {
            p.action("\u{E72B}", "Back to sessions", cmd(Action::Menu));
        } else {
            p.action("\u{E74B}", "Keep sessions running in tray", Cmd::KeepRunning);
            p.action("\u{E7A7}", "Resume last window", cmd(Action::Restore(String::new())));
            p.action("\u{E74E}", "Save current session", cmd(Action::Save));
            if self.recovery.undo.is_some() {
                p.action(
                    "\u{E7A7}",
                    "Undo last restore",
                    Cmd::ConfirmRecovery("Close the restored tabs and any work running in them?".into(), Action::Undo),
                );
            }
            p.action("\u{E81C}", "Recently Closed", cmd(Action::Recent(false)));
            p.action("\u{E74D}", "Delete a session", cmd(Action::DeleteMenu));
            if automatic {
                p.action("\u{E769}", "Turn off auto recovery", cmd(Action::Off));
            }
        }
        let all = match entries(dir) {
            Ok(all) => all,
            Err(e) => {
                self.toast(&e.to_string());
                return;
            }
        };
        let all: Vec<_> = all.into_iter().filter(|e| e.recent() == recent).collect();
        if all.is_empty() && !deleting && !recent {
            p.rows.swap(1, 2);
        }
        for entry in all {
            let auto = entry.automatic();
            let session = load(&entry.path).ok();
            let active = session.as_ref().and_then(|s| s.tabs.get(s.active));
            let title = active
                .and_then(|t| t.title.as_deref().or(t.group.as_deref()).or_else(|| Path::new(t.cwd.as_deref()?).file_name()?.to_str()))
                .filter(|t| !t.is_empty())
                .unwrap_or("Closed window");
            let name = if recent { title.to_owned() } else { entry.id.clone() };
            let count = match session.as_ref().map(|s| s.tabs.len()) {
                Some(1) => "1 tab".into(),
                Some(n) => format!("{n} tabs"),
                None => "Unreadable".into(),
            };
            let count = if session.as_ref().is_some_and(|s| s.tabs.iter().any(|t| !t.claude.is_empty())) {
                format!("{count} with Claude")
            } else {
                count
            };
            let detail = format!(
                "{count}  \u{2022}  {}  \u{2022}  {}",
                entry.age(),
                if auto {
                    "Window"
                } else if recent {
                    "Closed tabs"
                } else {
                    "Named"
                }
            );
            let action = if deleting {
                Cmd::ConfirmRecovery(format!("Permanently remove {name} ({detail})? This cannot be undone."), Action::Delete(entry.id))
            } else {
                cmd(Action::Restore(entry.id))
            };
            p.entry(if recent { "\u{E81C}" } else { "\u{E74E}" }, name, detail, if deleting { "Delete" } else { "Restore" }, action);
        }
        self.overlay = p.open();
    }
    pub fn recovery_action(&mut self, action: Action) {
        match action {
            Action::Recent(deleting) => match root() {
                Ok(dir) => self.show_library(&dir, deleting, true),
                Err(e) => self.toast(&e.to_string()),
            },
            Action::Menu | Action::DeleteMenu => match root() {
                Ok(dir) => self.session_library(&dir, matches!(action, Action::DeleteMenu)),
                Err(e) => self.toast(&e.to_string()),
            },
            Action::Save => self.overlay = Overlay::Rename { selected: false, text: String::new(), tab: 0, target: NameTarget::Session },
            Action::Restore(id) => {
                self.recover(&id);
            }
            Action::Delete(id) => {
                let result = root()
                    .and_then(|dir| entries(&dir))
                    .and_then(|all| all.into_iter().find(|e| e.id == id).ok_or_else(|| ErrorKind::NotFound.into()))
                    .and_then(remove_entry);
                if result.is_ok() && (closed_tabs(&id) || id.starts_with("auto-")) {
                    self.recovery_action(Action::Recent(false));
                }
                self.toast(if result.is_ok() { "Session permanently removed" } else { "Could not delete session" });
            }
            Action::Off => {
                self.recovery.off = true;
                self.recovery.discard();
                self.toast("Automatic recovery disabled for this window");
            }
            Action::Undo => {
                if let Some((previous, ids)) = self.recovery.undo.take() {
                    if self.tabs.iter().all(|t| ids.contains(&t.id)) {
                        self.toast("The original tabs have already closed");
                        return;
                    }
                    for i in (0..self.tabs.len()).rev() {
                        if ids.contains(&self.tabs[i].id) {
                            self.close_tab(i);
                        }
                    }
                    if let Some(i) = self.tabs.iter().position(|t| t.id == previous) {
                        self.switch_tab(i);
                    }
                }
            }
        }
        self.invalidate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionTab;
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("wt-rs-test-{}", nonce().unwrap()));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn sample() -> Session {
        Session {
            tabs: vec![SessionTab {
                title: Some("Sensitive project name".into()),
                group: Some("PhoenixxLabs".into()),
                ..Default::default()
            }],
            active: 0,
        }
    }
    #[test]
    fn filter_untrusted_dirs_in_tab_and_split() {
        use crate::session::SessionNode::*;
        let mut session = sample();
        session.tabs[0].cwd = Some(r"\\host\share".into());
        session.tabs[0].layout = Some(Split {
            axis: "v".into(),
            ratio: 0.5,
            a: Box::new(Leaf { profile: String::new(), cwd: Some("relative".into()) }),
            b: Box::new(Leaf { profile: String::new(), cwd: Some(r"C:\Windows".into()) }),
        });
        filter_dirs(&mut session);
        assert!(session.tabs[0].cwd.is_none());
        let Some(Split { a, b, .. }) = session.tabs[0].layout.as_ref() else { panic!() };
        assert!(matches!(**a, Leaf { cwd: None, .. }));
        assert!(matches!(&**b,Leaf{cwd:Some(d),..} if d==r"C:\Windows"));
    }

    #[test]
    fn discard_drains_the_previous_write_and_removes_its_marker() {
        let dir = Scratch::new();
        let mut active = Active::start(&dir.0).unwrap();
        active.write(sample(), false).unwrap();
        let path = active.path.clone();
        let (send, _jobs) = mpsc::sync_channel(1);
        let (results, done) = mpsc::sync_channel(1);
        let mut recovery = Recovery { worker: Some(Worker { send, done, busy: true }), ..Default::default() };
        results
            .send(ResultSet { files: Files { active: Some(active) }, failed: false, version: None, settings_time: None, settings: None })
            .unwrap();
        recovery.discard();
        assert!(!path.exists() && !path.with_extension("live").exists());
    }

    #[test]
    fn encrypted_named_saves_are_case_insensitive_and_never_overwritten() {
        let dir = Scratch::new();
        let s = sample();
        for name in ["", "../other", "a.b", "AUTO-0000000000000000", "save a", "123456789012345678901234567890123"] {
            assert!(save_named(&dir.0, name, &s).is_err());
        }
        save_named(&dir.0, "Project_1", &s).unwrap();
        let bytes = fs::read(point(&dir.0, "project_1")).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("Sensitive project name"));
        assert!(save_named(&dir.0, "project_1", &s).is_err());
        assert_eq!(lookup(&dir.0, "PROJECT_1").unwrap(), s);
        assert!(lookup(&dir.0, "").is_err());
        assert_eq!(fs::read(point(&dir.0, "project_1")).unwrap(), bytes);
    }
    #[test]
    fn only_closed_windows_can_be_resumed_and_corruption_is_skipped() {
        let dir = Scratch::new();
        let mut active = Active::start(&dir.0).unwrap();
        active.write(sample(), false).unwrap();
        let bytes = fs::read(&active.path).unwrap();
        active.write(sample(), false).unwrap();
        assert_eq!(bytes, fs::read(&active.path).unwrap());
        assert!(entries(&dir.0).unwrap().is_empty());
        drop(active);
        fs::write(point(&dir.0, "auto-0000000000000000"), b"broken").unwrap();
        assert_eq!(lookup(&dir.0, "").unwrap(), sample());
        assert!(lookup(&dir.0, "auto-0000000000000000").is_err());
    }
    #[test]
    fn tab_history_is_encrypted_bounded_and_excluded_from_startup() {
        let dir = Scratch::new();
        let s = sample();
        save_named(&dir.0, "keep", &s).unwrap();
        assert!(save_named(&dir.0, "tab.0123456789abcdef", &s).is_err());
        for _ in 0..KEEP + 3 {
            store_tabs(&dir.0, &s).unwrap();
        }
        assert!(lookup(&dir.0, "").is_err());
        let mut history: Vec<_> = entries(&dir.0).unwrap().into_iter().filter(Entry::recent).collect();
        assert_eq!(history.len(), KEEP);
        let entry = history.pop().unwrap();
        let id = entry.id.clone();
        assert_eq!(lookup(&dir.0, &id).unwrap(), s);
        assert!(!String::from_utf8_lossy(&fs::read(&entry.path).unwrap()).contains("Sensitive project name"));
        remove_entry(entry).unwrap();
        assert!(lookup(&dir.0, &id).is_err());
        assert_eq!(lookup(&dir.0, "keep").unwrap(), s);
        assert_eq!(entries(&dir.0).unwrap().len(), KEEP);
    }

    #[test]
    fn removing_a_window_also_forgets_the_relaunch_queue() {
        let dir = Scratch::new();
        let mut active = Active::start(&dir.0).unwrap();
        active.write(sample(), true).unwrap();
        let path = active.path.clone();
        drop(active);
        CLOSED.with(|q| q.borrow_mut().push(path.clone()));
        let entry = entries(&dir.0).unwrap().pop().unwrap();
        remove_entry(entry).unwrap();
        assert!(!path.exists());
        assert!(lookup(&dir.0, "").is_err());
        CLOSED.with(|q| assert!(!q.borrow().contains(&path)));
    }

    #[test]
    fn automatic_limit_excludes_open_and_named_points() {
        let dir = Scratch::new();
        save_named(&dir.0, "keep", &sample()).unwrap();
        let mut active = Active::start(&dir.0).unwrap();
        active.write(sample(), false).unwrap();
        for i in 0..KEEP + 3 {
            fs::write(point(&dir.0, &format!("auto-{i:016x}")), b"unused").unwrap();
        }
        prune(&dir.0).unwrap();
        assert_eq!(entries(&dir.0).unwrap().len(), KEEP + 1);
        assert!(active.path.is_file());
        assert_eq!(lookup(&dir.0, "keep").unwrap(), sample());
    }
    #[test]
    fn reject_network_and_relative_locations() {
        for path in [r"\\server\private", r"\\?\C:\Windows", r"..\folder", "/tmp", "file://evil", "D:relative", "C:/bad\n"] {
            assert!(!local_dir(path));
        }
    }
}
