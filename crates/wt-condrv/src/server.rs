//! The console server: packet loop, API handlers, pending reads, cooked line editing.

use crate::alias::Aliases;
use crate::cooked::{CookedRead, Ctx as CookedCtx, Screen};
use crate::history::History;
use crate::host::ConsoleHost;
use crate::input::*;
use crate::raw::*;
use crate::router::{Router, PRIMARY};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent};

const STATUS_SUCCESS: i32 = 0;
const STATUS_ILLEGAL_FUNCTION: i32 = 0xC00000AFu32 as i32;
const STATUS_BUFFER_TOO_SMALL: i32 = 0xC0000023u32 as i32;
const STATUS_ALERTED: i32 = 0x101;
const STATUS_INVALID_HANDLE: i32 = 0xC0000008u32 as i32;

pub const ENABLE_PROCESSED_INPUT: u32 = 0x1;
pub const ENABLE_LINE_INPUT: u32 = 0x2;
pub const ENABLE_ECHO_INPUT: u32 = 0x4;
pub const ENABLE_WINDOW_INPUT: u32 = 0x8;
pub const ENABLE_MOUSE_INPUT: u32 = 0x10;
pub const ENABLE_VT_INPUT: u32 = 0x200;
pub const ENABLE_PROCESSED_OUTPUT: u32 = 0x1;
pub const ENABLE_VT_OUTPUT: u32 = 0x4;
pub const DISABLE_NEWLINE_AUTO_RETURN: u32 = 0x8;

struct Req {
    id: LUID,
    function: u32,
    process: usize,
    object: usize,
    input_size: u32,
    output_size: u32,
    api: u32,
    desc_size: u32,
    body: Vec<u8>,
}

impl Req {
    fn parse(p: &Packet) -> Req {
        let d = p.descriptor();
        let mut r = Req {
            id: d.identifier,
            function: d.function,
            process: d.process,
            object: d.object,
            input_size: d.input_size,
            output_size: d.output_size,
            api: 0,
            desc_size: 0,
            body: Vec::new(),
        };
        let base = std::mem::size_of::<CD_IO_DESCRIPTOR>();
        if d.function == CONSOLE_IO_USER_DEFINED {
            r.api = u32::from_le_bytes(p.bytes[base..base + 4].try_into().unwrap());
            r.desc_size = u32::from_le_bytes(p.bytes[base + 4..base + 8].try_into().unwrap());
            let end = (base + 8 + r.desc_size as usize).min(PACKET_SIZE);
            r.body = p.bytes[base + 8..end].to_vec();
            r.body.resize(r.desc_size as usize, 0);
        } else if d.function == CONSOLE_IO_CREATE_OBJECT {
            // CD_CREATE_OBJECT_INFORMATION { ObjectType, ShareMode, DesiredAccess } follows the descriptor.
            r.body = p.bytes[base..base + 12].to_vec();
        }
        r
    }
    fn read_offset(&self) -> u32 {
        if self.function == CONSOLE_IO_USER_DEFINED {
            self.desc_size + 8
        } else {
            0
        }
    }
    fn write_offset(&self) -> u32 {
        if self.function == CONSOLE_IO_USER_DEFINED {
            self.desc_size
        } else {
            0
        }
    }
    /// Capacity of the extra output buffer.
    fn out_cap(&self) -> usize {
        (self.output_size as usize).saturating_sub(self.write_offset() as usize)
    }
    fn in_extra(&self) -> usize {
        (self.input_size as usize).saturating_sub(self.read_offset() as usize)
    }
    fn dup(&self) -> Req {
        Req {
            id: self.id,
            function: self.function,
            process: self.process,
            object: self.object,
            input_size: self.input_size,
            output_size: self.output_size,
            api: self.api,
            desc_size: self.desc_size,
            body: self.body.clone(),
        }
    }
}

struct Done {
    status: i32,
    info: usize,
    body: Vec<u8>,
    data: Vec<u8>,
}

impl Done {
    fn ok(body: Vec<u8>) -> Outcome {
        Outcome::Done(Done { status: STATUS_SUCCESS, info: 0, body, data: Vec::new() })
    }
    fn with_data(body: Vec<u8>, data: Vec<u8>) -> Outcome {
        Outcome::Done(Done { status: STATUS_SUCCESS, info: data.len(), body, data })
    }
    fn err(status: i32, body: Vec<u8>) -> Outcome {
        Outcome::Done(Done { status, info: 0, body, data: Vec::new() })
    }
}

enum Outcome {
    Done(Done),
    Pend,
}

enum Kind {
    /// ReadConsole (cooked or raw) and ReadFile on the input handle.
    Read { unicode: bool, raw_file: bool, exe: String },
    /// ReadConsoleInput / PeekConsoleInput without NOWAIT.
    Input { flags: u16 },
}

struct Pending {
    req: Req,
    kind: Kind,
}

enum Obj {
    Input,
    /// A handle to a screen buffer (0 = the primary one).
    Output(usize),
}

/// What belongs to one screen buffer. The fields of the buffer a request addresses live directly
/// in [`State`]; the others are parked here (see `Inner::select`).
struct BufState {
    out_mode: u32,
    attr: u16,
    cursor_size: u32,
    cursor_visible: bool,
    last_out_cr: bool,
    hi_surrogate: Option<u16>,
}

impl BufState {
    fn fresh() -> BufState {
        BufState { out_mode: 0x7, attr: DEFAULT_ATTR, cursor_size: 25, cursor_visible: true, last_out_cr: false, hi_surrogate: None }
    }
}

struct State {
    /// The screen buffer whose fields (`out_mode`, `attr`, ...) are loaded below.
    sel: usize,
    /// Parked state of the other screen buffers.
    bufs: HashMap<usize, BufState>,
    /// Open handles per extra screen buffer; it is freed with the last one.
    buf_refs: HashMap<usize, usize>,
    in_mode: u32,
    out_mode: u32,
    in_cp: u32,
    out_cp: u32,
    /// Incomplete UTF-8 sequence / lone high surrogate left over from the previous write.
    wr_tail: Vec<u8>,
    wr_hi: Option<u16>,
    attr: u16,
    queue: VecDeque<Rec>,
    pending: Vec<Pending>,
    procs: HashMap<usize, u32>,
    /// Attached processes, oldest first (GetConsoleProcessList reports them newest first).
    proc_order: Vec<usize>,
    objs: HashMap<usize, Obj>,
    next_id: usize,
    cursor_size: u32,
    cursor_visible: bool,
    title: String,
    history: History,
    aliases: Aliases,
    /// Executable name of every connected client (from the connect message).
    exes: HashMap<usize, String>,
    /// Input a finished line left over (a line longer than the caller's buffer, or the later
    /// lines of a multi-line alias expansion).
    tail: VecDeque<u16>,
    tail_multiline: bool,
    hi_surrogate: Option<u16>,
    last_out_cr: bool,
    cooked: Option<CookedRead>,
    vt: VtInput,
    ever_connected: bool,
    pseudo_hwnd: usize,
    /// Process that owns the pseudo window (0 = none yet).
    window_owner: u32,
}

const DEFAULT_ATTR: u16 = 0x07;

pub struct Inner {
    server: isize,
    reference: isize,
    input_event: isize,
    /// The router: every call goes to the screen buffer the current request addresses.
    host: Arc<dyn ConsoleHost>,
    router: Arc<Router>,
    state: Mutex<State>,
    stop: AtomicBool,
}

unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

fn h(v: isize) -> HANDLE {
    HANDLE(v as *mut c_void)
}

fn rd_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn rd_i16(b: &[u8], o: usize) -> i16 {
    i16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}
fn rd_u16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}
fn wr_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn wr_u16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn wr_i16(b: &mut [u8], o: usize, v: i16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}

