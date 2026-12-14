//! A pane: one terminal + one pseudoconsole + per-pane UI state.

use crate::layout::PaneId;
use crate::render::Rect;
use crate::util::theme_from_scheme;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use wt_config::{CursorStyle, EffectiveProfile};
use wt_conpty::{ConsoleHost, Pty, PtyWriter, SpawnOptions, TermHost};
use wt_term::*;

pub const WM_APP_WAKE: u32 = 0x8000 + 1;
pub const WM_APP_PANE_EXIT: u32 = 0x8000 + 2;
pub const WM_APP_RELAYOUT: u32 = 0x8000 + 3;

/// Pane ids are unique in the process, not in a window: a tab can move to another window.
pub(crate) static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
pub fn next_id() -> PaneId {
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Wake-up channel from a pane's reader threads to the window that shows it. Every pane has its
/// own, so that a pane can be pointed at another window when its tab moves there.
pub struct Notify {
    pub hwnd: AtomicIsize,
    pub pending: AtomicBool,
    pub(crate) exit: Mutex<(Option<u32>, Option<crate::live::Output>)>,
}

impl Notify {
    pub fn new() -> Arc<Notify> {
        Arc::new(Notify { hwnd: AtomicIsize::new(0), pending: AtomicBool::new(false), exit: Mutex::default() })
    }
    pub fn for_window(hwnd: isize) -> Arc<Notify> {
        Arc::new(Notify { hwnd: AtomicIsize::new(hwnd), pending: AtomicBool::new(false), exit: Mutex::default() })
    }
    fn hwnd(&self) -> HWND {
        HWND(self.hwnd.load(Ordering::Relaxed) as *mut std::ffi::c_void)
    }
    pub fn wake(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd()), WM_APP_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
    pub fn exited(&self, id: PaneId, code: u32) {
        let mut exit = self.exit.lock().unwrap();
        exit.0 = Some(code);
        if let Some(out) = &exit.1 {
            out.exit(id, code);
            return;
        }
        unsafe {
            let _ = PostMessageW(Some(self.hwnd()), WM_APP_PANE_EXIT, WPARAM(id as usize), LPARAM(code as isize));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelDrag {
    None,
    Selecting,
}

pub struct FindState {
    pub query: String,
    pub case_sensitive: bool,
    pub matches: Vec<Match>,
    pub current: Option<usize>,
    pub computed_gen: u64,
}

pub struct Pane {
    pub id: PaneId,
    pub term: Arc<Mutex<Terminal>>,
    pub connection: crate::live::Connection,
    pub eff: EffectiveProfile,
    pub exited: Option<u32>,
    pub selection: Option<Selection>,
    pub auto_copied: bool,
    pub sel_drag: SelDrag,
    /// Anchor word for double-click-drag selection.
    pub word_anchor: Option<(u64, usize, usize)>,
    pub sel_mode: SelMode,
    pub sel_origin: Point,
    pub find: Option<FindState>,
    pub rect: Rect,
    pub hover: Option<Match>,
    pub last_click: Option<(Instant, u8, Point)>,
    #[allow(dead_code)]
    pub last_activity: Instant,
    pub bell: bool,
    #[allow(dead_code)]
    pub unread_output: bool,
    pub last_cwd: Option<String>,
    pub last_progress: (wt_term::ProgressState, u8),
    pub cols: usize,
    pub rows: usize,
    #[allow(dead_code)]
    pub session_guid: String,
    pub shell_pid: u32,
    pub launch_dir: Option<String>,
    pub notify: Arc<Notify>,
}

pub fn cursor_from_config(c: CursorStyle) -> CursorShape {
    match c {
        CursorStyle::Bar => CursorShape::Bar,
        CursorStyle::Underscore | CursorStyle::DoubleUnderscore => CursorShape::Underline,
        CursorStyle::FilledBox | CursorStyle::VintageCursor => CursorShape::Block,
        CursorStyle::EmptyBox => CursorShape::EmptyBlock,
    }
}

pub(crate) fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(j) = after.find('%') {
            let name = &after[..j];
            match std::env::var(name) {
                Ok(v) if !name.is_empty() => out.push_str(&v),
                _ => {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                }
            }
            rest = &after[j + 1..];
        } else {
            out.push('%');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The in-process console server is the default; WT_RS_NATIVE_CONSOLE=0 selects the OS ConPTY.
fn native_console_enabled() -> bool {
    !matches!(std::env::var("WT_RS_NATIVE_CONSOLE").as_deref(), Ok("0"))
}

fn new_guid(seed: u32) -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let h = (t ^ ((seed as u128) << 64) ^ ((std::process::id() as u128) << 32)).wrapping_mul(0x9E3779B97F4A7C15F39CC0605CEDC835);
    format!(
        "{{{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}}}",
        (h >> 96) as u32,
        (h >> 80) as u16,
        (h >> 68) as u16 & 0xfff,
        ((h >> 52) as u16 & 0x3fff) | 0x8000,
        h as u64 & 0xffff_ffff_ffff
    )
}

impl Pane {
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        id: PaneId,
        eff: &EffectiveProfile,
        cwd: Option<String>,
        override_cmd: Option<&str>,
        rows: usize,
        cols: usize,
        notify: Arc<Notify>,
        previous: Option<&Pane>,
    ) -> Result<Pane, String> {
        let theme = theme_from_scheme(&eff.scheme);
        let mut term = Terminal::new(rows, cols, eff.history_size, theme);
        term.set_default_cursor(cursor_from_config(eff.cursor_shape), eff.cursor_blink);
        let term = Arc::new(Mutex::new(term));
        let writer_slot: Arc<Mutex<Option<PtyWriter>>> = Arc::new(Mutex::new(None));

        if let Some(old) = previous {
            term.lock().unwrap().inherit_history(&old.term.lock().unwrap());
        }
        let p = &eff.profile;
        let mut cmdline = if override_cmd.is_none() && p.commandline == wt_config::profiles::AZURE_EXE {
            let helper = wt_config::profiles::azure_helper().ok_or("Install wt-azure.exe next to wt.exe and reopen the terminal")?;
            format!("\"{}\"", helper.display())
        } else {
            expand_env(override_cmd.unwrap_or(&p.commandline))
        };
        let start_dir = cwd.clone().or_else(|| p.starting_directory.as_ref().map(|d| expand_env(d)));
        let is_wsl = cmdline.to_ascii_lowercase().contains("wsl.exe");
        let mut cwd_for_process: Option<String> = None;
        match start_dir.as_deref() {
            Some("~") | None if is_wsl => {
                if !cmdline.contains("--cd") {
                    cmdline.push_str(" --cd ~");
                }
            }
            Some(d) if is_wsl && d != "~" => {
                if !cmdline.contains("--cd") {
                    cmdline.push_str(&format!(" --cd \"{}\"", d));
                }
            }
            Some("~") | None => {
                cwd_for_process = std::env::var("USERPROFILE").ok();
            }
            Some(d) => {
                cwd_for_process = Some(d.replace('/', "\\"));
            }
        }
        if let Some(d) = &cwd_for_process {
            if !std::path::Path::new(d).is_dir() {
                cwd_for_process = std::env::var("USERPROFILE").ok();
            }
        }

        let session_guid = new_guid(id);
        let mut env: Vec<(String, String)> = vec![
            ("WT_SESSION".into(), session_guid.clone()),
            ("WT_PROFILE_ID".into(), p.guid.clone()),
            ("TERM_PROGRAM".into(), "wt-rs".into()),
            ("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into()),
            ("COLORTERM".into(), "truecolor".into()),
        ];
        for (k, v) in &p.environment {
            env.push((k.clone(), expand_env(v)));
        }

        let kept = notify.clone();
        let t2 = term.clone();
        let ws = writer_slot.clone();
        let n1 = notify.clone();
        let n2 = notify.clone();
        let native_host: Option<Arc<dyn ConsoleHost>> = if native_console_enabled() {
            let wake = notify.clone();
            Some(Arc::new(TermHost::for_server(term.clone(), move || wake.wake())))
        } else {
            None
        };
        let pty = Pty::spawn(
            SpawnOptions {
                command_line: &cmdline,
                cwd: cwd_for_process.as_deref(),
                env: &env,
                rows: rows as u16,
                cols: cols as u16,
                native_host,
            },
            move |bytes| {
                let resp = {
                    let mut t = t2.lock().unwrap();
                    t.advance(bytes);
                    t.take_responses()
                };
                if !resp.is_empty() {
                    if let Some(w) = ws.lock().unwrap().as_ref() {
                        w.write_response(&resp);
                    }
                }
                n1.wake();
            },
            move |code| n2.exited(id, code),
        )
        .map_err(|e| format!("{}: {}", cmdline, e))?;
        let writer = pty.writer();
        *writer_slot.lock().unwrap() = Some(writer.clone());

        Ok(Pane {
            id,
            term,
            shell_pid: pty.pid,
            connection: crate::live::Connection::Local(pty),
            eff: eff.clone(),
            exited: None,
            selection: None,
            auto_copied: false,
            sel_drag: SelDrag::None,
            word_anchor: None,
            sel_mode: SelMode::Cells,
            sel_origin: Point { row: 0, col: 0 },
            find: None,
            rect: Rect::default(),
            hover: None,
            last_click: None,
            last_activity: Instant::now(),
            bell: false,
            unread_output: false,
            last_cwd: None,
            last_progress: (wt_term::ProgressState::None, 0),
            cols,
            rows,
            session_guid,
            launch_dir: cwd_for_process.or_else(|| std::env::current_dir().ok()?.to_str().map(str::to_owned)),
            notify: kept,
        })
    }

    /// A pane served by a console Windows handed over (default-terminal mode).
    pub fn attach(
        id: PaneId,
        eff: &EffectiveProfile,
        rows: usize,
        cols: usize,
        notify: Arc<Notify>,
        h: crate::handoff::Handoff,
    ) -> Result<Pane, String> {
        let theme = theme_from_scheme(&eff.scheme);
        let mut term = Terminal::new(rows, cols, eff.history_size, theme);
        term.set_default_cursor(cursor_from_config(eff.cursor_shape), eff.cursor_blink);
        let term = Arc::new(Mutex::new(term));
        let writer_slot: Arc<Mutex<Option<PtyWriter>>> = Arc::new(Mutex::new(None));
        let kept = notify.clone();
        let (t2, ws, n1, n2) = (term.clone(), writer_slot.clone(), notify.clone(), notify.clone());
        let pty = Pty::attach(
            h.input,
            h.output,
            h.signal,
            h.client,
            h.keep,
            move |bytes| {
                crate::handoff::log(&format!("output {} bytes", bytes.len()));
                let resp = {
                    let mut t = t2.lock().unwrap();
                    t.advance(bytes);
                    t.take_responses()
                };
                if !resp.is_empty() {
                    if let Some(w) = ws.lock().unwrap().as_ref() {
                        w.write_response(&resp);
                    }
                }
                n1.wake();
            },
            move |code| {
                crate::handoff::log(&format!("session ended code {code}"));
                n2.exited(id, code)
            },
        )
        .map_err(|e| e.to_string())?;
        pty.resize(rows as u16, cols as u16);
        let writer = pty.writer();
        *writer_slot.lock().unwrap() = Some(writer.clone());
        Ok(Pane {
            id,
            term,
            shell_pid: pty.pid,
            connection: crate::live::Connection::Local(pty),
            eff: eff.clone(),
            exited: None,
            selection: None,
            auto_copied: false,
            sel_drag: SelDrag::None,
            word_anchor: None,
            sel_mode: SelMode::Cells,
            sel_origin: Point { row: 0, col: 0 },
            find: None,
            rect: Rect::default(),
            hover: None,
            last_click: None,
            last_activity: Instant::now(),
            bell: false,
            unread_output: false,
            last_cwd: None,
            last_progress: (wt_term::ProgressState::None, 0),
            cols,
            rows,
            session_guid: new_guid(id),
            launch_dir: None,
            notify: kept,
        })
    }

    pub fn write(&self, data: &[u8]) {
        if self.exited.is_none() {
            self.connection.write(data);
        }
    }

    pub fn send_break(&self) {
        if self.exited.is_none() {
            self.connection.send_break();
        }
    }

    pub fn resize(&mut self, rows: usize, cols: usize) {
        let (rows, cols) = (rows.max(1), cols.max(1));
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        self.term.lock().unwrap().resize(rows, cols);
        self.connection.resize(rows as u16, cols as u16);
    }

    pub fn recovery_dir(&self) -> Option<String> {
        let reported = self.term.lock().unwrap().cwd.clone();
        reported.or_else(|| self.launch_dir.clone()).filter(|p| crate::recovery::local_dir(p))
    }

    pub fn title(&self) -> String {
        let t = self.term.lock().unwrap();
        if let Some(name) = self.eff.profile.tab_title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return name.to_owned();
        }
        if !self.eff.profile.suppress_application_title && !t.title.is_empty() {
            return t.title.clone();
        }
        self.eff.profile.name.clone()
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.auto_copied = false;
        self.sel_drag = SelDrag::None;
        self.word_anchor = None;
    }

    pub fn selection_text(&self) -> Option<String> {
        let sel = self.selection.as_ref()?;
        let t = self.term.lock().unwrap();
        let s = t.selection_text(sel);
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }

    /// Recompute search matches if the buffer changed.
    pub fn refresh_find(&mut self) {
        let Some(f) = self.find.as_mut() else { return };
        let t = self.term.lock().unwrap();
        if f.computed_gen == t.generation {
            return;
        }
        let keep = f.current.and_then(|i| f.matches.get(i).copied());
        t.find_into(&f.query, f.case_sensitive, 20_000, &mut f.matches);
        f.computed_gen = t.generation;
        f.current = match keep {
            Some(k) => f.matches.iter().position(|m| *m == k).or(if f.matches.is_empty() { None } else { Some(f.matches.len() - 1) }),
            None => {
                if f.matches.is_empty() {
                    None
                } else {
                    Some(f.matches.len() - 1)
                }
            }
        };
    }
}