fn units_le(data: &[u8]) -> Vec<u16> {
    data.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

/// Decode one console write, carrying a split UTF-8 character or surrogate pair over to the
/// next write instead of turning each half into U+FFFD (apps write in arbitrary chunks).
fn decode_write(st: &mut State, data: &[u8], unicode: bool) -> Vec<u16> {
    if unicode {
        let mut units = units_le(data);
        if let Some(hi) = st.wr_hi.take() {
            units.insert(0, hi);
        }
        if units.last().is_some_and(|u| (0xD800..0xDC00).contains(u)) {
            st.wr_hi = units.pop();
        }
        return units;
    }
    if st.out_cp != 65001 {
        return to_utf16(data, st.out_cp);
    }
    utf8_carry(&mut st.wr_tail, data)
}

fn utf8_carry(tail: &mut Vec<u8>, data: &[u8]) -> Vec<u16> {
    let mut bytes = std::mem::take(tail);
    bytes.extend_from_slice(data);
    // Hold back an incomplete trailing sequence (at most 3 bytes).
    let mut keep = 0;
    for back in 1..=bytes.len().min(3) {
        let b = bytes[bytes.len() - back];
        if b & 0xC0 == 0x80 {
            continue; // continuation byte, keep looking for the lead
        }
        let need = match b {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 1,
        };
        if need > back {
            keep = back;
        }
        break;
    }
    let cut = bytes.len() - keep;
    *tail = bytes[cut..].to_vec();
    to_utf16(&bytes[..cut], 65001)
}

fn to_utf16(bytes: &[u8], cp: u32) -> Vec<u16> {
    use windows::Win32::Globalization::MultiByteToWideChar;
    if bytes.is_empty() {
        return Vec::new();
    }
    if cp == 65001 {
        return String::from_utf8_lossy(bytes).encode_utf16().collect();
    }
    unsafe {
        let n = MultiByteToWideChar(cp, Default::default(), bytes, None);
        if n <= 0 {
            return bytes.iter().map(|&b| b as u16).collect();
        }
        let mut out = vec![0u16; n as usize];
        MultiByteToWideChar(cp, Default::default(), bytes, Some(&mut out));
        out
    }
}

fn from_utf16(units: &[u16], cp: u32) -> Vec<u8> {
    use windows::Win32::Globalization::WideCharToMultiByte;
    if units.is_empty() {
        return Vec::new();
    }
    if cp == 65001 {
        return String::from_utf16_lossy(units).into_bytes();
    }
    unsafe {
        let n = WideCharToMultiByte(cp, 0, units, None, windows::core::PCSTR::null(), None);
        if n <= 0 {
            return units.iter().map(|&u| if u < 256 { u as u8 } else { b'?' }).collect();
        }
        let mut out = vec![0u8; n as usize];
        WideCharToMultiByte(cp, 0, units, Some(&mut out), windows::core::PCSTR::null(), None);
        out
    }
}

/// Copy as much of `units` as fits into `cap_bytes`, in the client's encoding.
/// Returns the bytes and how many UTF-16 units they cover.
fn consume(units: &[u16], cap_bytes: usize, unicode: bool, cp: u32) -> (Vec<u8>, usize) {
    if unicode {
        let n = units.len().min(cap_bytes / 2);
        return (units[..n].iter().flat_map(|u| u.to_le_bytes()).collect(), n);
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < units.len() {
        let n = if (0xD800..0xDC00).contains(&units[i]) && i + 1 < units.len() { 2 } else { 1 };
        let b = from_utf16(&units[i..i + n], cp);
        if out.len() + b.len() > cap_bytes {
            break;
        }
        out.extend_from_slice(&b);
        i += n;
    }
    (out, i)
}

/// Size of `s` in bytes in the client's encoding (UTF-16 or its code page).
fn text_len(s: &str, unicode: bool, cp: u32) -> usize {
    let units: Vec<u16> = s.encode_utf16().collect();
    if unicode {
        units.len() * 2
    } else {
        from_utf16(&units, cp).len()
    }
}

/// `a\0b\0c\0` in the client's encoding, or None when it doesn't fit into `cap_bytes`.
fn pack_strings(items: &[String], cap_bytes: usize, unicode: bool, cp: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for it in items {
        let mut units: Vec<u16> = it.encode_utf16().collect();
        units.push(0);
        if unicode {
            out.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        } else {
            out.extend(from_utf16(&units, cp));
        }
        if out.len() > cap_bytes {
            return None;
        }
    }
    Some(out)
}

/// NTSTATUS the way conhost reports a failed Win32-style HRESULT (facility 7 -> 0xC007xxxx).
const fn win32_status(code: u32) -> i32 {
    (0xC007_0000 | code) as i32
}
const E_INVALIDARG_STATUS: i32 = win32_status(87);

/// The console server's view of the screen for the line editor.
struct HostScreen<'a>(&'a dyn ConsoleHost);

impl Screen for HostScreen<'_> {
    fn size(&self) -> (i32, i32) {
        let (w, h) = self.0.size();
        (w as i32, h as i32)
    }
    fn cursor(&self) -> (i32, i32) {
        let (x, y) = self.0.cursor();
        (x as i32, y as i32)
    }
    fn pending_wrap(&self) -> bool {
        self.0.cursor_pending_wrap()
    }
    fn write(&self, s: &str) {
        self.0.output(s.as_bytes());
    }
    fn read_cell(&self, x: i32, y: i32) -> (u16, u16, String) {
        self.0.read_cell_styled(x.max(0) as u16, y.max(0) as u16)
    }
}

/// Legacy console attribute -> SGR string (default colours when fg=7,bg=0).
pub fn sgr_for_attr(a: u16) -> String {
    let fg = (a & 0xF) as u8;
    let bg = ((a >> 4) & 0xF) as u8;
    // Windows colour bits are B=1,G=2,R=4; ANSI is R=1,G=2,B=4.
    let ansi = |c: u8| ((c & 4) >> 2) | (c & 2) | ((c & 1) << 2);
    let mut s = String::from("\x1b[0");
    if a & 0x4000 != 0 {
        s.push_str(";7");
    }
    if a & 0x8000 != 0 {
        s.push_str(";4");
    }
    if fg != 7 {
        let c = ansi(fg & 7);
        if fg & 8 != 0 {
            s.push_str(&format!(";{}", 90 + c));
        } else {
            s.push_str(&format!(";{}", 30 + c));
        }
    }
    if bg != 0 {
        let c = ansi(bg & 7);
        if bg & 8 != 0 {
            s.push_str(&format!(";{}", 100 + c));
        } else {
            s.push_str(&format!(";{}", 40 + c));
        }
    }
    s.push('m');
    s
}

/// Columns a character takes on the screen (2 for full-width ones).
fn unit_width(u: u16) -> u16 {
    match char::from_u32(u as u32) {
        Some(c) if c as u32 >= 0x1100 => crate::cooked::cols_of(c).max(1) as u16,
        _ => 1,
    }
}

/// The cells COMMON_LVB_LEADING_BYTE / TRAILING_BYTE marks, as conhost reads them back.
const LVB_LEAD: u16 = 0x0100;
const LVB_TRAIL: u16 = 0x0200;

fn debug_log(s: &str) {
    if std::env::var_os("WT_CONDRV_LOG").is_some() {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "[condrv] {s}");
    }
}

impl Inner {
    fn reply(&self, req: &Req, d: Done) {
        if !d.data.is_empty() {
            let _ = write_output(h(self.server), req.id, &d.data, req.write_offset());
        }
        let c = CD_IO_COMPLETE {
            identifier: req.id,
            io_status: IO_STATUS_BLOCK { status: d.status as isize, information: d.info },
            write: CD_IO_BUFFER_DESCRIPTOR { data: d.body.as_ptr() as usize, size: d.body.len() as u32, offset: 0 },
        };
        if let Err(e) = complete_io(h(self.server), &c) {
            debug_log(&format!("complete_io failed: {e}"));
        }
    }

    fn read_extra(&self, req: &Req) -> Vec<u8> {
        let n = req.in_extra();
        let mut buf = vec![0u8; n];
        if n > 0 {
            if let Err(e) = read_input(h(self.server), req.id, &mut buf, req.read_offset()) {
                debug_log(&format!("read_input failed: {e}"));
            }
        }
        buf
    }

    fn update_event(&self, st: &State) {
        if self.input_event != 0 {
            unsafe {
                if st.queue.is_empty() && st.tail.is_empty() {
                    let _ = ResetEvent(h(self.input_event));
                } else {
                    let _ = SetEvent(h(self.input_event));
                }
            }
        }
    }

    // ------------------------------------------------------------------ screen buffers

    /// Make `id` the screen buffer the following code works on: its mode, attribute and cursor
    /// settings are loaded into `st`, and the host calls go to its cells.
    fn select(&self, st: &mut State, id: usize) {
        let id = if self.router.exists(id) { id } else { PRIMARY };
        if st.sel != id {
            let parked = BufState {
                out_mode: st.out_mode,
                attr: st.attr,
                cursor_size: st.cursor_size,
                cursor_visible: st.cursor_visible,
                last_out_cr: st.last_out_cr,
                hi_surrogate: st.hi_surrogate,
            };
            st.bufs.insert(st.sel, parked);
            let next = st.bufs.remove(&id).unwrap_or_else(BufState::fresh);
            st.out_mode = next.out_mode;
            st.attr = next.attr;
            st.cursor_size = next.cursor_size;
            st.cursor_visible = next.cursor_visible;
            st.last_out_cr = next.last_out_cr;
            st.hi_surrogate = next.hi_surrogate;
            st.sel = id;
        }
        self.router.select(id);
    }

    /// The shown buffer changed: work on it, and put its cursor visibility on the terminal (the
    /// mode is one flag for the whole terminal).
    fn after_activate(&self, st: &mut State) {
        let active = self.router.active();
        self.select(st, active);
        self.emit(if st.cursor_visible { "\x1b[?25h" } else { "\x1b[?25l" });
    }

    /// A handle to buffer `id` was closed; the buffer goes with its last handle.
    fn release_buffer(&self, st: &mut State, id: usize) {
        if id == PRIMARY {
            return;
        }
        let left = match st.buf_refs.get_mut(&id) {
            Some(n) => {
                *n = n.saturating_sub(1);
                *n
            }
            None => 0,
        };
        if left > 0 {
            return;
        }
        st.buf_refs.remove(&id);
        let was_shown = self.router.active() == id;
        if st.sel == id {
            self.select(st, PRIMARY);
        }
        st.bufs.remove(&id);
        self.router.free(id);
        if was_shown {
            self.after_activate(st);
        }
    }

    // ------------------------------------------------------------------ output helpers

    fn emit(&self, s: &str) {
        self.host.output(s.as_bytes());
    }

    fn write_units(&self, st: &mut State, units: &[u16]) {
        let mut v: Vec<u16> = Vec::with_capacity(units.len() + 1);
        if let Some(hi) = st.hi_surrogate.take() {
            v.push(hi);
        }
        v.extend_from_slice(units);
        if let Some(&last) = v.last() {
            if (0xD800..0xDC00).contains(&last) {
                st.hi_surrogate = Some(last);
                v.pop();
            }
        }
        let text = String::from_utf16_lossy(&v);
        if std::env::var_os("WT_CONDRV_TRACE").is_some() {
            debug_log(&format!("write {:?}", text));
        }
        let processed = st.out_mode & ENABLE_PROCESSED_OUTPUT != 0;
        let vt = st.out_mode & ENABLE_VT_OUTPUT != 0;
        let auto_cr = st.out_mode & DISABLE_NEWLINE_AUTO_RETURN == 0;
        let mut out = String::with_capacity(text.len() + 8);
        for c in text.chars() {
            match c {
                '\n' if processed && auto_cr => {
                    if !st.last_out_cr {
                        out.push('\r');
                    }
                    out.push('\n');
                }
                '\x1b' if !vt => out.push('\u{2190}'),
                '\0' => {}
                c => out.push(c),
            }
            st.last_out_cr = c == '\r';
        }
        if !out.is_empty() {
            self.emit(&out);
        }
    }

    /// Write cells (x, y, char, attr) back to the terminal, restoring cursor and current attribute.
    fn put_cells(&self, st: &State, cells: &[(u16, u16, u16, u16)]) {
        if cells.is_empty() {
            return;
        }
        let (cx, cy) = self.host.cursor();
        let mut s = String::new();
        s.push_str("\x1b[?25l");
        let mut i = 0;
        while i < cells.len() {
            let (x, y, _, a) = cells[i];
            s.push_str(&format!("\x1b[{};{}H", y + 1, x + 1));
            s.push_str(&sgr_for_attr(a));
            let mut j = i;
            let mut run: Vec<u16> = Vec::new();
            let mut next_x = x;
            while j < cells.len() && cells[j].1 == y && cells[j].3 == a && cells[j].0 == next_x {
                let ch = cells[j].2;
                run.push(if ch < 0x20 { b' ' as u16 } else { ch });
                next_x += unit_width(ch);
                j += 1;
            }
            s.push_str(&String::from_utf16_lossy(&run));
            i = j;
        }
        s.push_str(&format!("\x1b[{};{}H", cy + 1, cx + 1));
        s.push_str(&sgr_for_attr(st.attr));
        if st.cursor_visible {
            s.push_str("\x1b[?25h");
        }
        self.emit(&s);
    }

    fn clamp(&self, x: i16, y: i16) -> (u16, u16) {
        let (w, hh) = self.host.size();
        (x.clamp(0, w as i16 - 1) as u16, y.clamp(0, hh as i16 - 1) as u16)
    }

    // ------------------------------------------------------------------ input handling

    fn push_records(&self, st: &mut State, recs: Vec<Rec>) {
        for r in recs {
            // Ctrl+C with processed input is a signal, not input.
            if r.event_type() == KEY_EVENT && r.ch() == 3 && r.state() & LEFT_CTRL != 0 && st.in_mode & ENABLE_PROCESSED_INPUT != 0 {
                if r.is_key_down() {
                    self.signal(st, 0);
                }
                continue;
            }
            if r.event_type() == WINDOW_BUFFER_SIZE_EVENT && st.in_mode & ENABLE_WINDOW_INPUT == 0 {
                continue;
            }
            if r.event_type() == FOCUS_EVENT {
                continue;
            }
            // Mouse records are NOT filtered by ENABLE_MOUSE_INPUT: the OS conhost delivers them
            // either way (measured). Whether the terminal sends any is decided by `mouse_input_wanted`.
            st.queue.push_back(r);
        }
        self.pump(st);
    }

    /// Deliver CTRL_C (0) / CTRL_BREAK (1) to every attached client.
    fn signal(&self, st: &mut State, event: u32) {
        // A pending cooked read is abandoned, like conhost does.
        if let Some(pos) = st.pending.iter().position(|p| matches!(p.kind, Kind::Read { .. })) {
            let p = st.pending.remove(pos);
            st.cooked = None;
            // The client must see "interrupted, nothing read": the byte count in the reply body
            // would otherwise still be the size of its buffer.
            let mut body = p.req.body.clone();
            if matches!(p.kind, Kind::Read { raw_file: false, .. }) && body.len() >= 20 {
                wr_u32(&mut body, 12, 0);
                wr_u32(&mut body, 16, 0);
            }
            let d = Done { status: STATUS_ALERTED, info: 0, body, data: Vec::new() };
            self.reply(&p.req, d);
        }
        let flags = if event == 0 { 1 } else { 2 };
        for &pid in st.procs.values() {
            send_ctrl(pid, event, flags);
        }
    }

    /// Try to satisfy pending reads from the input queue.
    fn pump(&self, st: &mut State) {
        while !st.pending.is_empty() {
            let p = st.pending.remove(0);
            match self.try_complete(st, &p) {
                Some(d) => self.reply(&p.req, d),
                None => {
                    st.pending.insert(0, p);
                    break;
                }
            }
        }
        self.update_event(st);
    }

    fn try_complete(&self, st: &mut State, p: &Pending) -> Option<Done> {
        // Echo of a line being typed goes to the buffer that is shown.
        let shown = self.router.active();
        self.select(st, shown);
        match p.kind {
            Kind::Input { flags } => {
                if st.queue.is_empty() {
                    return None;
                }
                let cap = p.req.out_cap() / 20;
                Some(self.take_records(st, &p.req, flags, cap))
            }
            Kind::Read { unicode, raw_file, ref exe } => self.read_text(st, &p.req, unicode, raw_file, exe),
        }
    }

    fn take_records(&self, st: &mut State, req: &Req, flags: u16, cap: usize) -> Done {
        let peek = flags & 1 != 0;
        let n = st.queue.len().min(cap);
        let mut data = Vec::with_capacity(n * 20);
        for r in st.queue.iter().take(n) {
            data.extend_from_slice(&r.0);
        }
        if !peek {
            st.queue.drain(..n);
        }
        let mut body = req.body.clone();
        wr_u32(&mut body, 0, n as u32);
        Done { status: STATUS_SUCCESS, info: data.len(), body, data }
    }

    /// Satisfy a ReadConsole / ReadFile. Returns None when it must keep waiting.
    fn read_text(&self, st: &mut State, req: &Req, unicode: bool, raw_file: bool, exe: &str) -> Option<Done> {
        let cap_bytes = req.out_cap();
        let cp = st.in_cp;
        if cap_bytes < 1 || (unicode && cap_bytes < 2) {
            return Some(Done { status: STATUS_BUFFER_TOO_SMALL, info: 0, body: req.body.clone(), data: Vec::new() });
        }

        // Input a previous line left behind is handed out first, whatever the mode.
        if !st.tail.is_empty() {
            let pending: Vec<u16> = st.tail.iter().copied().collect();
            let end =
                if st.tail_multiline { pending.iter().position(|&c| c == 10).map_or(pending.len(), |p| p + 1) } else { pending.len() };
            let (bytes, used) = consume(&pending[..end], cap_bytes, unicode, cp);
            st.tail.drain(..used);
            if st.tail.is_empty() {
                st.tail_multiline = false;
            }
            return Some(self.finish_bytes(st, req, bytes, 0, raw_file));
        }

        if st.in_mode & ENABLE_LINE_INPUT != 0 {
            return self.read_cooked(st, req, unicode, raw_file, exe, cap_bytes);
        }

        // Raw: hand over whatever characters are available (at least one).
        let vt_input = st.in_mode & ENABLE_VT_INPUT != 0;
        let mut units: Vec<u16> = Vec::new();
        let mut used = 0usize;
        while let Some(r) = st.queue.front() {
            let text_key =
                r.event_type() == KEY_EVENT && r.is_key_down() && r.ch() != 0 && (vt_input || (r.vk() != VK_ESCAPE && r.ch() != 10));
            if !text_key {
                st.queue.pop_front();
                continue;
            }
            let ch = r.ch();
            let n = if unicode { 2 } else { from_utf16(&[ch], cp).len().max(1) };
            if used + n > cap_bytes {
                break;
            }
            used += n;
            units.push(ch);
            st.queue.pop_front();
        }
        if units.is_empty() {
            return None;
        }
        let (bytes, _) = consume(&units, cap_bytes, unicode, cp);
        Some(self.finish_bytes(st, req, bytes, 0, raw_file))
    }

    /// The line editor: feed it the queued keys; when it hands back a finished line, deliver as
    /// much of it as the caller's buffer holds and keep the rest for the next read.
    fn read_cooked(&self, st: &mut State, req: &Req, unicode: bool, raw_file: bool, exe: &str, cap_bytes: usize) -> Option<Done> {
        let echo = st.in_mode & ENABLE_ECHO_INPUT != 0;
        let processed = st.in_mode & ENABLE_PROCESSED_INPUT != 0;
        let vt_input = st.in_mode & ENABLE_VT_INPUT != 0;
        let insert = st.in_mode & 0x20 != 0;
        let cp = st.in_cp;
        let screen = HostScreen(&*self.host);
        if st.cooked.is_none() {
            // ReadFile on the console has neither initial text nor a wakeup mask.
            st.cooked = Some(CookedRead::new(&[], &screen, 0, insert));
        }
        let hidx = st.history.for_process(req.process, exe);
        let no_dup = st.history.no_dup;
        let fin = {
            let State { cooked, history, aliases, queue, .. } = &mut *st;
            let hist = hidx.map(|i| history.get(i));
            let mut ctx = CookedCtx { screen: &screen, history: hist, aliases, exe, echo, processed, vt_input, no_dup };
            cooked.as_mut().unwrap().read(&mut ctx, queue)?
        };
        st.cooked = None;

        let multiline = fin.line_count > 1;
        let first_end = if multiline { fin.text.iter().position(|&c| c == 10).map_or(fin.text.len(), |p| p + 1) } else { fin.text.len() };
        let (bytes, used) = consume(&fin.text[..first_end], cap_bytes, unicode, cp);
        let rest = &fin.text[used..];
        if !rest.is_empty() {
            st.tail.extend(rest.iter().copied());
            st.tail_multiline = multiline;
        }
        Some(self.finish_bytes(st, req, bytes, fin.control_key_state, raw_file))
    }

    fn finish_bytes(&self, st: &State, req: &Req, mut bytes: Vec<u8>, control_key_state: u32, raw_file: bool) -> Done {
        // ReadFile treats a leading Ctrl+Z as end of file (when processed input is on).
        if raw_file && st.in_mode & ENABLE_PROCESSED_INPUT != 0 && bytes.first() == Some(&0x1a) {
            bytes.clear();
        }
        let mut body = req.body.clone();
        if !raw_file && body.len() >= 20 {
            wr_u32(&mut body, 12, control_key_state);
            wr_u32(&mut body, 16, bytes.len() as u32);
        }
        Done { status: STATUS_SUCCESS, info: bytes.len(), body, data: bytes }
    }

    // ------------------------------------------------------------------ API dispatch

    fn handle(&self, st: &mut State, req: Req) {
        // Work on the screen buffer the handle belongs to (the shown one for everything else).
        let target = match st.objs.get(&req.object) {
            Some(Obj::Output(b)) => *b,
            _ => self.router.active(),
        };
        self.select(st, target);
        let out = match req.function {
            CONSOLE_IO_CONNECT => self.connect(st, &req),
            CONSOLE_IO_DISCONNECT => {
                let left = st.procs.remove(&req.process);
                st.proc_order.retain(|&p| p != req.process);
                if left.is_some() && left == Some(st.window_owner) && st.pseudo_hwnd != 0 {
                    // The root process left: the oldest one that is still attached takes over.
                    let next = st.proc_order.first().and_then(|id| st.procs.get(id)).copied().unwrap_or(0);
                    if next != 0 {
                        set_window_owner(st.pseudo_hwnd, next, main_thread_of(next));
                        st.window_owner = next;
                    }
                }
                st.exes.remove(&req.process);
                st.history.free(req.process);
                let gone = st.procs.is_empty() && st.ever_connected;
                self.reply(&req, Done { status: STATUS_SUCCESS, info: 0, body: Vec::new(), data: Vec::new() });
                if gone {
                    self.host.all_clients_gone();
                }
                return;
            }
            CONSOLE_IO_CREATE_OBJECT => {
                let b = &req.body;
                let ty = rd_u32(b, 0);
                let access = rd_u32(b, 8);
                let is_input = match ty {
                    1 => true,
                    2 | 3 => false,
                    _ => access & 0xC000_0000 == 0x8000_0000,
                };
                let kind = if is_input {
                    Obj::Input
                } else if ty == 3 {
                    // CreateConsoleScreenBuffer: a new, empty buffer the size of the window.
                    let buf = self.router.create();
                    st.bufs.insert(buf, BufState::fresh());
                    st.buf_refs.insert(buf, 1);
                    Obj::Output(buf)
                } else {
                    // CONOUT$ and friends open whichever buffer is active now.
                    let buf = self.router.active();
                    if buf != PRIMARY {
                        *st.buf_refs.entry(buf).or_insert(0) += 1;
                    }
                    Obj::Output(buf)
                };
                let id = self.new_id(st);
                st.objs.insert(id, kind);
                Outcome::Done(Done { status: STATUS_SUCCESS, info: id, body: Vec::new(), data: Vec::new() })
            }
            CONSOLE_IO_CLOSE_OBJECT => {
                if let Some(Obj::Output(buf)) = st.objs.remove(&req.object) {
                    self.release_buffer(st, buf);
                }
                Done::ok(Vec::new())
            }
            CONSOLE_IO_RAW_WRITE if !matches!(st.objs.get(&req.object), Some(Obj::Output(_))) => {
                Done::err(STATUS_INVALID_HANDLE, Vec::new())
            }
            CONSOLE_IO_RAW_READ if !matches!(st.objs.get(&req.object), Some(Obj::Input)) => Done::err(STATUS_INVALID_HANDLE, Vec::new()),
            CONSOLE_IO_RAW_WRITE => {
                let data = self.read_extra(&req);
                let units = decode_write(st, &data, false);
                self.write_units(st, &units);
                Outcome::Done(Done { status: STATUS_SUCCESS, info: data.len(), body: Vec::new(), data: Vec::new() })
            }
            CONSOLE_IO_RAW_READ => {
                let exe = st.exes.get(&req.process).cloned().unwrap_or_default();
                let p = Pending { req, kind: Kind::Read { unicode: false, raw_file: true, exe } };
                match self.try_complete(st, &p) {
                    Some(d) => self.reply(&p.req, d),
                    None => st.pending.push(p),
                }
                self.update_event(st);
                return;
            }
            CONSOLE_IO_RAW_FLUSH => Done::ok(Vec::new()),
            CONSOLE_IO_USER_DEFINED => self.user_api(st, &req),
            _ => Done::err(STATUS_ILLEGAL_FUNCTION, Vec::new()),
        };
        if let Outcome::Done(d) = out {
            self.reply(&req, d);
        }
    }

    fn new_id(&self, st: &mut State) -> usize {
        st.next_id += 8;
        st.next_id
    }

    fn connect(&self, st: &mut State, req: &Req) -> Outcome {
        let pid = req.process as u32;
        let proc_id = req.process; // reuse the pid as the process object id
        st.procs.insert(proc_id, pid);
        st.proc_order.retain(|&p| p != proc_id);
        st.proc_order.push(proc_id);
        let first = !st.ever_connected;
        st.ever_connected = true;
        // CONSOLE_SERVER_MSG: ApplicationNameLength at 558 (bytes), ApplicationName at 560.
        let info = self.read_extra(req);
        if info.len() >= 560 {
            let n = (rd_u16(&info, 558) as usize).min(256).min(info.len() - 560) & !1;
            let name = String::from_utf16_lossy(&units_le(&info[560..560 + n]));
            debug_log(&format!("connect pid={pid} app={name:?}"));
            if !name.is_empty() {
                // An empty startup title makes cmd.exe on build 26100 print a
                // memory error before its first prompt. Seed the API value only.
                // Later clients must preserve even an explicitly cleared title.
                if first {
                    st.title.clone_from(&name);
                }
                st.history.for_process(proc_id, &name);
                st.exes.insert(proc_id, name);
            }
        }
        notify_console_application(pid);
        let inp = self.new_id(st);
        let outp = self.new_id(st);
        st.objs.insert(inp, Obj::Input);
        // The standard handles belong to the buffer that is shown when the process connects.
        let shown = self.router.active();
        if shown != PRIMARY {
            *st.buf_refs.entry(shown).or_insert(0) += 1;
        }
        st.objs.insert(outp, Obj::Output(shown));
        let mut body = Vec::new();
        for v in [proc_id, inp, outp] {
            body.extend_from_slice(&(v as u64).to_le_bytes());
        }
        Outcome::Done(Done { status: STATUS_SUCCESS, info: body.len(), body, data: Vec::new() })
    }

    fn is_output(&self, st: &State, req: &Req) -> bool {
        matches!(st.objs.get(&req.object), Some(Obj::Output(_)))
    }

    /// Which kind of console object an API may be called on (None = either).
    fn required_object(api: u32) -> Option<bool> {
        // Some(true) = input buffer, Some(false) = screen buffer.
        match api {
            0x0100_0003 | 0x0100_0004 | 0x0100_0005 | 0x0200_0003 | 0x0200_0010 => Some(true),
            0x0100_0006 | 0x0200_0000 | 0x0200_0002 | 0x0200_0005..=0x0200_000E | 0x0200_000F | 0x0200_0011..=0x0200_0013 => Some(false),
            _ => None,
        }
    }

    fn user_api(&self, st: &mut State, req: &Req) -> Outcome {
        let mut b = req.body.clone();
        if let Some(want_input) = Self::required_object(req.api) {
            let ok = match st.objs.get(&req.object) {
                Some(Obj::Input) => want_input,
                Some(Obj::Output(_)) => !want_input,
                None => false,
            };
            if !ok {
                return Done::err(STATUS_INVALID_HANDLE, b);
            }
        }
        macro_rules! need {
            ($n:expr) => {
                if b.len() < $n {
                    return Done::err(STATUS_ILLEGAL_FUNCTION, req.body.clone());
                }
            };
        }
        match req.api {
            // ---------------------------------------------------------------- layer 1
            0x0100_0000 => {
                need!(8);
                let out = b[4] != 0;
                wr_u32(&mut b, 0, if out { st.out_cp } else { st.in_cp });
                Done::ok(b)
            }
            0x0100_0001 => {
                need!(4);
                let m = if self.is_output(st, req) { st.out_mode } else { st.in_mode };
                wr_u32(&mut b, 0, m);
                Done::ok(b)
            }
            0x0100_0002 => {
                need!(4);
                let m = rd_u32(&b, 0);
                if self.is_output(st, req) {
                    st.out_mode = m;
                } else {
                    let was = st.in_mode & ENABLE_MOUSE_INPUT != 0;
                    st.in_mode = m;
                    let now = m & ENABLE_MOUSE_INPUT != 0;
                    if was != now {
                        // conhost asks its terminal to report the mouse while a client wants it
                        self.host.mouse_input_wanted(now);
                    }
                }
                Done::ok(b)
            }
            0x0100_0003 => {
                need!(4);
                wr_u32(&mut b, 0, st.queue.len() as u32);
                Done::ok(b)
            }
            0x0100_0004 => {
                need!(8);
                let flags = rd_u16(&b, 4);
                let cap = req.out_cap() / 20;
                if st.queue.is_empty() {
                    if flags & 2 != 0 || cap == 0 {
                        wr_u32(&mut b, 0, 0);
                        return Done::ok(b);
                    }
                    st.pending.push(Pending { req: req.dup(), kind: Kind::Input { flags } });
                    return Outcome::Pend;
                }
                Outcome::Done(self.take_records(st, req, flags, cap))
            }
            0x0100_0005 => {
                need!(20);
                let unicode = b[0] != 0;
                let exe_len = rd_u16(&b, 2) as usize; // in WCHARs
                let initial_bytes = rd_u32(&b, 4) as usize;
                let wakeup = rd_u32(&b, 8);
                let extra = if exe_len > 0 || initial_bytes > 0 { self.read_extra(req) } else { Vec::new() };
                let exe_bytes = (exe_len * 2).min(extra.len());
                let exe = if exe_len > 0 {
                    String::from_utf16_lossy(&units_le(&extra[..exe_bytes]))
                } else {
                    st.exes.get(&req.process).cloned().unwrap_or_default()
                };
                if st.in_mode & ENABLE_LINE_INPUT != 0 && st.tail.is_empty() && st.cooked.is_none() {
                    // InitialNumBytes only exists for ReadConsoleW.
                    let initial: Vec<u16> = if unicode && initial_bytes > 0 && extra.len() >= exe_bytes + initial_bytes {
                        units_le(&extra[exe_bytes..exe_bytes + initial_bytes])
                    } else {
                        Vec::new()
                    };
                    let insert = st.in_mode & 0x20 != 0;
                    st.cooked = Some(CookedRead::new(&initial, &HostScreen(&*self.host), wakeup, insert));
                }
                let p = Pending { req: req.dup(), kind: Kind::Read { unicode, raw_file: false, exe } };
                match self.try_complete(st, &p) {
                    Some(d) => Outcome::Done(d),
                    None => {
                        st.pending.push(p);
                        Outcome::Pend
                    }
                }
            }
            0x0100_0006 => {
                need!(8);
                let unicode = b[4] != 0;
                let data = self.read_extra(req);
                let units = decode_write(st, &data, unicode);
                self.write_units(st, &units);
                wr_u32(&mut b, 0, data.len() as u32);
                Done::ok(b)
            }
            0x0100_0007 => Done::ok(b), // NotifyLastClose
            0x0100_0008 => {
                if b.len() >= 2 {
                    wr_u16(&mut b, 0, 0x0409);
                }
                Done::ok(b)
            }
            // ---------------------------------------------------------------- layer 2
            0x0200_0000 => {
                need!(16);
                let (x, y) = (rd_i16(&b, 0), rd_i16(&b, 2));
                let ty = rd_u32(&b, 4);
                let el = rd_u16(&b, 8);
                let len = rd_u32(&b, 12) as usize;
                let (w, hh) = self.host.size();
                let mut cells = Vec::new();
                if x >= 0 && y >= 0 && (x as u16) < w && (y as u16) < hh {
                    let (mut cx, mut cy) = (x as u16, y as u16);
                    for _ in 0..len {
                        if cy >= hh {
                            break;
                        }
                        let (oc, oa) = self.host.read_cell(cx, cy);
                        let (c, a) = match ty {
                            3 => (oc, el),
                            1 => (to_utf16(&[el as u8], st.out_cp).first().copied().unwrap_or(32), oa),
                            _ => (el, oa),
                        };
                        cells.push((cx, cy, c, a));
                        cx += 1;
                        if cx >= w {
                            cx = 0;
                            cy += 1;
                        }
                    }
                }
                let n = cells.len();
                self.put_cells(st, &cells);
                wr_u32(&mut b, 12, n as u32);
                Done::ok(b)
            }
            0x0200_0001 => {
                need!(8);
                let ev = rd_u32(&b, 0);
                self.signal(st, ev);
                Done::ok(b)
            }
            0x0200_0002 => {
                // SetActiveScreenBuffer: show the buffer this handle belongs to.
                if let Some(Obj::Output(target)) = st.objs.get(&req.object) {
                    let target = *target;
                    self.router.activate(target);
                    self.after_activate(st);
                }
                Done::ok(b)
            }
            0x0200_0003 => {
                st.queue.clear();
                self.update_event(st);
                Done::ok(b)
            }
            0x0200_0004 => {
                need!(8);
                let cp = rd_u32(&b, 0);
                if b[4] != 0 {
                    st.out_cp = cp;
                } else {
                    st.in_cp = cp;
                }
                Done::ok(b)
            }
            0x0200_0005 => {
                need!(8);
                wr_u32(&mut b, 0, st.cursor_size);
                b[4] = st.cursor_visible as u8;
                Done::ok(b)
            }
            0x0200_0006 => {
                need!(8);
                st.cursor_size = rd_u32(&b, 0);
                st.cursor_visible = b[4] != 0;
                self.emit(if st.cursor_visible { "\x1b[?25h" } else { "\x1b[?25l" });
                Done::ok(b)
            }
            0x0200_0007 => {
                need!(92);
                let (w, hh) = self.host.size();
                let (cx, cy) = self.host.cursor();
                wr_i16(&mut b, 0, w as i16);
                wr_i16(&mut b, 2, hh as i16);
                wr_i16(&mut b, 4, cx as i16);
                wr_i16(&mut b, 6, cy as i16);
                wr_i16(&mut b, 8, 0);
                wr_i16(&mut b, 10, 0);
                wr_u16(&mut b, 12, st.attr);
                wr_i16(&mut b, 14, w as i16);
                wr_i16(&mut b, 16, hh as i16);
                wr_i16(&mut b, 18, w as i16);
                wr_i16(&mut b, 20, hh as i16);
                wr_u16(&mut b, 22, 0xF5);
                b[24] = 0;
                let ct = self.host.color_table();
                for (i, c) in ct.iter().enumerate() {
                    wr_u32(&mut b, 28 + i * 4, *c);
                }
                Done::ok(b)
            }
            0x0200_0008 => {
                if b.len() >= 14 {
                    st.attr = rd_u16(&b, 12);
                    self.emit(&sgr_for_attr(st.attr));
                }
                Done::ok(b)
            }
            0x0200_0009 => Done::ok(b), // SetScreenBufferSize: the buffer is the window
            0x0200_000A => {
                need!(4);
                let (x, y) = self.clamp(rd_i16(&b, 0), rd_i16(&b, 2));
                self.emit(&format!("\x1b[{};{}H", y + 1, x + 1));
                Done::ok(b)
            }
            0x0200_000B => {
                need!(4);
                let (w, hh) = self.host.size();
                wr_i16(&mut b, 0, w as i16);
                wr_i16(&mut b, 2, hh as i16);
                Done::ok(b)
            }
            0x0200_000C => {
                need!(26);
                self.scroll(st, &b);
                Done::ok(b)
            }
            0x0200_000D => {
                need!(2);
                st.attr = rd_u16(&b, 0);
                self.emit(&sgr_for_attr(st.attr));
                Done::ok(b)
            }
            0x0200_000E => Done::ok(b), // SetWindowInfo
            0x0200_000F => {
                need!(12);
                let (x, y) = (rd_i16(&b, 0), rd_i16(&b, 2));
                let ty = rd_u32(&b, 4);
                let (w, hh) = self.host.size();
                let elem = if ty == 3 || ty == 2 { 2 } else { 1 };
                let max = req.out_cap() / elem;
                let mut cells: Vec<(u16, u16)> = Vec::new();
                if x >= 0 && y >= 0 {
                    let (mut cx, mut cy) = (x as u16, y as u16);
                    while cells.len() < max && cy < hh {
                        cells.push(self.host.read_cell(cx, cy));
                        cx += 1;
                        if cx >= w {
                            cx = 0;
                            cy += 1;
                        }
                    }
                }
                // A wide character cut off by either end of the read is not reported as one.
                let n = cells.len();
                let cut_first = |i: usize, a: u16| i == 0 && a & LVB_TRAIL != 0;
                let cut_last = |i: usize, a: u16| i + 1 == n && a & LVB_LEAD != 0;
                let mut data = Vec::new();
                let mut count = 0u32;
                for (i, &(c, a)) in cells.iter().enumerate() {
                    if ty == 3 {
                        let a = if cut_first(i, a) || cut_last(i, a) { a & !(LVB_LEAD | LVB_TRAIL) } else { a };
                        data.extend_from_slice(&a.to_le_bytes());
                        count += 1;
                        continue;
                    }
                    // characters: the trailing half of a wide character is not a character
                    let c = if a & LVB_TRAIL != 0 {
                        if i != 0 {
                            continue;
                        }
                        b' ' as u16
                    } else if cut_last(i, a) {
                        b' ' as u16
                    } else {
                        c
                    };
                    match ty {
                        2 | 4 => data.extend_from_slice(&c.to_le_bytes()),
                        _ => data.push(from_utf16(&[c], st.out_cp).first().copied().unwrap_or(b' ')),
                    }
                    count += 1;
                }
                wr_u32(&mut b, 8, count);
                Done::with_data(b, data)
            }
            0x0200_0010 => {
                need!(6);
                let data = self.read_extra(req);
                let recs: Vec<Rec> = data
                    .as_chunks::<20>()
                    .0
                    .iter()
                    .map(|c| {
                        let mut a = [0u8; 20];
                        a.copy_from_slice(c);
                        Rec(a)
                    })
                    .collect();
                wr_u32(&mut b, 0, recs.len() as u32);
                for r in recs {
                    st.queue.push_back(r);
                }
                self.pump(st);
                Done::ok(b)
            }
            0x0200_0011 => {
                need!(9);
                let unicode = b[8] != 0;
                let (l, t, r, bo) = (rd_i16(&b, 0), rd_i16(&b, 2), rd_i16(&b, 4), rd_i16(&b, 6));
                let data = self.read_extra(req);
                let (w, hh) = self.host.size();
                let rw = (r - l + 1).max(0) as usize;
                let rh = (bo - t + 1).max(0) as usize;
                let mut cells = Vec::new();
                let attr_at = |o: usize| u16::from_le_bytes([data[o + 2], data[o + 3]]);
                'rows: for yy in 0..rh {
                    for xx in 0..rw {
                        let o = (yy * rw + xx) * 4;
                        if o + 4 > data.len() {
                            break 'rows;
                        }
                        let (px, py) = (l + xx as i16, t + yy as i16);
                        if px < 0 || py < 0 || px as u16 >= w || py as u16 >= hh {
                            continue;
                        }
                        let raw = u16::from_le_bytes([data[o], data[o + 1]]);
                        let mut ch = if unicode { raw } else { to_utf16(&[raw as u8], st.out_cp).first().copied().unwrap_or(32) };
                        let a = attr_at(o);
                        // A wide character is written by its leading cell; the trailing cell only
                        // marks the second half. Halves without their other half become blanks.
                        let next_is_trail = xx + 1 < rw && o + 8 <= data.len() && attr_at(o + 4) & LVB_TRAIL != 0;
                        let prev_is_lead = xx > 0 && attr_at(o - 4) & LVB_LEAD != 0;
                        if a & LVB_TRAIL != 0 {
                            if prev_is_lead {
                                continue;
                            }
                            ch = b' ' as u16;
                        } else if a & LVB_LEAD != 0 && !next_is_trail {
                            ch = b' ' as u16;
                        }
                        cells.push((px as u16, py as u16, ch, a & !(LVB_LEAD | LVB_TRAIL)));
                    }
                }
                self.put_cells(st, &cells);
                Done::ok(b)
            }
            0x0200_0012 => {
                need!(12);
                let (x, y) = (rd_i16(&b, 0), rd_i16(&b, 2));
                let ty = rd_u32(&b, 4);
                let data = self.read_extra(req);
                let (w, hh) = self.host.size();
                let mut cells = Vec::new();
                let mut done = 0u32;
                if x >= 0 && y >= 0 {
                    let (mut cx, mut cy) = (x as u16, y as u16);
                    let items = if ty == 1 { data.len() } else { data.len() / 2 };
                    for i in 0..items {
                        if cy >= hh {
                            break;
                        }
                        let (oc, oa) = self.host.read_cell(cx, cy);

                        let item_width = match ty {
                            // attributes: the cell keeps its character; the trailing half of a
                            // wide character is covered by rewriting its leading half
                            3 => {
                                let na = u16::from_le_bytes([data[i * 2], data[i * 2 + 1]]) & !(LVB_LEAD | LVB_TRAIL);
                                if oa & LVB_TRAIL == 0 {
                                    cells.push((cx, cy, oc, na));
                                }
                                1
                            }
                            _ => {
                                let c = if ty == 1 {
                                    to_utf16(&data[i..i + 1], st.out_cp).first().copied().unwrap_or(32)
                                } else {
                                    u16::from_le_bytes([data[i * 2], data[i * 2 + 1]])
                                };
                                cells.push((cx, cy, c, oa & !(LVB_LEAD | LVB_TRAIL)));
                                unit_width(c)
                            }
                        };
                        done += 1;
                        for _ in 0..item_width {
                            cx += 1;
                            if cx >= w {
                                cx = 0;
                                cy += 1;
                            }
                        }
                    }
                }
                wr_u32(&mut b, 8, done);
                self.put_cells(st, &cells);
                Done::ok(b)
            }
            0x0200_0013 => {
                need!(9);
                let unicode = b[8] != 0;
                let (l, t, r, bo) = (rd_i16(&b, 0), rd_i16(&b, 2), rd_i16(&b, 4), rd_i16(&b, 6));
                let (w, hh) = self.host.size();
                let rw = (r - l + 1).max(0) as usize;
                let rh = (bo - t + 1).max(0) as usize;
                let mut data = Vec::with_capacity(rw * rh * 4);
                for yy in 0..rh {
                    for xx in 0..rw {
                        let (px, py) = (l + xx as i16, t + yy as i16);
                        let (mut c, a) = if px >= 0 && py >= 0 && (px as u16) < w && (py as u16) < hh {
                            self.host.read_cell(px as u16, py as u16)
                        } else {
                            (32, 7)
                        };
                        if a & LVB_TRAIL != 0 && px > 0 {
                            c = self.host.read_cell(px as u16 - 1, py as u16).0;
                        }
                        let raw = if unicode { c } else { from_utf16(&[c], st.out_cp).first().copied().unwrap_or(b' ') as u16 };
                        data.extend_from_slice(&raw.to_le_bytes());
                        data.extend_from_slice(&a.to_le_bytes());
                    }
                }
                data.truncate(req.out_cap());
                Done::with_data(b, data)
            }
            0x0200_0014 => {
                need!(6);
                let unicode = b[4] != 0;
                let units: Vec<u16> = st.title.encode_utf16().collect();
                let data: Vec<u8> =
                    if unicode { units.iter().flat_map(|u| u.to_le_bytes()).collect() } else { from_utf16(&units, st.out_cp) };
                let n = data.len().min(req.out_cap());
                wr_u32(&mut b, 0, (if unicode { units.len() } else { data.len() }) as u32);
                Done::with_data(b, data[..n].to_vec())
            }
            0x0200_0015 => {
                need!(1);
                let unicode = b[0] != 0;
                let data = self.read_extra(req);
                let units: Vec<u16> = if unicode { units_le(&data) } else { to_utf16(&data, st.in_cp) };
                st.title = String::from_utf16_lossy(&units);
                self.host.set_title(&st.title);
                self.emit(&format!("\x1b]0;{}\x07", st.title.replace(['\x07', '\x1b'], "")));
                Done::ok(b)
            }
            // ---------------------------------------------------------------- layer 3
            0x0300_0000 => {
                need!(4);
                wr_u32(&mut b, 0, 1);
                Done::ok(b)
            }
            0x0300_0001 => {
                need!(4);
                // GetNumberOfConsoleMouseButtons: what the system's mouse has.
                let buttons = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CMOUSEBUTTONS)
                };
                wr_u32(&mut b, 0, buttons.max(0) as u32);
                Done::ok(b)
            }
            0x0300_0002 => {
                need!(8);
                wr_u32(&mut b, 4, 1);
                let mut d = Vec::new();
                d.extend_from_slice(&0u32.to_le_bytes());
                d.extend_from_slice(&8i16.to_le_bytes());
                d.extend_from_slice(&16i16.to_le_bytes());
                Done::with_data(b, d)
            }
            0x0300_0003 => {
                need!(8);
                wr_i16(&mut b, 4, 8);
                wr_i16(&mut b, 6, 16);
                Done::ok(b)
            }
            0x0300_0004 | 0x0300_002C => {
                need!(20);
                wr_u32(&mut b, 4, 0);
                // A pseudoconsole has no window: conhost reports a font 16 high and 0 wide.
                wr_i16(&mut b, 8, 0);
                wr_i16(&mut b, 10, 16);
                wr_u32(&mut b, 12, 54);
                wr_u32(&mut b, 16, 400);
                if b.len() >= 20 + 64 {
                    for (i, u) in "Consolas".encode_utf16().enumerate() {
                        wr_u16(&mut b, 20 + i * 2, u);
                    }
                }
                Done::ok(b)
            }
            0x0300_0005 | 0x0300_0006 | 0x0300_0007 | 0x0300_0009 | 0x0300_000C | 0x0300_000D | 0x0300_001C | 0x0300_001D | 0x0300_0021
            | 0x0300_0022 | 0x0300_0024 | 0x0300_0025 | 0x0300_0026 | 0x0300_0027 | 0x0300_0023 | 0x0300_0028 => Done::ok(b),
            0x0300_000A => {
                if b.len() >= 8 {
                    wr_u32(&mut b, 4, 1);
                }
                Done::ok(b)
            }
            0x0300_0011 => {
                need!(4);
                wr_u32(&mut b, 0, 0);
                Done::ok(b)
            }
            0x0300_0012 => {
                // AddConsoleAlias: input = exe, source, target (each its own byte length).
                need!(7);
                let (src_len, tgt_len, exe_len) = (rd_u16(&b, 0) as usize, rd_u16(&b, 2) as usize, rd_u16(&b, 4) as usize);
                let unicode = b[6] != 0;
                let extra = self.read_extra(req);
                let align = if unicode { 1 } else { 0 };
                if src_len + tgt_len + exe_len > extra.len() || (exe_len | src_len | tgt_len) & align != 0 {
                    return Done::err(E_INVALIDARG_STATUS, b);
                }
                let dec = |bytes: &[u8]| -> String {
                    String::from_utf16_lossy(&if unicode { units_le(bytes) } else { to_utf16(bytes, st.in_cp) })
                };
                let exe = dec(&extra[..exe_len]);
                let source = dec(&extra[exe_len..exe_len + src_len]);
                let target = dec(&extra[exe_len + src_len..exe_len + src_len + tgt_len]);
                if !st.aliases.add(&exe, &source, &target) {
                    return Done::err(E_INVALIDARG_STATUS, b);
                }
                Done::ok(b)
            }
            0x0300_0013 => {
                // GetConsoleAlias: input = exe, source; output = target + NUL.
                need!(7);
                let (src_len, exe_len) = (rd_u16(&b, 0) as usize, rd_u16(&b, 4) as usize);
                let unicode = b[6] != 0;
                let extra = self.read_extra(req);
                if src_len + exe_len > extra.len() || (unicode && (exe_len | src_len) & 1 != 0) {
                    return Done::err(E_INVALIDARG_STATUS, b);
                }
                let cap = req.out_cap();
                let dec = |bytes: &[u8]| -> String {
                    String::from_utf16_lossy(&if unicode { units_le(bytes) } else { to_utf16(bytes, st.in_cp) })
                };
                let exe = dec(&extra[..exe_len]);
                let source = dec(&extra[exe_len..exe_len + src_len]);
                wr_u16(&mut b, 2, cap.min(0xFFFF) as u16);
                let Some(target) = st.aliases.get_exact(&exe, &source) else {
                    return Done::err(win32_status(31), b); // ERROR_GEN_FAILURE
                };
                let mut units: Vec<u16> = target.encode_utf16().collect();
                units.push(0);
                let data: Vec<u8> =
                    if unicode { units.iter().flat_map(|u| u.to_le_bytes()).collect() } else { from_utf16(&units, st.in_cp) };
                if data.len() > cap {
                    return Done::err(STATUS_BUFFER_TOO_SMALL, b);
                }
                wr_u16(&mut b, 2, data.len() as u16);
                Done::with_data(b, data)
            }
            0x0300_0014 => {
                // GetConsoleAliasesLength: input = exe.
                need!(5);
                let unicode = b[4] != 0;
                let extra = self.read_extra(req);
                let exe = String::from_utf16_lossy(&if unicode { units_le(&extra) } else { to_utf16(&extra, st.in_cp) });
                let list: Vec<(&str, &str)> = st.aliases.list_exact(&exe);
                let total: usize =
                    list.iter().map(|(s, t)| text_len(&format!("{s}={t}"), unicode, st.in_cp) + if unicode { 2 } else { 1 }).sum();
                wr_u32(&mut b, 0, total as u32);
                Done::ok(b)
            }
            0x0300_0015 => {
                // GetConsoleAliasExesLength
                need!(5);
                let unicode = b[4] != 0;
                let total: usize =
                    st.aliases.exe_names().iter().map(|e| text_len(e, unicode, st.in_cp) + if unicode { 2 } else { 1 }).sum();
                wr_u32(&mut b, 0, total as u32);
                Done::ok(b)
            }
            0x0300_0016 => {
                // GetConsoleAliases: input = exe; output = "source=target\0" ...
                need!(8);
                let unicode = b[0] != 0;
                let extra = self.read_extra(req);
                let exe = String::from_utf16_lossy(&if unicode { units_le(&extra) } else { to_utf16(&extra, st.in_cp) });
                let items: Vec<String> = st.aliases.list_exact(&exe).iter().map(|(s, t)| format!("{s}={t}")).collect();
                match pack_strings(&items, req.out_cap(), unicode, st.in_cp) {
                    Some(data) => {
                        wr_u32(&mut b, 4, data.len() as u32);
                        Done::with_data(b, data)
                    }
                    None => Done::err(win32_status(111), b), // ERROR_BUFFER_OVERFLOW
                }
            }
            0x0300_0017 => {
                // GetConsoleAliasExes
                need!(5);
                let unicode = b[4] != 0;
                let items: Vec<String> = st.aliases.exe_names().iter().map(|e| e.to_string()).collect();
                match pack_strings(&items, req.out_cap(), unicode, st.in_cp) {
                    Some(data) => {
                        wr_u32(&mut b, 0, data.len() as u32);
                        Done::with_data(b, data)
                    }
                    None => Done::err(win32_status(111), b),
                }
            }
            0x0300_0018..=0x0300_001B => {
                // Command history by executable name: ExpungeCommandHistory, SetNumberOfCommands,
                // GetCommandHistoryLength, GetCommandHistory.
                need!(5);
                let unicode = b[4] != 0 || (req.api == 0x0300_0018 && b[0] != 0);
                let extra = self.read_extra(req);
                let exe = String::from_utf16_lossy(&if unicode { units_le(&extra) } else { to_utf16(&extra, st.in_cp) });
                match req.api {
                    0x0300_0018 => {
                        st.history.expunge_exe(&exe);
                        Done::ok(b)
                    }
                    0x0300_0019 => {
                        let n = rd_u32(&b, 0) as usize;
                        st.history.set_commands_for_exe(&exe, n);
                        Done::ok(b)
                    }
                    _ => {
                        let items: Vec<String> = st
                            .history
                            .by_exe(&exe)
                            .map(|h| h.commands().iter().map(|c| String::from_utf16_lossy(c)).collect())
                            .unwrap_or_default();
                        if req.api == 0x0300_001A {
                            let total: usize = items.iter().map(|c| text_len(c, unicode, st.in_cp) + if unicode { 2 } else { 1 }).sum();
                            wr_u32(&mut b, 0, total as u32);
                            Done::ok(b)
                        } else {
                            match pack_strings(&items, req.out_cap(), unicode, st.in_cp) {
                                Some(data) => {
                                    wr_u32(&mut b, 0, data.len() as u32);
                                    Done::with_data(b, data)
                                }
                                None => Done::err(win32_status(111), b),
                            }
                        }
                    }
                }
            }
            0x0300_001F => {
                // GetConsoleWindow: ConPTY exposes a hidden "pseudo console window"; MSYS/Git Bash
                // treat NULL as "no console" and bail out.
                if st.pseudo_hwnd == 0 {
                    let root = st.proc_order.first().and_then(|id| st.procs.get(id)).copied().unwrap_or(0);
                    st.pseudo_hwnd = create_pseudo_window(root);
                    st.window_owner = root;
                }
                if b.len() >= 8 {
                    b[0..8].copy_from_slice(&(st.pseudo_hwnd as u64).to_le_bytes());
                }
                Done::ok(b)
            }
            0x0300_0029 => {
                need!(4);
                let cap = req.out_cap() / 4;
                // Newest first: some programs (Cygwin/MSYS among them) rely on that order.
                let pids: Vec<u32> = st.proc_order.iter().rev().filter_map(|id| st.procs.get(id).copied()).collect();
                wr_u32(&mut b, 0, pids.len() as u32);
                debug_log(&format!("GetConsoleProcessList cap={cap} -> {pids:?} (caller {})", req.process));
                if pids.len() > cap {
                    // Too small is not an error: the caller learns how many it needs (Cygwin and
                    // MSYS ask with a one-element buffer first).
                    return Done::ok(b);
                }
                let data: Vec<u8> = pids.iter().flat_map(|p| p.to_le_bytes()).collect();
                Done::with_data(b, data)
            }
            0x0300_002A if b.len() >= 12 => {
                wr_u32(&mut b, 0, st.history.buffer_size as u32);
                wr_u32(&mut b, 4, st.history.num_buffers as u32);
                wr_u32(&mut b, 8, if st.history.no_dup { 1 } else { 0 });
                Done::ok(b)
            }
            0x0300_002B if b.len() >= 12 => {
                let (size, number, flags) = (rd_u32(&b, 0), rd_u32(&b, 4), rd_u32(&b, 8));
                if size > 0x7FFF || number > 0x7FFF || flags & !1 != 0 {
                    return Done::err(E_INVALIDARG_STATUS, b);
                }
                st.history.resize_all(size as usize);
                st.history.num_buffers = number as usize;
                st.history.no_dup = flags & 1 != 0;
                Done::ok(b)
            }
            _ => {
                debug_log(&format!("unhandled console api {:#x}", req.api));
                Done::err(STATUS_ILLEGAL_FUNCTION, b)
            }
        }
    }

    fn scroll(&self, st: &mut State, b: &[u8]) {
        let (sl, stp, sr, sb) = (rd_i16(b, 0), rd_i16(b, 2), rd_i16(b, 4), rd_i16(b, 6));
        let (cl, ct, cr, cb) = (rd_i16(b, 8), rd_i16(b, 10), rd_i16(b, 12), rd_i16(b, 14));
        let clip = b[16] != 0;
        let unicode = b[17] != 0;
        let (dest_x, dest_y) = (rd_i16(b, 18), rd_i16(b, 20));
        let fill_raw = rd_u16(b, 22);
        let fill_attr = rd_u16(b, 24);
        let fill_ch = if unicode { fill_raw } else { to_utf16(&[fill_raw as u8], st.out_cp).first().copied().unwrap_or(32) };
        let (w, hh) = self.host.size();
        let inside = |x: i16, y: i16| -> bool {
            x >= 0 && y >= 0 && (x as u16) < w && (y as u16) < hh && (!clip || (x >= cl && x <= cr && y >= ct && y <= cb))
        };
        let mut src = Vec::new();
        for y in stp..=sb {
            for x in sl..=sr {
                if x >= 0 && y >= 0 && (x as u16) < w && (y as u16) < hh {
                    let (c, a) = self.host.read_cell(x as u16, y as u16);
                    src.push((x, y, c, a));
                }
            }
        }
        let mut grid: HashMap<(u16, u16), (u16, u16)> = HashMap::new();
        for &(x, y, _, _) in &src {
            if inside(x, y) {
                grid.insert((x as u16, y as u16), (fill_ch, fill_attr));
            }
        }
        for &(x, y, c, a) in &src {
            let (nx, ny) = (dest_x + (x - sl), dest_y + (y - stp));
            if inside(nx, ny) {
                grid.insert((nx as u16, ny as u16), (c, a));
            }
        }
        let mut cells: Vec<(u16, u16, u16, u16)> = grid.into_iter().map(|((x, y), (c, a))| (x, y, c, a)).collect();
        cells.sort_by_key(|c| (c.1, c.0));
        self.put_cells(st, &cells);
    }

    pub fn write_input(&self, bytes: &[u8]) {
        let mut st = self.state.lock().unwrap();
        let recs = if st.in_mode & ENABLE_VT_INPUT != 0 { raw_char_records(bytes, &mut st) } else { st.vt.feed(bytes) };
        self.push_records(&mut st, recs);
    }

    /// Replies generated by the terminal emulator (DA, DSR, ...). Only apps that asked for raw
    /// VT input can read them, so everything else is dropped instead of becoming fake keystrokes.
    pub fn write_response(&self, bytes: &[u8]) {
        let mut st = self.state.lock().unwrap();
        self.deliver_response(&mut st, bytes);
    }

    fn deliver_response(&self, st: &mut State, bytes: &[u8]) {
        if !bytes.is_empty() && st.in_mode & ENABLE_VT_INPUT != 0 {
            let recs = raw_char_records(bytes, st);
            self.push_records(st, recs);
        }
    }

    pub fn resized(&self, cols: u16, rows: u16) {
        let mut st = self.state.lock().unwrap();
        self.router.resize(rows as usize, cols as usize);
        self.push_records(&mut st, vec![Rec::size(cols, rows)]);
    }

    fn run(self: &Arc<Self>) {
        let mut packet = Packet::new();
        loop {
            if self.stop.load(Ordering::Acquire) {
                break;
            }
            packet.bytes.fill(0);
            if let Err(e) = read_io(h(self.server), None, &mut packet) {
                debug_log(&format!("read_io ended: {e}"));
                break;
            }
            let req = Req::parse(&packet);
            if std::env::var_os("WT_CONDRV_TRACE").is_some() {
                debug_log(&format!(
                    "req func={} api={:#x} pid={:#x} in={} out={} desc={}",
                    req.function, req.api, req.process, req.input_size, req.output_size, req.desc_size
                ));
            }
            let mut st = self.state.lock().unwrap();
            self.handle(&mut st, req);
            // Deliver under the existing guard before the next client read.
            self.deliver_response(&mut st, &self.host.take_replies());
            self.update_event(&st);
        }
    }
}

unsafe extern "system" fn pseudo_wndproc(
    hwnd: HWND,
    msg: u32,
    wp: windows::Win32::Foundation::WPARAM,
    lp: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return windows::Win32::Foundation::LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// The thread of `pid` that was created first (its main thread), 0 when it can't be found.
fn main_thread_of(pid: u32) -> u32 {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    use windows::Win32::System::Threading::{GetThreadTimes, OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
    let mut best = (u64::MAX, 0u32);
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else { return 0 };
        let mut e = THREADENTRY32 { dwSize: std::mem::size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut ok = Thread32First(snap, &mut e).is_ok();
        while ok {
            if e.th32OwnerProcessID == pid {
                let mut created = 0u64;
                if let Ok(t) = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, e.th32ThreadID) {
                    let (mut c, mut x, mut k, mut u) = Default::default();
                    if GetThreadTimes(t, &mut c, &mut x, &mut k, &mut u).is_ok() {
                        created = ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64;
                    }
                    let _ = CloseHandle(t);
                }
                if best.1 == 0 || created < best.0 {
                    best = (created, e.th32ThreadID);
                }
            }
            ok = Thread32Next(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    best.1
}

#[repr(C)]
struct ConsoleWindowOwner {
    hwnd: usize,
    process_id: u32,
    thread_id: u32,
}

/// Make win32k report `pid`/`tid` as the owner of the console window (what conhost does for its
/// window: the root client process owns it, which is how GetWindowThreadProcessId sees it).
fn set_window_owner(hwnd: usize, pid: u32, tid: u32) {
    if let Some(f) = console_control() {
        let mut o = ConsoleWindowOwner { hwnd, process_id: pid, thread_id: tid };
        // ConsoleSetWindowOwner = 6
        let st = unsafe { f(6, &mut o as *mut _ as *mut c_void, std::mem::size_of::<ConsoleWindowOwner>() as u32) };
        debug_log(&format!("SetWindowOwner pid={pid} tid={tid} -> {st:#x}"));
    }
}

/// A hidden top-level window that stands in for the console window (never shown). Like the
/// pseudoconsole window of conhost it belongs to the root client process.
fn create_pseudo_window(owner_pid: u32) -> usize {
    use windows::core::w;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::*;
    let (tx, rx) = std::sync::mpsc::channel::<usize>();
    let owner_tid = main_thread_of(owner_pid);
    let _ = std::thread::Builder::new().name("condrv-window".into()).spawn(move || unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            let _ = tx.send(0);
            return;
        };
        let class = w!("PseudoConsoleWindow");
        let wc = WNDCLASSW { lpfnWndProc: Some(pseudo_wndproc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        // The same styles the OS pseudoconsole window has.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            class,
            w!(""),
            WS_POPUP | WS_CLIPSIBLINGS | WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        );
        let v = hwnd.as_ref().map(|h| h.0 as usize).unwrap_or(0);
        if v != 0 && owner_pid != 0 {
            set_window_owner(v, owner_pid, owner_tid);
        }
        let _ = tx.send(v);
        if v == 0 {
            return;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or(0)
}

/// VT input mode: every byte is delivered as a character, escape sequences included.
fn raw_char_records(bytes: &[u8], st: &mut State) -> Vec<Rec> {
    let text = String::from_utf8_lossy(bytes);
    let _ = st;
    let mut out = Vec::new();
    for c in text.chars() {
        let mut buf = [0u16; 2];
        for &u in c.encode_utf16(&mut buf).iter() {
            let state = if u == 3 { LEFT_CTRL } else { 0 };
            let vk = if u == 3 { 0x43 } else { 0 };
            out.push(Rec::key(true, vk, u, state));
            out.push(Rec::key(false, vk, u, state));
        }
    }
    out
}

// ---------------------------------------------------------------------- Ctrl+C delivery

type ConsoleControlFn = unsafe extern "system" fn(u32, *mut c_void, u32) -> i32;

fn console_control() -> Option<ConsoleControlFn> {
    use windows::core::s;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
    unsafe {
        let u32dll = LoadLibraryA(s!("user32.dll")).ok()?;
        let f = GetProcAddress(u32dll, s!("ConsoleControl"))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, ConsoleControlFn>(f))
    }
}

#[repr(C)]
struct ConsoleProcessInfo {
    pid: u32,
    flags: u32,
}

/// Tell win32k a process is a console application of ours (conhost does this on every connect).
fn notify_console_application(pid: u32) {
    if let Some(f) = console_control() {
        let mut p = ConsoleProcessInfo { pid, flags: 1 }; // CPI_NEWPROCESSWINDOW
        let st = unsafe { f(1, &mut p as *mut _ as *mut c_void, std::mem::size_of::<ConsoleProcessInfo>() as u32) };
        debug_log(&format!("NotifyConsoleApplication pid={pid} -> {st:#x}"));
    }
}

/// Deliver a console control event to a client the way the OS does: run kernel32!CtrlRoutine
/// in it on a fresh thread. (user32!ConsoleControl(EndTask) is only honoured for the system conhost.)
fn send_ctrl(pid: u32, event: u32, _flags: u32) {
    use windows::core::s;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::Win32::System::Threading::{
        CreateRemoteThread, OpenProcess, PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
        PROCESS_VM_WRITE,
    };
    unsafe {
        let Ok(k32) = GetModuleHandleA(s!("kernel32.dll")) else { return };
        let Some(routine) = GetProcAddress(k32, s!("CtrlRoutine")) else {
            debug_log("CtrlRoutine not found");
            return;
        };
        let rights = PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION | PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE;
        let Ok(proc) = OpenProcess(rights, false, pid) else {
            debug_log(&format!("OpenProcess({pid}) failed"));
            return;
        };
        let start: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(routine);
        let r = CreateRemoteThread(proc, None, 0, Some(start), Some(event as usize as *const c_void), 0, None);
        debug_log(&format!("CtrlRoutine({event}) in pid {pid}: {}", if r.is_ok() { "thread started" } else { "failed" }));
        if let Ok(t) = r {
            let _ = CloseHandle(t);
        }
        let _ = CloseHandle(proc);
    }
}

// ---------------------------------------------------------------------- public handle

pub struct ConsoleServer {
    inner: Arc<Inner>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Layout-compatible with the OS PseudoConsole struct handed to CreateProcess.
    pty: Box<[isize; 3]>,
}

impl ConsoleServer {
    pub fn start(host: Arc<dyn ConsoleHost>) -> Result<ConsoleServer, String> {
        let server = create_server_handle(false).map_err(|s| format!("ConDrv server handle: NTSTATUS {s:#x}"))?;
        let reference =
            create_client_handle(server, "\\Reference", false).map_err(|s| format!("ConDrv reference handle: NTSTATUS {s:#x}"))?;
        let ev = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(|e| e.to_string())?;
        set_server_information(server, ev).map_err(|e| format!("set server information: {e}"))?;
        let oem = unsafe { windows::Win32::Globalization::GetOEMCP() };
        let router = Arc::new(Router::new(host));
        let host: Arc<dyn ConsoleHost> = router.clone();
        let st = State {
            sel: PRIMARY,
            bufs: HashMap::new(),
            buf_refs: HashMap::new(),
            in_mode: 0x1F7,
            out_mode: 0x7,
            in_cp: oem,
            out_cp: oem,
            wr_tail: Vec::new(),
            wr_hi: None,
            attr: DEFAULT_ATTR,
            queue: VecDeque::new(),
            pending: Vec::new(),
            procs: HashMap::new(),
            proc_order: Vec::new(),
            objs: HashMap::new(),
            next_id: 0x1000,
            cursor_size: 25,
            cursor_visible: true,
            title: String::new(),
            history: History::default(),
            aliases: Aliases::default(),
            exes: HashMap::new(),
            tail: VecDeque::new(),
            tail_multiline: false,
            hi_surrogate: None,
            last_out_cr: false,
            cooked: None,
            vt: VtInput::new(),
            ever_connected: false,
            pseudo_hwnd: 0,
            window_owner: 0,
        };
        let inner = Arc::new(Inner {
            server: server.0 as isize,
            reference: reference.0 as isize,
            input_event: ev.0 as isize,
            host,
            router,
            state: Mutex::new(st),
            stop: AtomicBool::new(false),
        });
        let i2 = inner.clone();
        let thread = std::thread::Builder::new().name("condrv".into()).spawn(move || i2.run()).map_err(|e| e.to_string())?;
        let signal = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.map_err(|e| e.to_string())?;
        Ok(ConsoleServer { inner, thread: Some(thread), pty: Box::new([signal.0 as isize, reference.0 as isize, 0]) })
    }

    /// The value to pass as PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE when creating the client process.
    pub fn pseudoconsole_attribute(&self) -> *const c_void {
        self.pty.as_ptr() as *const c_void
    }

    pub fn write_input(&self, bytes: &[u8]) {
        self.inner.write_input(bytes);
    }

    /// Ctrl+Break: raise CTRL_BREAK_EVENT in every attached client (it is not a character, so it
    /// cannot travel as input bytes).
    pub fn send_break(&self) {
        let mut st = self.inner.state.lock().unwrap();
        self.inner.signal(&mut st, 1);
    }

    pub fn write_response(&self, bytes: &[u8]) {
        self.inner.write_response(bytes);
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        self.inner.resized(cols, rows);
    }
}

impl Drop for ConsoleServer {
    fn drop(&mut self) {
        use windows::Win32::System::IO::CancelIoEx;
        self.inner.stop.store(true, Ordering::Release);
        unsafe {
            let _ = CancelIoEx(h(self.inner.server), None);
            let _ = CloseHandle(h(self.inner.reference));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // Closing a console ends every process still attached to it (conhost does the same when a
        // ConPTY is closed); otherwise grandchildren such as Git Bash's inner bash or a `ping` that
        // cmd started would live on as orphans after their pane is gone. Clients that disconnected
        // are no longer in `procs`, so a recycled pid is not a concern.
        let clients: Vec<u32> = self.inner.state.lock().map(|s| s.procs.values().copied().collect()).unwrap_or_default();
        for pid in clients {
            unsafe {
                use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
                if let Ok(p) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                    let _ = TerminateProcess(p, 1);
                    let _ = CloseHandle(p);
                }
            }
        }
        let pw = self.inner.state.lock().map(|s| s.pseudo_hwnd).unwrap_or(0);
        if pw != 0 {
            unsafe {
                use windows::Win32::Foundation::{LPARAM, WPARAM};
                use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
                let _ = PostMessageW(Some(HWND(pw as *mut c_void)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        unsafe {
            let _ = CloseHandle(h(self.inner.server));
        }
    }
}

#[cfg(test)]
mod carry_tests {
    use super::utf8_carry;

    #[test]
    fn a_character_split_across_writes_is_not_corrupted() {
        let want = "a\u{2733}b\u{1F384}";
        let bytes = want.as_bytes();
        for cut in 1..bytes.len() {
            let mut tail = Vec::new();
            let mut out = utf8_carry(&mut tail, &bytes[..cut]);
            out.extend(utf8_carry(&mut tail, &bytes[cut..]));
            assert_eq!(String::from_utf16(&out).unwrap(), want, "cut at {cut}");
            assert!(tail.is_empty());
        }
    }
}
